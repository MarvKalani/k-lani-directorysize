// Kein Konsolenfenster, wenn die GUI aus dem Explorer/Startmenü gestartet wird.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app_actions;
mod basket;
mod fm_integration;
mod i18n;
mod icons;
mod live;
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
mod mac_app_store;
mod open_with;
mod pane_tabs;
mod path_complete;
mod platform;
mod settings;
mod theme;
mod ui_agent;
mod ui_analysis;
mod ui_basket;
mod ui_chrome;
mod ui_cleanup;
mod ui_delete;
mod ui_details;
mod ui_editor;
mod ui_excludes;
mod ui_guide;
mod ui_hardlinks;
mod ui_min_size;
mod ui_modals;
mod ui_rings;
mod ui_secondary;
mod ui_settings;
mod ui_similar;
mod ui_size_tree;
mod ui_space;
mod ui_transfer;
mod ui_update;
mod ui_welcome;
mod updater;
#[cfg(windows)]
mod windows_admin;
mod zoom;

use ui_editor::{EditorLayoutCache, GuiEditorModal};
use ui_secondary::{scroll_offset_for_row, PaneSetup, SecKeys, SecondaryOp, SecondaryPane};

use dirsize_core::{
    apply_chmod, create_archive, create_symlink_in_dir, extract_archive, format_unix_mode,
    is_supported_archive, read_file_preview, rename_entry, search_store, wildcard_match,
    ActionKind, ActionLog, ActionLogEntry, DeleteMode, EditorDoc, ExtensionStat, FilePreview,
    FilePreviewKind, McFeatures, MoveTarget, NavHistory, NodeId,
};
use dirsize_scanner::{
    filesystem_used_bytes, io_uring_available, BackendKind, ScanErrorEntry, ScanOptions,
};
use dirsize_viewmodel::{Command, CommandOutcome, DefaultSort, SizeMode, SortKey, ViewModel};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Key, Layout, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Vec2,
};
use i18n::Lang;
use icons::{icon_only_button, icon_text_button, icon_toggle_button, paint_icon, Icon};
use platform::{
    discover_quick_mounts, open_in_file_manager, open_path_externally, pick_folder_dialog,
    QuickMount,
};
use settings::{
    format_date_locale, format_int_locale, format_percent_locale, format_size_locale, AppSettings,
    HeatmapPreset, LaunchMode, SizeUnitStyle, StartView,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;
use theme::{apply_theme, heatmap_color, inline_bar_colors, paint_percent_bar, Palette};

const ROW_HEIGHT: f32 = 25.0;
const NAME_COL_MIN_W: f32 = 80.0;
const NAME_COL_MAX_W: f32 = 2400.0;
const NAV_ROW_HEIGHT: f32 = 23.0;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum MainView {
    Hardlinks,
    Ring,
    Details,
    TopFiles,
    Extensions,
    Analysis,
    Cleanup,
    Log,
    Settings,
    /// Liste der beim Scannen ausgelassenen Ordner (Seite wie die Einstellungen).
    Excludes,
}

/// Dekodierte Bildvorschau: Textur plus Pixelgröße, oder die Fehlermeldung beim Laden.
type PreviewImageResult = Result<(egui::TextureHandle, [u32; 2]), String>;

#[derive(Default)]
struct ListsCache {
    generation: u64,
    focus_dir: Option<NodeId>,
    size_mode: Option<SizeMode>,
    top_files: Vec<NodeId>,
    extensions: Vec<(String, ExtensionStat)>,
}

struct PendingPermanentDelete {
    paths: Vec<PathBuf>,
    stamps: Vec<dirsize_core::snapshot::Stamp>,
    /// true = Knoten gehören zum rechten Panel (Split-Ansicht).
    right: bool,
    headline: String,
    /// Hinweise zu erkannten Ordnern (z. B. Rust-Build-Ordner), vor dem Bestätigen angezeigt.
    warnings: Vec<String>,
}

struct ScanTelemetry {
    backend: &'static str,
    threads: usize,
    elapsed: Duration,
    nodes: usize,
    errors: u64,
    error_samples: Vec<ScanErrorEntry>,
    denied_dirs: Vec<dirsize_scanner::DeniedDir>,
    /// Drive used vs. scan found, frozen when the scan finished (whole-drive scans only).
    space: Option<dirsize_core::hidden_space::SpaceCheck>,
}

#[derive(Default)]
struct ExplainCache {
    key: (u64, bool),
    map: HashMap<NodeId, Option<dirsize_core::explain::Explanation>>,
}

/// Ein Ort im Verlauf: welcher Ordner wurde gescannt und welcher Unterordner war offen.
/// Zurück über einen Neu-Scan hinweg stellt so die frühere Ansicht samt Elternordnern wieder her.
/// Dazu die Ansicht (Details/Top-Dateien) mit Auswahl und Scrollposition, damit Zurück genau
/// dorthin führt, wo man war.
#[derive(Clone, Debug)]
struct NavPoint {
    root: PathBuf,
    dir: PathBuf,
    view: MainView,
    /// Ausgewählter Eintrag und seine Zeile (Ersatz, falls er inzwischen gelöscht wurde).
    selected: Option<PathBuf>,
    row: usize,
    scroll: f32,
}

/// Gleicher Ort = gleicher Ordner in derselben Ansicht; Auswahl und Scrollen zählen nicht.
impl PartialEq for NavPoint {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root && self.dir == other.dir && self.view == other.view
    }
}

/// Beim Zurückkehren wiederherzustellen (einmalig, in der Zeichenfunktion der Ansicht).
#[derive(Clone, Debug)]
struct ViewRestore {
    view: MainView,
    selected: Option<PathBuf>,
    row: usize,
    scroll: f32,
}

fn history_tip(history: &NavHistory<NavPoint>, lang: Lang, forward: bool) -> String {
    let tr = lang.strings();
    let (hint, target) = if forward {
        (tr.nav_fwd_tip, history.forward_target())
    } else {
        (tr.nav_back_tip, history.back_target())
    };
    let Some(target) = target else {
        return hint.to_owned();
    };
    let view = match target.view {
        MainView::TopFiles => "Top 100",
        MainView::Analysis => lang.text("Analyse", "Analysis"),
        MainView::Extensions => tr.tab_extensions,
        _ => tr.tab_details,
    };
    format!("{hint}\n{view} · {}", target.dir.display())
}

impl NavPoint {
    fn at(root: &std::path::Path, dir: PathBuf) -> Self {
        Self {
            root: root.to_path_buf(),
            dir,
            view: MainView::Details,
            selected: None,
            row: 0,
            scroll: 0.0,
        }
    }

    fn still_there(&self) -> bool {
        self.dir.is_dir()
    }

    /// Ordner, der für diesen Ort neu eingelesen wird (die frühere Wurzel, falls es sie noch gibt).
    fn scan_root(&self) -> PathBuf {
        if self.root.is_dir() && self.dir.starts_with(&self.root) {
            self.root.clone()
        } else {
            self.dir.clone()
        }
    }
}

/// Ein geparkter Tab des Hauptbereichs (der aktive Tab lebt in den App-Feldern).
struct TabState {
    pane_tabs: pane_tabs::PaneTabs,
    marks: HashSet<NodeId>,
    anchor: Option<NodeId>,
    peer: Option<SecondaryPane>,
    dual: bool,
    right: bool,
    view: MainView,
    filter: String,
    panels: [ui_transfer::SearchPanel; 2],
    analysis: ui_analysis::Analysis,
    scan_info: Option<ScanTelemetry>,
    vm: ViewModel,
    nav_dir: NodeId,
    history: NavHistory<NavPoint>,
    path_input: String,
    pending_nav: Option<NavPoint>,
}

enum GuiPromptKind {
    Mkdir {
        parent_dir: PathBuf,
        parent_id: Option<NodeId>,
    },
    Rename {
        src: PathBuf,
        parent_id: Option<NodeId>,
    },
    NewFile {
        parent_dir: PathBuf,
        parent_id: Option<NodeId>,
    },
    /// (markieren?, rechtes Panel?)
    PatternSelect(bool, bool),
    Chmod(PathBuf),
    ExtractArchive(PathBuf),
    CreateArchive {
        base_dir: PathBuf,
        rel_names: Vec<String>,
    },
}

struct GuiPromptModal {
    title: String,
    label: String,
    input: String,
    kind: GuiPromptKind,
}

struct GuiSearchModal {
    right: bool,
    query: String,
    results: Vec<(NodeId, u64, PathBuf)>,
}

struct DirectorySizeApp {
    expert: bool,
    guide: ui_guide::Guide,
    pane_tabs: pane_tabs::PaneTabs,
    transfer: Option<ui_transfer::Transfer>,
    select_after_extract: Option<PathBuf>,
    panels: [ui_transfer::SearchPanel; 2],
    agent: ui_agent::Agent,
    receipt: Option<ui_delete::Receipt>,
    basket_preview: Option<NodeId>,
    photo_batch: Option<ui_similar::Batch>,
    analysis: ui_analysis::Analysis,
    export_columns: Vec<dirsize_core::report::Column>,
    preset_path: String,
    open_cli_help: bool,
    #[cfg(windows)]
    running_as_admin: bool,
    vm: ViewModel,
    settings: AppSettings,
    path_input: String,
    filter_input: String,
    min_keep: ui_min_size::MinKeep,
    /// Kopfzeilen-Menü „Im Ordner filtern…“: Filterfeld im nächsten Frame fokussieren.
    focus_filter: bool,
    mounts: Vec<QuickMount>,
    mount_refresh: platform::MountRefresh,
    main_view: MainView,
    prev_view: MainView,
    /// Zustand des Dateimanager-Eintrags (lazy, beim Öffnen der Einstellungen gelesen).
    fm_status: Option<fm_integration::FmStatus>,
    /// Der in der linken Navbar fokussierte Ordner – steuert den gesamten rechten Bereich!
    nav_dir: NodeId,
    nav_dir_path: Option<PathBuf>,
    /// Zurück/Vor über Pfade, auch über Neu-Scans hinweg (Schnellzugriff, Laufwerke).
    history: NavHistory<NavPoint>,
    /// Fläche des rechten Panels im letzten Frame (Maus-Zurück/Vor wirkt auf das Panel darunter).
    sec_pane_rect: Option<Rect>,
    /// Nach Zurück/Vor über einen Neu-Scan: in diesen Ordner navigieren, sobald der Scan fertig ist.
    pending_nav: Option<NavPoint>,
    /// Tabs: `None` markiert den aktiven Tab, dessen Zustand in den App-Feldern steht.
    tabs: Vec<Option<TabState>>,
    active_tab: usize,
    multi_selected: HashSet<NodeId>,
    selection_anchor: Option<NodeId>,
    lists_cache: ListsCache,
    top_filter: dirsize_core::report::FileFilter,
    top_filter_input: dirsize_core::report::FileFilter,
    log_entries: Vec<ActionLogEntry>,
    log_dirty: bool,
    last_scan: Option<ScanTelemetry>,
    show_errors_modal: bool,
    /// "What is this?" per node, valid for one tree generation and language.
    explain_cache: ExplainCache,
    preview_modal: Option<(FilePreview, Option<NodeId>)>,
    /// Bildvorschau (Leertaste/F3 auf PNG/JPEG/GIF/WebP/BMP), einmal pro Datei dekodiert.
    preview_image: Option<(PathBuf, PreviewImageResult)>,
    editor_modal: Option<GuiEditorModal>,
    dual_pane: bool,
    secondary_pane: Option<SecondaryPane>,
    commander_paths: [(PathBuf, String); 2],
    /// Split-Ansicht: rechtes Panel hat den Tastaturfokus (Tab wechselt).
    right_active: bool,
    /// Tab wurde vor egui abgefangen (raw_input_hook) und wechselt im nächsten Schritt das Panel.
    pending_tab: bool,
    /// Pfadfeld: Tab vervollständigt Ordnernamen; Vorschläge bei mehreren Treffern.
    pending_path_complete: bool,
    /// Beobachtet die geöffneten Ordner (links = 0, rechts = 1) auf Änderungen von außen.
    live: live::LiveWatcher,
    live_epoch: (u64, u64),
    path_suggestions: Vec<String>,
    /// Pfadfeld fokussieren (Strg+L / Alt+D); `true` = Text markieren, sonst Cursor ans Ende.
    focus_path: Option<bool>,
    /// Linke Liste: nach Tastaturnavigation zur Auswahl scrollen.
    kbd_scroll: bool,
    /// Scroll-Offset & sichtbare Höhe der linken Liste aus dem letzten Frame.
    details_scroll: (f32, f32),
    /// Zurück/Vor: Auswahl und Scrollposition der Zielansicht.
    view_restore: Option<ViewRestore>,
    /// Ausgewählten Eintrag der Detailliste mittig ins Bild rollen (Sprung aus Top-Dateien).
    center_selected: bool,
    /// Top-Dateien: zuletzt angeklickter Eintrag und Scrollposition.
    top_sel: Option<NodeId>,
    top_scroll: f32,
    prompt_modal: Option<GuiPromptModal>,
    search_modal: Option<GuiSearchModal>,
    show_bookmarks_modal: bool,
    new_target_label: String,
    new_target_path: String,
    status_toast: Option<(String, bool)>,
    pending_perm_delete: Option<PendingPermanentDelete>,
    queued_delete: Option<ui_delete::Request>,
    delete_job: Option<ui_delete::Job>,
    theme_applied: Option<bool>,
    palette: Palette,
    iouring_supported: bool,
    /// Einstellung "Mit Split-Ansicht starten": nach dem ersten Scan F9 auslösen.
    pending_start_split: bool,
    /// Schnellzugriff: Index des gerade gezogenen Eintrags (Umsortieren per Drag).
    qa_drag: Option<usize>,
    /// Zum Löschen vorgemerkte Einträge (Pfade, überleben Neu-Scans und Tab-Wechsel).
    basket: basket::Basket,
    /// Korb-Leiste rechts eingeblendet.
    basket_open: bool,
    deletion_celebration: Option<(std::time::Instant, usize)>,
    /// (Scan-Wurzel, Baum-Generation), mit der der Korb zuletzt abgeglichen wurde.
    basket_sync_key: Option<(PathBuf, u64)>,
    /// Aufräum-Funde des aktuellen Scans (neu berechnet, wenn sich Baum oder Regeln ändern).
    cleanup_cache: Option<ui_cleanup::CleanupCache>,
    /// Filter der Aufräumen-Ansicht: nur Funde, die so viele Tage unverändert sind.
    cleanup_min_age: u32,
    /// Eingabe für eine neue eigene Aufräum-Regel (Einstellungen).
    cleanup_form: ui_cleanup::RuleForm,
    excludes_page: ui_excludes::ExcludesPage,
    /// Gesammelter Strg+Mausrad-Weg bis zur nächsten Zoomstufe.
    zoom_wheel_acc: f32,
    /// Update-Prüfung bei npm und Installation per Klick.
    update: updater::UpdateState,
    update_kind: dirsize_core::update::InstallKind,
    update_dialog: bool,
    /// Neustart nach installiertem Update angefordert.
    update_restart: bool,
}

impl DirectorySizeApp {
    fn new(initial_path: Option<PathBuf>, ctx: egui::Context) -> Self {
        theme::install_fonts(&ctx);
        let settings = AppSettings::load();
        // Eigene Zoom-Tasten (zoom.rs): stufenweise und gespeichert statt egui-Standard.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        ctx.set_zoom_factor(zoom::factor(settings.ui_zoom));
        let mounts = discover_quick_mounts();
        let default_path = initial_path
            .clone()
            .or_else(|| mounts.first().map(|m| m.path.clone()))
            .unwrap_or_else(|| PathBuf::from("."));

        // Aus = nur diese Sitzung: Log + Rückgängig im Speicher, keine actions.log.
        ActionLog::set_persistent(settings.audit_log_enabled);
        let mut vm = ViewModel::default();
        vm.set_live_scan(true);
        let _ = vm.dispatch(Command::SetSizeMode(settings.percent_mode));
        let _ = vm.dispatch(settings.default_sort.command(settings.percent_mode));
        let pending_start_split = settings.start_split;
        let start_view = match settings.start_view {
            StartView::Folders => MainView::Details,
            StartView::Ring => MainView::Ring,
            StartView::TopFiles => MainView::TopFiles,
            StartView::FileTypes => MainView::Extensions,
            StartView::Cleanup => MainView::Cleanup,
        };

        let mut app = Self {
            expert: settings.expert_start,
            guide: Default::default(),
            transfer: None,
            select_after_extract: None,
            panels: Default::default(),
            agent: Default::default(),
            pane_tabs: Default::default(),
            receipt: None,
            basket_preview: None,
            photo_batch: None,
            analysis: Default::default(),
            export_columns: dirsize_core::report::Column::ALL.to_vec(),
            preset_path: String::new(),
            open_cli_help: false,
            #[cfg(windows)]
            running_as_admin: windows_admin::is_admin(),
            vm,
            settings,
            path_input: if platform::MAC_APP_STORE {
                String::new()
            } else {
                default_path.to_string_lossy().into_owned()
            },
            filter_input: String::new(),
            min_keep: Default::default(),
            focus_filter: false,
            mounts,
            mount_refresh: platform::MountRefresh::new(ctx.clone()),
            main_view: start_view,
            prev_view: start_view,
            fm_status: None,
            nav_dir: NodeId::ROOT,
            nav_dir_path: None,
            history: NavHistory::default(),
            sec_pane_rect: None,
            pending_nav: None,
            tabs: vec![None],
            active_tab: 0,
            multi_selected: HashSet::new(),
            selection_anchor: None,
            lists_cache: ListsCache::default(),
            top_filter: Default::default(),
            top_filter_input: Default::default(),
            log_entries: Vec::new(),
            log_dirty: true,
            last_scan: None,
            show_errors_modal: false,
            explain_cache: ExplainCache::default(),
            preview_modal: None,
            preview_image: None,
            editor_modal: None,
            dual_pane: false,
            secondary_pane: None,
            commander_paths: Default::default(),
            right_active: false,
            pending_tab: false,
            pending_path_complete: false,
            live: live::LiveWatcher::spawn(move || ctx.request_repaint()),
            live_epoch: (0, 0),
            path_suggestions: Vec::new(),
            focus_path: None,
            kbd_scroll: false,
            details_scroll: (0.0, 0.0),
            view_restore: None,
            center_selected: false,
            top_sel: None,
            top_scroll: 0.0,
            prompt_modal: None,
            search_modal: None,
            show_bookmarks_modal: false,
            new_target_label: String::new(),
            new_target_path: String::new(),
            status_toast: None,
            pending_perm_delete: None,
            queued_delete: None,
            delete_job: None,
            theme_applied: None,
            palette: Palette::DARK,
            iouring_supported: io_uring_available(),
            pending_start_split,
            qa_drag: None,
            basket: basket::Basket::default(),
            basket_open: false,
            deletion_celebration: None,
            basket_sync_key: None,
            cleanup_cache: None,
            cleanup_min_age: 0,
            cleanup_form: ui_cleanup::RuleForm::default(),
            excludes_page: ui_excludes::ExcludesPage::default(),
            zoom_wheel_acc: 0.0,
            update: updater::UpdateState::Idle,
            update_kind: updater::install_kind(),
            update_dialog: false,
            update_restart: false,
        };
        app.init_updates();

        if let Some(p) = initial_path {
            app.start_scan(p);
        }
        app
    }

    fn ensure_lists_cache(&mut self) {
        self.ensure_valid_nav_dir();
        let focus_dir = self.nav_dir;
        let size_mode = self.vm.size_mode();
        let Some(store) = self.vm.store() else {
            return;
        };
        let gen = store.generation();
        if self.lists_cache.generation == gen
            && self.lists_cache.focus_dir == Some(focus_dir)
            && self.lists_cache.size_mode == Some(size_mode)
        {
            return;
        }

        let by_alloc = size_mode == SizeMode::Allocated;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let mut ages = [(0u64, 0u64); 4];
        self.lists_cache.top_files =
            self.top_filter
                .largest_with(store, focus_dir, 100, by_alloc, now, |id, n| {
                    let bin = ui_analysis::age_bin(now, n.mtime_secs);
                    ages[bin].0 += 1;
                    ages[bin].1 = ages[bin].1.saturating_add(n.allocated_size);
                    self.analysis.age.is_none_or(|selected| selected == bin)
                        && !(self.analysis.hide_reviewed && self.analysis.reviewed.contains(&id))
                });
        self.analysis.ages = ages;
        self.lists_cache.extensions = store.extensions_in_subtree(focus_dir, 40, by_alloc);
        self.lists_cache.generation = gen;
        self.lists_cache.focus_dir = Some(focus_dir);
        self.lists_cache.size_mode = Some(size_mode);
    }

    fn poll_jobs(&mut self, ctx: &egui::Context) {
        if let Some(mounts) = self.mount_refresh.poll() {
            self.mounts = mounts;
        }
        let tr = self.settings.lang.strings();
        if let Some(res) = self.vm.poll_async_jobs() {
            match res {
                Ok(CommandOutcome::Scanned {
                    backend,
                    threads,
                    elapsed,
                    nodes,
                    errors,
                    error_samples,
                    denied_dirs,
                }) => {
                    // Shown live: keep where the user went during the scan.
                    self.multi_selected.clear();
                    self.selection_anchor = None;
                    self.top_sel = None;
                    self.lists_cache = ListsCache::default();
                    if self.vm.last_scan_was_live() {
                        self.ensure_valid_nav_dir();
                    } else {
                        self.nav_dir = NodeId::ROOT;
                    }
                    self.mount_refresh.request();
                    if let Some(target) = self.pending_nav.take() {
                        if let Some(id) = self
                            .vm
                            .store()
                            .and_then(|s| s.find_node_by_path(&target.dir))
                        {
                            self.restore_location(id, target);
                        }
                    }
                    if self.expert
                        && std::mem::take(&mut self.pending_start_split)
                        && !self.dual_pane
                    {
                        self.toggle_dual_pane();
                    }
                    // Only a finished scan that stayed on one drive can be compared.
                    let space = self
                        .vm
                        .store()
                        .filter(|_| !self.vm.last_scan_stopped() && self.settings.one_file_system)
                        .and_then(|store| {
                            dirsize_scanner::space_check(
                                &store.full_path(NodeId::ROOT),
                                store.root().allocated_size,
                                denied_dirs.len(),
                                self.settings.scan_excludes.len(),
                            )
                        });
                    self.last_scan = Some(ScanTelemetry {
                        space,
                        backend,
                        threads,
                        elapsed,
                        nodes,
                        errors,
                        error_samples,
                        denied_dirs,
                    });
                    self.status_toast = Some((
                        format!(
                            "{} · {} {}",
                            if self.vm.last_scan_stopped() {
                                tr.toast_scan_stopped
                            } else {
                                tr.toast_scan_done
                            },
                            format_int_locale(nodes as u64, self.settings.lang),
                            tr.toast_entries
                        ),
                        false,
                    ));
                }
                Ok(CommandOutcome::Refreshed {
                    delta,
                    scan_elapsed,
                    merge_elapsed,
                    ..
                }) => {
                    self.ensure_valid_nav_dir();
                    self.mount_refresh.request();
                    if let Some(path) = self.select_after_extract.take() {
                        if let Some(id) = self.vm.store().and_then(|s| s.find_node_by_path(&path)) {
                            self.select_single(id);
                            self.kbd_scroll = true;
                        }
                    }
                    let sign = if delta.delta_allocated >= 0 { "+" } else { "-" };
                    let delta_str = self.fmt_size(delta.delta_allocated.unsigned_abs());
                    self.status_toast = Some((
                        format!(
                            "{}: {:.2} ms (Merge {:.2} ms) • Delta: {sign}{delta_str}",
                            tr.toast_refreshed,
                            (scan_elapsed + merge_elapsed).as_secs_f64() * 1000.0,
                            merge_elapsed.as_secs_f64() * 1000.0,
                        ),
                        false,
                    ));
                }
                Ok(CommandOutcome::LiveSnapshot { first }) => {
                    if first {
                        self.nav_dir = NodeId::ROOT;
                    } else {
                        self.ensure_valid_nav_dir();
                    }
                    // Restore history after the final scan, when all Top 100 rows exist.
                }
                Ok(_) => {}
                Err(e) => {
                    self.status_toast = Some((e, true));
                }
            }
            ctx.request_repaint();
        }

        if self.vm.is_busy() {
            let interval_ms = if cfg!(windows) && self.vm.is_live_partial() {
                100
            } else {
                33
            };
            ctx.request_repaint_after(Duration::from_millis(interval_ms));
        }
    }

    /// Maus-Zurück/Vor-Tasten (Daumentasten) wie im Browser/Explorer; wirken auf das Panel unter dem Zeiger.
    fn handle_mouse_history(&mut self, ctx: &egui::Context) {
        if self.editor_modal.is_some()
            || self.prompt_modal.is_some()
            || self.search_modal.is_some()
            || self.preview_modal.is_some()
            || self.main_view != MainView::Details
        {
            return;
        }
        let (back, fwd, pos) = ctx.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Extra1),
                i.pointer.button_pressed(egui::PointerButton::Extra2),
                i.pointer.latest_pos(),
            )
        });
        if !back && !fwd {
            return;
        }
        let split_on = self.dual_pane && self.secondary_pane.is_some();
        let right =
            split_on && matches!((self.sec_pane_rect, pos), (Some(r), Some(p)) if r.contains(p));
        self.history_step_in(right, fwd);
    }

    /// Live-Aktualisierung: beobachtete Ordner nachführen und Änderungen von außen einlesen.
    fn update_live(&mut self) {
        let on = self.settings.live_refresh && self.main_view == MainView::Details;
        self.live.set_enabled(on);
        let left = on.then(|| self.current_location().map(|l| l.dir)).flatten();
        self.live.watch(0, left);
        let right = (on && self.dual_pane)
            .then(|| self.secondary_pane.as_ref().map(|sp| sp.current_dir_path()))
            .flatten();
        self.live.watch(1, right);

        // Eigene Änderungen (Löschen, Kopieren, Refresh …) nicht als "von außen" werten.
        let epochs = (
            self.vm.tree_generation(),
            self.secondary_pane
                .as_ref()
                .map_or(0, |sp| sp.vm.tree_generation()),
        );
        if epochs.0 != self.live_epoch.0 {
            self.live.rebase(0);
        }
        if epochs.1 != self.live_epoch.1 {
            self.live.rebase(1);
        }
        self.live_epoch = epochs;

        if !self.vm.is_busy() && self.live.take_changed(0) {
            let size = self
                .vm
                .store()
                .and_then(|s| s.get(self.nav_dir))
                .map_or(0, |n| n.file_count as u64 + n.dir_count as u64);
            if size <= 300_000 {
                let opts = self.scan_options();
                let _ = self.vm.start_refresh_subtree_async(self.nav_dir, opts);
            } else {
                let tr = self.settings.lang.strings();
                self.status_toast = Some((tr.live_changed_hint.into(), false));
            }
        }
        if self.live.take_changed(1) {
            let opts = self.scan_options();
            if let Some(sp) = self.secondary_pane.as_mut() {
                sp.refresh_current(&opts);
            }
        }
    }

    /// Ordner/Dateien aus dem Dateimanager aufs Fenster ziehen: im Panel darunter öffnen.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let (dropped, hovering, pos) = ctx.input(|i| {
            (
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .find(|p| !p.as_os_str().is_empty()),
                !i.raw.hovered_files.is_empty(),
                i.pointer.latest_pos(),
            )
        });
        let split_on = self.expert && self.dual_pane && self.secondary_pane.is_some();
        let over_right =
            split_on && matches!((self.sec_pane_rect, pos), (Some(r), Some(p)) if r.contains(p));
        if hovering {
            let tr = self.settings.lang.strings();
            let rect = match (over_right, self.sec_pane_rect) {
                (true, Some(r)) => r,
                _ => ctx.content_rect(),
            };
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("drop_overlay"),
            ));
            painter.rect_filled(rect, 8.0, self.palette.accent.gamma_multiply(0.18));
            painter.rect_stroke(
                rect.shrink(2.0),
                8.0,
                Stroke::new(2.0, self.palette.accent),
                egui::StrokeKind::Inside,
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                tr.drop_hint,
                FontId::proportional(20.0),
                self.palette.text_primary,
            );
        }
        let Some(path) = dropped else {
            return;
        };
        if self.editor_modal.is_some() || self.prompt_modal.is_some() {
            return;
        }
        let dir = if path.is_dir() {
            path.clone()
        } else {
            path.parent()
                .map(|p| p.to_path_buf())
                .unwrap_or(path.clone())
        };
        if !self.expert {
            self.start_scan(dir);
            return;
        }
        self.main_view = MainView::Details;
        if over_right {
            let opts = self.scan_options();
            let setup = self.pane_setup();
            if let Some(sp) = self.secondary_pane.as_mut() {
                match SecondaryPane::open(dir, &opts, setup) {
                    Ok(new_sp) => sp.replace_with(new_sp, true),
                    Err(e) => self.status_toast = Some((e, true)),
                }
            }
        } else {
            self.open_path(path);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // Ein abgefangenes Tab gilt nur für diesen Frame.
        let tab_pressed = std::mem::take(&mut self.pending_tab);
        if self.editor_modal.is_some() || self.prompt_modal.is_some() || self.search_modal.is_some()
        {
            return;
        }
        if self.main_view == MainView::Hardlinks {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.egui_wants_keyboard_input() {
                self.main_view = MainView::Details;
            }
            return;
        }
        // Strg+L / Alt+D: Pfad eintippen (wie Explorer, Dolphin, Browser); Cmd+L auf dem Mac.
        if ctx.input(|i| {
            ((i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::L))
                || (i.modifiers.alt && !i.modifiers.ctrl && i.key_pressed(Key::D))
        }) {
            self.focus_path = Some(true);
            return;
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        // Tabs: Strg+T neu (aktueller Ordner), Strg+W schließen, Strg+Tab / Strg+Bild auf/ab wechseln.
        let (t_new, t_close, t_next, t_prev) = ctx.input(|i| {
            let c = i.modifiers.ctrl || i.modifiers.command;
            (
                c && i.key_pressed(Key::T),
                c && i.key_pressed(Key::W),
                c && ((i.key_pressed(Key::Tab) && !i.modifiers.shift)
                    || i.key_pressed(Key::PageDown)),
                c && ((i.key_pressed(Key::Tab) && i.modifiers.shift) || i.key_pressed(Key::PageUp)),
            )
        });
        if t_new {
            if let Some(dir) = self.current_location().map(|l| l.dir) {
                self.new_tab(dir);
            }
            return;
        }
        if t_close {
            self.close_tab(self.active_tab);
            return;
        }
        if (t_next || t_prev) && self.tabs.len() > 1 {
            let n = self.tabs.len();
            let to = if t_next {
                (self.active_tab + 1) % n
            } else {
                (self.active_tab + n - 1) % n
            };
            self.switch_tab(to);
            return;
        }
        let (
            f3,
            f4,
            shift_f4,
            f5,
            f6,
            shift_f6,
            f7,
            f8,
            f9,
            del,
            shift_del,
            esc,
            up,
            down,
            left,
            right,
            enter,
            space,
            key_m,
            key_c,
            ctrl_a,
            ctrl_f,
            ctrl_h,
            ctrl_r,
            shift_held,
            ctrl_slot,
            backsp,
            pgup,
            pgdn,
            home,
            end,
        ) = ctx.input(|i| {
            let ctrl = i.modifiers.ctrl || i.modifiers.command;
            let shift = i.modifiers.shift;
            let slot = if ctrl {
                if i.key_pressed(Key::Num1) {
                    Some(0)
                } else if i.key_pressed(Key::Num2) {
                    Some(1)
                } else if i.key_pressed(Key::Num3) {
                    Some(2)
                } else if i.key_pressed(Key::Num4) {
                    Some(3)
                } else if i.key_pressed(Key::Num5) {
                    Some(4)
                } else {
                    None
                }
            } else {
                None
            };
            (
                i.key_pressed(Key::F3),
                i.key_pressed(Key::F4) && !shift,
                i.key_pressed(Key::F4) && shift,
                i.key_pressed(Key::F5),
                i.key_pressed(Key::F6) && !shift,
                i.key_pressed(Key::F6) && shift,
                i.key_pressed(Key::F7),
                i.key_pressed(Key::F8),
                i.key_pressed(Key::F9),
                i.key_pressed(Key::Delete) && !shift,
                i.key_pressed(Key::Delete) && shift,
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Space),
                i.key_pressed(Key::M) && !ctrl && !i.modifiers.alt,
                i.key_pressed(Key::C) && !ctrl && !i.modifiers.alt,
                ctrl && i.key_pressed(Key::A),
                ctrl && i.key_pressed(Key::F),
                ctrl && i.key_pressed(Key::H),
                ctrl && i.key_pressed(Key::R),
                shift,
                slot,
                i.key_pressed(Key::Backspace),
                i.key_pressed(Key::PageUp),
                i.key_pressed(Key::PageDown),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
            )
        });

        if esc {
            if self.preview_modal.is_some() {
                self.preview_modal = None;
                return;
            } else if self.pending_perm_delete.is_some() {
                self.pending_perm_delete = None;
            } else if self.show_errors_modal {
                self.show_errors_modal = false;
            } else if self.multi_selected.len() > 1 {
                self.multi_selected.clear();
                if let Some(sel) = self.vm.selected() {
                    self.multi_selected.insert(sel);
                }
            } else if matches!(
                self.main_view,
                MainView::Settings | MainView::Log | MainView::Excludes
            ) {
                self.main_view = self.prev_view;
            } else if self.vm.is_busy() {
                self.vm.cancel_active_job();
            }
        }
        if let Some((prev, parent_dir)) = &self.preview_modal {
            if space {
                self.preview_modal = None;
            } else if f4 && matches!(prev.kind, FilePreviewKind::Text { .. }) {
                // F4 aus der Vorschau: dieselbe Datei im Editor öffnen.
                let (path, parent_dir) = (prev.path.clone(), *parent_dir);
                self.open_editor_path(path, parent_dir);
            }
            return;
        }
        if matches!(self.main_view, MainView::Settings | MainView::Excludes) {
            return;
        }

        // Strg+Z: letzte umkehrbare Aktion (Papierkorb/Verschieben) rückgängig – wie `u` in der TUI
        if ctx.input(|i| {
            (i.modifiers.ctrl || i.modifiers.command) && !i.modifiers.shift && i.key_pressed(Key::Z)
        }) {
            self.undo_last_action();
            return;
        }

        // Split-Ansicht: Tab wechselt das aktive Panel; alle Tasten wirken dann auf dieses Panel.
        let split_on =
            self.dual_pane && self.secondary_pane.is_some() && self.main_view == MainView::Details;
        if !split_on {
            self.right_active = false;
        }
        if tab_pressed && split_on {
            self.selection_anchor = None;
            if let Some(sp) = self.secondary_pane.as_mut() {
                sp.anchor = None;
            }
            self.right_active = !self.right_active;
            if self.right_active {
                if let Some(sp) = self.secondary_pane.as_mut() {
                    if sp.selected.is_none() {
                        sp.selected = sp.vm.children_rows(sp.nav_dir).first().map(|r| r.id);
                    }
                }
            }
            return;
        }
        // Zurück/Vor: Alt+Links/Rechts (Windows/Linux), Cmd+[ / Cmd+] (macOS) – wirkt im aktiven Panel.
        let (hist_back, hist_fwd) = ctx.input(|i| {
            let alt = i.modifiers.alt && !i.modifiers.ctrl && !i.modifiers.shift;
            let cmd = i.modifiers.mac_cmd && !i.modifiers.shift;
            (
                (alt && i.key_pressed(Key::ArrowLeft)) || (cmd && i.key_pressed(Key::OpenBracket)),
                (alt && i.key_pressed(Key::ArrowRight))
                    || (cmd && i.key_pressed(Key::CloseBracket)),
            )
        });
        if hist_back || hist_fwd {
            self.history_step_in(split_on && self.right_active, hist_fwd);
            return;
        }
        if self.search_panel_active() {
            if esc || backsp {
                self.panels[usize::from(self.right_active)].open = false;
            }
            return;
        }
        if split_on && self.right_active {
            if f9 {
                self.toggle_dual_pane();
                return;
            }
            // Globale Tasten, unabhängig vom aktiven Panel
            if ctrl_h && self.settings.mc_features.search_filter {
                let next = !self.vm.show_hidden();
                let _ = self.vm.dispatch(Command::SetShowHidden(next));
                if let Some(sp) = &mut self.secondary_pane {
                    let _ = sp.vm.dispatch(Command::SetShowHidden(next));
                }
                return;
            }
            if ctrl_f && self.settings.mc_features.search_filter {
                // Search the active Commander pane.
                self.search_modal = Some(GuiSearchModal {
                    right: self.right_active,
                    query: String::new(),
                    results: Vec::new(),
                });
                return;
            }
            if ctrl_slot.is_some() {
                self.status_toast = Some((
                    if self.settings.lang == Lang::De {
                        "Verschiebeziele (Strg+1..5) gelten für das linke Panel (Tab).".into()
                    } else {
                        "Move targets (Ctrl+1..5) apply to the left pane (Tab).".into()
                    },
                    true,
                ));
                return;
            }
            if ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::U)) {
                self.swap_panes();
                return;
            }
            let insert = ctx.input(|i| i.key_pressed(Key::Insert));
            self.handle_secondary_keys(SecKeys {
                up,
                down,
                pgup,
                pgdn,
                home,
                end,
                shift: shift_held,
                enter,
                right,
                left,
                backsp,
                space,
                insert,
                ctrl_a,
                esc,
                f3,
                f4,
                f5: f5 || key_c,
                f6: f6 || key_m,
                shift_f6,
                f7,
                f8: f8 || del,
                ctrl_r,
                shift_f4,
                shift_del,
            });
            return;
        }

        if self.main_view != MainView::Details
            && (del || shift_del || f8 || f6 || shift_f6 || key_m || key_c)
        {
            return;
        }
        if self.main_view == MainView::Ring
            && (esc || backsp)
            && self.analysis.more.take().is_some()
        {
            return;
        }
        if (space || f3) && self.basket_open {
            if let Some(id) = self.basket_preview.take() {
                self.open_preview(id);
                return;
            }
        }
        if space || f3 {
            let id = match self.main_view {
                MainView::TopFiles => self.top_sel,
                MainView::Ring => self.vm.selected(),
                _ => None,
            };
            if let Some(id) = id.filter(|&id| {
                self.vm
                    .store()
                    .and_then(|s| s.get(id))
                    .is_some_and(|n| !n.is_dir())
            }) {
                self.open_preview(id);
                return;
            }
        }
        if backsp {
            if self.returning_to_top_files() {
                self.history_step(false);
            } else {
                self.navigate_up();
            }
            return;
        }

        // B: Auswahl zum Löschen vormerken / Vormerkung aufheben.
        let key_b = ctx.input(|i| {
            i.key_pressed(Key::B) && !i.modifiers.ctrl && !i.modifiers.command && !i.modifiers.alt
        });
        if key_b && self.main_view == MainView::Details && self.vm.store().is_some() {
            let ids = self.selected_action_nodes();
            self.toggle_basket_nodes(&ids);
            return;
        }

        let insert_key = ctx.input(|i| i.key_pressed(Key::Insert));
        // Volle Explorer-Tastaturnavigation & Mehrfachauswahl (Shift+Pfeile, Ctrl+A, Einfg) in Details
        if self.main_view == MainView::Details
            && self.vm.store().is_some()
            && (ctrl_a
                || insert_key
                || up
                || down
                || pgup
                || pgdn
                || home
                || end
                || right
                || enter
                || space
                || left)
        {
            let tree = self.size_tree_active();
            let rows = self.details_rows();
            if !rows.is_empty() {
                let ordered: Vec<NodeId> = rows.iter().map(|r| r.id).collect();
                let cursor = self
                    .vm
                    .selected()
                    .and_then(|sel| ordered.iter().position(|&id| id == sel));
                let cur_idx = cursor.unwrap_or(0);

                if ctrl_a {
                    self.multi_selected.clear();
                    for &id in &ordered {
                        if id != NodeId::ROOT {
                            self.multi_selected.insert(id);
                        }
                    }
                    self.selection_anchor = ordered.first().copied();
                } else if insert_key {
                    let cur = ordered[cur_idx];
                    let only_cursor =
                        self.multi_selected.len() == 1 && self.multi_selected.contains(&cur);
                    if !only_cursor && cur != NodeId::ROOT && !self.multi_selected.remove(&cur) {
                        self.multi_selected.insert(cur);
                    }
                    let nxt = ordered[(cur_idx + 1).min(ordered.len() - 1)];
                    self.selection_anchor = Some(nxt);
                    let _ = self.vm.dispatch(Command::Select(Some(nxt)));
                    self.kbd_scroll = true;
                } else if up || down || pgup || pgdn || home || end {
                    let next_idx = if up {
                        cur_idx.saturating_sub(1)
                    } else if down {
                        cursor.map_or(0, |i| (i + 1).min(ordered.len() - 1))
                    } else if pgup {
                        cur_idx.saturating_sub(15)
                    } else if pgdn {
                        (cur_idx + 15).min(ordered.len() - 1)
                    } else if home {
                        0
                    } else {
                        ordered.len() - 1
                    };
                    let next_id = ordered[next_idx];
                    self.kbd_scroll = true;
                    if shift_held {
                        self.select_range_in_list(&ordered, next_id, false);
                    } else {
                        self.select_single(next_id);
                    }
                } else if right || enter {
                    let row = rows[cur_idx];
                    if tree && row.is_dir {
                        if !row.is_expanded || enter {
                            self.toggle_tree_folder(row.id);
                        } else if let Some(child) =
                            rows.get(cur_idx + 1).filter(|r| r.depth > row.depth)
                        {
                            self.select_single(child.id);
                            self.kbd_scroll = true;
                        }
                    } else if row.is_dir {
                        self.navigate_to_dir(row.id, true);
                    } else if enter {
                        self.open_preview(row.id);
                    }
                } else if space {
                    let row = rows[cur_idx];
                    if !row.is_dir {
                        self.open_preview(row.id);
                    }
                } else if tree && left {
                    let row = rows[cur_idx];
                    if row.is_expanded {
                        self.toggle_tree_folder(row.id);
                    } else if row.depth > 1 {
                        if let Some(parent) = self
                            .vm
                            .store()
                            .and_then(|s| s.get(row.id))
                            .map(|n| n.parent)
                        {
                            self.select_single(parent);
                            self.kbd_scroll = true;
                        }
                    } else {
                        self.navigate_up();
                    }
                } else if left {
                    self.navigate_up();
                }
            } else if left {
                self.navigate_up();
            }
        }

        if let Some(slot) = ctrl_slot {
            if self.settings.move_targets.len() > 1 && slot < self.settings.move_targets.len() {
                let targets = self.selected_action_nodes();
                self.trigger_move_nodes(targets, Some(slot));
                return;
            }
        }
        if f9 {
            self.toggle_dual_pane();
            return;
        }
        let ctrl_u =
            ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::U));
        if ctrl_u && self.dual_pane {
            self.swap_panes();
            return;
        }
        if f3 {
            let target = self.active_action_node();
            let is_file = self
                .vm
                .store()
                .and_then(|s| s.get(target))
                .map(|n| !n.is_dir())
                .unwrap_or(false);
            if is_file {
                self.open_preview(target);
                return;
            }
        }
        if f4 {
            let target = self.active_action_node();
            let is_file = self
                .vm
                .store()
                .and_then(|s| s.get(target))
                .map(|n| !n.is_dir())
                .unwrap_or(false);
            if is_file {
                self.open_editor(target);
                return;
            }
        }
        if shift_f4 && self.settings.mc_features.file_ops {
            self.open_new_file_prompt();
            return;
        }
        if shift_f6 && self.settings.mc_features.file_ops {
            let target = self.active_action_node();
            self.open_rename_prompt(target);
            return;
        }
        if f7 {
            self.open_mkdir_prompt();
            return;
        }
        if ctrl_f && self.settings.mc_features.search_filter && self.vm.store().is_some() {
            self.search_modal = Some(GuiSearchModal {
                right: false,
                query: String::new(),
                results: Vec::new(),
            });
            return;
        }
        if ctrl_h && self.settings.mc_features.search_filter {
            let next = !self.vm.show_hidden();
            let _ = self.vm.dispatch(Command::SetShowHidden(next));
            if let Some(sp) = &mut self.secondary_pane {
                let _ = sp.vm.dispatch(Command::SetShowHidden(next));
            }
            return;
        }
        if key_m || f6 {
            let targets = self.selected_action_nodes();
            self.trigger_commander_move(targets);
        }
        // F5 = Kopieren nur in der Split-Ansicht (Commander); sonst bleibt F5 = Ordner neu einlesen
        // (so dokumentiert in Tooltip & Statusleiste). Kopieren ohne Split: Taste C.
        if key_c || (f5 && self.dual_pane) {
            let targets = self.selected_action_nodes();
            self.trigger_commander_copy(targets);
        }
        if ctrl_r || (f5 && !self.dual_pane) {
            let target = self.active_action_node();
            self.trigger_subtree_refresh(target);
        }
        if del || f8 {
            let targets = self.selected_action_nodes();
            self.trigger_trash_nodes(targets);
        }
        if shift_del {
            let targets = self.selected_action_nodes();
            self.ask_permanent_delete_nodes(targets);
        }
    }
}

/// Kürzt einen Dateinamen in der **Mitte** (`sehr_langer_na…me.mp3`), sodass Anfang und
/// Erweiterung sichtbar bleiben. Liefert `(anzeige, wurde_gekürzt)`.
fn elide_middle_keep_ext(
    painter: &egui::Painter,
    name: &str,
    font: &FontId,
    max_w: f32,
) -> (String, bool) {
    let measure = |t: &str| {
        painter
            .layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    if max_w <= 0.0 || measure(name) <= max_w {
        return (name.to_string(), false);
    }
    let chars: Vec<char> = name.chars().collect();
    let n = chars.len();
    // Suffix: Erweiterung (max. 12 Zeichen) + 3 Zeichen davor bleiben immer sichtbar.
    let ext_len = name
        .rfind('.')
        .filter(|&i| i > 0)
        .map(|i| name[i..].chars().count())
        .filter(|&l| l <= 12)
        .unwrap_or(0);
    let suffix_len = (ext_len + 3).min(n / 2);
    let suffix: String = chars[n - suffix_len..].iter().collect();
    // Binärsuche über die Präfix-Länge (O(log n) Layouts, Galleys werden von egui gecacht).
    let (mut lo, mut hi) = (0usize, n - suffix_len);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cand: String = chars[..mid].iter().collect::<String>() + "…" + &suffix;
        if measure(&cand) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let out: String = chars[..lo].iter().collect::<String>() + "…" + &suffix;
    (out, true)
}

fn path_field_id() -> egui::Id {
    egui::Id::unique("k-dirsize-path-field")
}

impl eframe::App for DirectorySizeApp {
    /// In der Split-Ansicht gehört Tab dem Panelwechsel (wie im MC). Das Event wird hier vor
    /// egui entfernt, sonst gibt egui den Fokus zusätzlich an das erste Textfeld weiter.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if !self.expert
            || self.analysis.similar.is_open()
            || self.delete_job.is_some()
            || self.queued_delete.is_some()
            || self.photo_batch.is_some()
        {
            return;
        }
        // Im Pfadfeld gehört Tab der Ordner-Vervollständigung.
        if ctx.memory(|m| m.focused()) == Some(path_field_id()) {
            let mut pressed = false;
            raw_input.events.retain(|e| match e {
                egui::Event::Key {
                    key: Key::Tab,
                    pressed: p,
                    modifiers,
                    ..
                } if modifiers.is_none() => {
                    pressed |= *p;
                    false
                }
                _ => true,
            });
            if pressed {
                self.pending_path_complete = true;
            }
            return;
        }
        let split_on = self.dual_pane
            && self.secondary_pane.is_some()
            && self.main_view == MainView::Details
            && self.editor_modal.is_none()
            && self.prompt_modal.is_none()
            && self.search_modal.is_none()
            && self.preview_modal.is_none();
        if !split_on || ctx.egui_wants_keyboard_input() {
            return;
        }
        let mut pressed = false;
        raw_input.events.retain(|e| match e {
            egui::Event::Key {
                key: Key::Tab,
                pressed: p,
                modifiers,
                ..
            } if modifiers.is_none() => {
                pressed |= *p;
                false
            }
            _ => true,
        });
        if pressed {
            self.pending_tab = true;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if self.theme_applied != Some(self.settings.dark_mode) {
            self.palette = apply_theme(&ctx, self.settings.dark_mode);
            self.theme_applied = Some(self.settings.dark_mode);
        }

        if self.show_delete_job(ui) {
            return;
        }
        self.poll_jobs(&ctx);
        self.poll_update(&ctx);
        if let Some(z) = zoom::handle_input(&ctx, self.settings.ui_zoom, &mut self.zoom_wheel_acc) {
            self.set_ui_zoom(&ctx, z);
        }
        if self.transfer.is_some() {
            self.review_transfer(ui);
            return;
        }
        if self.hardlink_dialog(ui) {
            return;
        }
        self.poll_photo_batch(&ctx);
        if let Some(batch) = &self.photo_batch {
            let lang = self.settings.lang;
            let title = if batch.action == dirsize_analysis::duplicates::Action::Hardlink {
                lang.text("Hardlinks erstellen", "Creating hard links")
            } else {
                lang.text(
                    "Kopien in den Papierkorb verschieben",
                    "Moving copies to trash",
                )
            };
            batch
                .progress
                .dialog(&ctx, lang, title, false, batch.total as u64);
            return;
        }
        if self.photo_workspace(ui) {
            return;
        }
        if self.pending_perm_delete.is_none() {
            if self.expert {
                self.handle_shortcuts(&ctx);
                self.handle_mouse_history(&ctx);
                self.handle_dropped_files(&ctx);
                self.update_live();
            } else {
                self.guide_input(&ctx);
            }
        }
        self.sync_basket();
        self.basket_preview = None;
        if self.expert {
            self.show_top_bar(ui);
            self.show_scan_navigation(ui);
            self.show_status_bar(ui);
            self.show_receipt(ui);
            self.show_collector_strip(ui);
            if !self.size_tree_active() && self.main_view != MainView::Ring {
                self.show_mc_bar(ui);
                if (self.vm.store().is_some() && self.main_view == MainView::Details)
                    || matches!(
                        self.main_view,
                        MainView::Settings | MainView::Excludes | MainView::Log
                    )
                {
                    self.show_left_navbar(ui);
                }
            }
            self.show_basket_panel(ui);
            self.show_right_main_panel(ui);
        } else {
            self.show_guide(ui);
        }
        self.show_permanent_delete_modal(&ctx);
        self.show_scan_errors_modal(&ctx);
        self.show_preview_modal(&ctx);
        self.show_editor_modal(&ctx);
        self.show_prompt_modal(&ctx);
        self.show_search_modal(&ctx);
        self.show_bookmarks_modal(&ctx);
        self.show_update_dialog(&ctx);
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    mac_app_store::configure_storage();

    let help = std::env::args_os()
        .skip(1)
        .any(|s| s == "--help" || s == "-h" || s == "/?");
    let initial_path = if help || platform::MAC_APP_STORE {
        None
    } else {
        std::env::args_os().nth(1).map(PathBuf::from)
    };
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_drag_and_drop(!platform::MAC_APP_STORE)
            .with_title("K-LANI DirectorySize (k-dirsize)")
            .with_app_id("k-dirsize")
            .with_icon(theme::build_window_icon())
            .with_inner_size([1360.0, 820.0])
            .with_min_inner_size([920.0, 540.0]),
        ..Default::default()
    };

    eframe::run_native(
        "k-dirsize",
        native_options,
        Box::new(move |cc| {
            let mut app = DirectorySizeApp::new(initial_path, cc.egui_ctx.clone());
            if help {
                app.main_view = MainView::Settings;
                app.open_cli_help = true;
            }
            Ok(Box::new(app))
        }),
    )
}
