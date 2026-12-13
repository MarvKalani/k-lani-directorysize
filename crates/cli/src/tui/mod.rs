#[cfg(any(unix, windows))]
mod event_loop;
#[cfg(any(unix, windows))]
mod render_overlays;
#[cfg(any(unix, windows))]
mod render_panes;
#[cfg(any(unix, windows))]
mod term;

use dirsize_core::{
    apply_chmod, create_archive, create_symlink_in_dir, extract_archive, format_unix_mode,
    is_supported_archive, read_file_preview, rename_entry, save_shared_settings_patch,
    search_store, settings_conf_path, wildcard_match, ActionKind, ActionLog, ActionLogEntry,
    DeleteMode, EditorDoc, FilePreview, FilePreviewKind, McFeatures, MoveTarget, NodeId,
    SharedSettingsPatch,
};
use dirsize_scanner::{BackendKind, ScanErrorEntry, ScanOptions};
use dirsize_viewmodel::{Command, CommandOutcome, DefaultSort, SizeMode, SortKey, ViewModel};
use render_overlays::{
    draw_bookmarks_frame, draw_editor_frame, draw_help_frame, draw_preview_frame,
    draw_search_frame, draw_settings_frame, editor_visual_rows, preview_total_lines,
};
use render_panes::{draw_dual_frame, draw_frame};
use std::collections::HashSet;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command as ProcessCommand, Stdio};
use std::time::Duration;
use term::{
    clipboard_copy, clipboard_paste, open_external_detached, read_event, terminal_size, InputEvent,
    RawTerminalGuard,
};

#[derive(Copy, Clone, Eq, PartialEq)]
enum Lang {
    De,
    En,
}

impl Lang {
    fn as_config_str(self) -> &'static str {
        match self {
            Self::De => "de",
            Self::En => "en",
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum Heatmap {
    YellowGreen,
    CyanBlue,
    VioletIndigo,
    RedGreen,
}

impl Heatmap {
    fn next(self) -> Self {
        match self {
            Self::YellowGreen => Self::CyanBlue,
            Self::CyanBlue => Self::VioletIndigo,
            Self::VioletIndigo => Self::RedGreen,
            Self::RedGreen => Self::YellowGreen,
        }
    }

    fn as_config_str(self) -> &'static str {
        match self {
            Self::YellowGreen => "yellow_green",
            Self::CyanBlue => "cyan_blue",
            Self::VioletIndigo => "violet_indigo",
            Self::RedGreen => "red_green",
        }
    }

    fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::YellowGreen, Lang::De) => "Gelb→Grün",
            (Self::YellowGreen, Lang::En) => "Yellow→Green",
            (Self::CyanBlue, Lang::De) => "Cyan→Blau",
            (Self::CyanBlue, Lang::En) => "Cyan→Blue",
            (Self::VioletIndigo, Lang::De) => "Violett→Indigo",
            (Self::VioletIndigo, Lang::En) => "Violet→Indigo",
            (Self::RedGreen, Lang::De) => "Rot→Grün",
            (Self::RedGreen, Lang::En) => "Red→Green",
        }
    }

    fn rgb(self, ratio: f32) -> (u8, u8, u8) {
        let t = ratio.clamp(0.0, 1.0);
        let lerp = |a: [u8; 3], b: [u8; 3], u: f32| -> (u8, u8, u8) {
            (
                (a[0] as f32 + (b[0] as f32 - a[0] as f32) * u).round() as u8,
                (a[1] as f32 + (b[1] as f32 - a[1] as f32) * u).round() as u8,
                (a[2] as f32 + (b[2] as f32 - a[2] as f32) * u).round() as u8,
            )
        };
        match self {
            Self::YellowGreen => {
                if t < 0.5 {
                    lerp([34, 197, 94], [132, 204, 22], t * 2.0)
                } else {
                    lerp([132, 204, 22], [250, 204, 21], (t - 0.5) * 2.0)
                }
            }
            Self::CyanBlue => lerp([59, 130, 246], [34, 211, 238], t),
            Self::VioletIndigo => lerp([99, 102, 241], [192, 132, 252], t),
            Self::RedGreen => {
                if t < 0.5 {
                    lerp([34, 197, 94], [245, 158, 11], t * 2.0)
                } else {
                    lerp([245, 158, 11], [239, 68, 68], (t - 0.5) * 2.0)
                }
            }
        }
    }
}

/// Node ids of the list tab on screen (Top files or Cleanup). A macro rather than a method so
/// callers can borrow `pane.vm` mutably at the same time.
macro_rules! ids {
    ($pane:expr) => {
        match $pane.tab {
            Tab::Cleanup => &$pane.cleanup_ids[..],
            _ => &$pane.top_files_cache[..],
        }
    };
}
pub(super) use ids;

#[derive(Copy, Clone, Eq, PartialEq)]
enum Tab {
    Details,
    TopFiles,
    /// Cleanup finds (build output, caches, dependencies, leftovers), as in the desktop app.
    Cleanup,
    Extensions,
    Errors,
}

#[derive(Clone, Eq, PartialEq)]
enum ConfirmMode {
    Trash(Vec<NodeId>),
    Permanent(Vec<NodeId>),
    Move(Vec<NodeId>, MoveTarget),
    Copy(Vec<NodeId>, MoveTarget),
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum SplitOrientation {
    Auto,
    SideBySide,
    TopBottom,
}

impl SplitOrientation {
    fn is_side_by_side(self, cols: usize) -> bool {
        match self {
            Self::Auto => cols >= 100,
            Self::SideBySide => true,
            Self::TopBottom => false,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Auto => Self::SideBySide,
            Self::SideBySide => Self::TopBottom,
            Self::TopBottom => Self::Auto,
        }
    }

    fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Auto, _) => "Auto",
            (Self::SideBySide, Lang::De) => "Links|Rechts",
            (Self::SideBySide, Lang::En) => "Left|Right",
            (Self::TopBottom, Lang::De) => "Oben/Unten",
            (Self::TopBottom, Lang::En) => "Top/Bottom",
        }
    }
}

#[derive(Clone)]
enum PendingAfterTarget {
    None,
    Move(Vec<NodeId>),
    Copy(Vec<NodeId>),
    AddInSettings,
    Mkdir(PathBuf),
    ChdirActive,
    Rename(PathBuf),
    NewFile(PathBuf),
    Filter,
    TopFilter,
    TopExport,
    TreeSearch,
    SelectPattern(bool),
    ShellCmd(PathBuf),
    Chmod(PathBuf),
    ExtractArchive(PathBuf),
    CreateArchive {
        base_dir: PathBuf,
        rel_names: Vec<String>,
    },
}

struct TargetPrompt {
    input: String,
    pending: PendingAfterTarget,
}

struct SettingsOverlay {
    cursor: usize,
    scroll: usize,
}

struct SearchOverlay {
    query: String,
    results: Vec<(NodeId, u64, PathBuf)>,
    cursor: usize,
    scroll: usize,
}

struct BookmarksOverlay {
    cursor: usize,
}

struct PreviewOverlay {
    preview: FilePreview,
    scroll: usize,
}

struct EditorOverlay {
    doc: EditorDoc,
    scroll_row: usize,
    scroll_col: usize,
    parent_dir_id: Option<NodeId>,
    find_mode: bool,
    find_query: String,
    confirm_quit: bool,
    message: String,
}

struct TuiPrefs {
    default_mode: String,
    lang: Lang,
    heatmap: Heatmap,
    ctrl_c_copy: bool,
    editor_line_numbers: bool,
    editor_word_wrap: bool,
    audit_log_enabled: bool,
    default_sort: DefaultSort,
    start_split: bool,
    mc_features: McFeatures,
    move_targets: Vec<MoveTarget>,
    active_move_target: usize,
    bookmarks: Vec<MoveTarget>,
}

struct CursorAnchor {
    candidate_paths: Vec<PathBuf>,
    screen_offset: usize,
}

struct PaneState {
    vm: ViewModel,
    root_path: PathBuf,
    backend_name: &'static str,
    threads_used: usize,
    scan_elapsed: Duration,
    total_errors: u64,
    error_samples: Vec<ScanErrorEntry>,
    /// Drive used vs. scan found (whole-drive scans only), frozen when the scan finished.
    space: Option<dirsize_core::hidden_space::SpaceCheck>,
    tab: Tab,
    cursor: usize,
    scroll: usize,
    marked: HashSet<NodeId>,
    top_files_cache: Vec<NodeId>,
    top_filter: String,
    top_mode: Option<SizeMode>,
    /// Cleanup finds and their node ids (same order), computed when the tab is opened.
    cleanup_cache: Vec<dirsize_core::cleanup::Finding>,
    cleanup_ids: Vec<NodeId>,
    cleanup_gen: Option<u64>,
    cleanup_rules: Vec<dirsize_core::cleanup::Rule>,
    ext_cache: Vec<(String, dirsize_core::ExtensionStat)>,
    cache_gen: u64,
}

fn parse_top_filter(raw: &str) -> Result<dirsize_core::report::FileFilter, String> {
    let mut parts = raw.split_whitespace();
    let ext = parts.next().unwrap_or("");
    let err = "*.jpg 10 30  (MiB, Tage / days)";
    let min_mib = parts.next().unwrap_or("0").parse().map_err(|_| err)?;
    let min_age_days = parts.next().unwrap_or("0").parse().map_err(|_| err)?;
    if parts.next().is_some() {
        return Err(err.into());
    }
    Ok(dirsize_core::report::FileFilter {
        extension: if ext == "*" {
            String::new()
        } else {
            ext.to_owned()
        },
        min_mib,
        min_age_days,
    })
}

impl PaneState {
    fn scan(
        path: PathBuf,
        scan_opts: &ScanOptions,
        default_sort: DefaultSort,
    ) -> Result<Self, String> {
        let mut vm = ViewModel::default();
        let _ = vm.dispatch(default_sort.command(SizeMode::Allocated));
        let outcome = vm.dispatch(Command::ScanSync {
            path: path.clone(),
            options: scan_opts.clone(),
        })?;
        let (backend_name, threads_used, scan_elapsed, total_errors, error_samples) = match outcome
        {
            CommandOutcome::Scanned {
                backend,
                threads,
                elapsed,
                errors,
                error_samples,
                denied_dirs,
                ..
            } => {
                let space = vm
                    .store()
                    .filter(|_| scan_opts.one_file_system)
                    .and_then(|store| {
                        dirsize_scanner::space_check(
                            &path,
                            store.root().allocated_size,
                            denied_dirs.len(),
                            scan_opts.exclude.len(),
                        )
                    });
                (backend, threads, elapsed, errors, (error_samples, space))
            }
            _ => unreachable!(),
        };
        let (error_samples, space) = error_samples;
        let mut pane = Self {
            vm,
            root_path: path,
            backend_name,
            threads_used,
            scan_elapsed,
            total_errors,
            error_samples,
            space,
            tab: Tab::Details,
            cursor: 0,
            scroll: 0,
            marked: HashSet::new(),
            top_files_cache: Vec::new(),
            top_filter: String::new(),
            top_mode: None,
            cleanup_cache: Vec::new(),
            cleanup_ids: Vec::new(),
            cleanup_gen: None,
            cleanup_rules: dirsize_core::cleanup::configured_rules(),
            ext_cache: Vec::new(),
            cache_gen: 0,
        };
        pane.sync_caches();
        Ok(pane)
    }

    fn set_top_filter(&mut self, raw: String) -> Result<(), String> {
        parse_top_filter(&raw)?;
        self.top_filter = raw;
        self.top_mode = None;
        self.marked.clear();
        self.cursor = 0;
        self.scroll = 0;
        self.sync_caches();
        Ok(())
    }
    fn export_top(&self, path: &std::path::Path, lang: Lang) -> Result<(), String> {
        let kind =
            dirsize_analysis::report::FormatKind::from_path(path).ok_or("CSV, HTML, XLSX, PDF")?;
        let store = self.vm.store().ok_or("No scan")?;
        kind.save(
            path,
            store,
            NodeId::ROOT,
            &self.top_files_cache,
            lang == Lang::De,
            &dirsize_core::report::Column::ALL,
        )
        .map_err(|e| e.to_string())
    }
    fn sync_caches(&mut self) {
        let cur_gen = self.vm.store().map(|s| s.generation()).unwrap_or(0);
        if cur_gen != self.cache_gen || self.top_mode != Some(self.vm.size_mode()) {
            if let Some(store) = self.vm.store() {
                let by_alloc = self.vm.size_mode() == SizeMode::Allocated;
                self.top_mode = Some(self.vm.size_mode());
                let f = parse_top_filter(&self.top_filter).unwrap_or_default();
                self.top_files_cache = f.largest(store, NodeId::ROOT, 100, by_alloc);
                self.ext_cache = store.extensions_in_subtree(NodeId::ROOT, 50, by_alloc);
                self.marked
                    .retain(|&id| store.get(id).map(|n| !n.is_deleted()).unwrap_or(false));
            }
            self.cache_gen = cur_gen;
        }
        // Cleanup finds walk the whole tree: only when the tab is open and the tree changed.
        if self.tab == Tab::Cleanup && self.cleanup_gen != Some(cur_gen) {
            if let Some(store) = self.vm.store() {
                let home = dirsize_core::cleanup::user_home();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                self.cleanup_cache =
                    dirsize_core::cleanup::find(store, &self.cleanup_rules, home.as_deref(), now);
                self.cleanup_ids = self.cleanup_cache.iter().map(|f| f.node).collect();
            }
            self.cleanup_gen = Some(cur_gen);
        }
    }

    fn total_items(&mut self) -> usize {
        match self.tab {
            Tab::Details => self.vm.visible_rows().len(),
            Tab::TopFiles => self.top_files_cache.len(),
            Tab::Cleanup => self.cleanup_ids.len(),
            Tab::Extensions => self.ext_cache.len(),
            Tab::Errors => self.error_tab_lines(Lang::En).len(),
        }
    }

    /// Node under the cursor in the Details or Top-files list.
    fn cursor_node(&mut self) -> Option<NodeId> {
        match self.tab {
            Tab::Details => self.vm.visible_rows().get(self.cursor).map(|r| r.id),
            Tab::TopFiles | Tab::Cleanup => ids!(self).get(self.cursor).copied(),
            _ => None,
        }
    }

    /// "What is this, can it go?" for a node (built-in knowledge, then the cleanup rules).
    fn explain_node(&self, id: NodeId, lang: Lang) -> Option<dirsize_core::explain::Explanation> {
        if id == NodeId::ROOT {
            return None;
        }
        let store = self.vm.store()?;
        if let Some((finding, reason)) = self
            .cleanup_cache
            .iter()
            .find(|f| f.node == id)
            .and_then(|f| f.installer_reason.as_ref().map(|r| (f, r)))
        {
            let de = lang == Lang::De;
            return Some(dirsize_core::explain::Explanation {
                what: reason.label(de),
                how: self.cleanup_rules[finding.rule].warning(de).to_string(),
                verdict: dirsize_core::explain::Verdict::Review,
            });
        }
        if let Some(f) = self.cleanup_cache.iter().find(|f| f.node == id) {
            let de = lang == Lang::De;
            return Some(dirsize_core::explain::Explanation {
                what: format!(
                    "{} · {}",
                    f.risk.label(de),
                    self.cleanup_rules[f.rule].label(de)
                ),
                how: self.cleanup_rules[f.rule].warning(de).to_owned(),
                verdict: if f.risk == dirsize_core::cleanup::Risk::Low {
                    dirsize_core::explain::Verdict::CanGo
                } else {
                    dirsize_core::explain::Verdict::Review
                },
            });
        }
        let home = dirsize_core::cleanup::user_home();
        dirsize_core::explain::explain(
            store,
            id,
            &self.cleanup_rules,
            home.as_deref(),
            lang == Lang::De,
        )
    }

    /// Lines of the "E" view: "Where is the rest?" for whole-drive scans, then skipped paths.
    fn error_tab_lines(&self, lang: Lang) -> Vec<String> {
        let de = lang == Lang::De;
        let mut out = Vec::new();
        if let Some(check) = &self.space {
            out.push(
                if de {
                    "Wo ist der Rest?"
                } else {
                    "Where is the rest?"
                }
                .to_string(),
            );
            out.extend(
                check
                    .lines(de, |b| fmt_size(b, lang))
                    .into_iter()
                    .map(|l| format!("  {l}")),
            );
            out.push(String::new());
        }
        out.extend(
            self.error_samples
                .iter()
                .map(|e| format!("{} -> {}", e.path.display(), e.reason)),
        );
        out
    }

    /// Status line hint after a scan when the drive uses clearly more than the scan found.
    /// Width of the "Find" column in the Cleanup tab: the longest label, at most a third of the screen.
    fn cleanup_find_width(&self, cols: usize, lang: Lang) -> usize {
        let de = lang == Lang::De;
        let longest = self
            .cleanup_cache
            .iter()
            .map(|f| self.cleanup_rules[f.rule].label(de).chars().count())
            .max()
            .unwrap_or(0);
        longest.clamp(12, (cols / 3).max(12))
    }

    fn space_hint(&self, lang: Lang) -> Option<String> {
        let check = self.space.as_ref()?;
        matches!(
            check.verdict(),
            dirsize_core::hidden_space::Verdict::Hidden(_)
        )
        .then(|| {
            format!(
                "{}  {}",
                check.headline(lang == Lang::De, |b| fmt_size(b, lang)),
                if lang == Lang::De {
                    "(E: warum)"
                } else {
                    "(E: why)"
                }
            )
        })
    }

    fn clamp_view(&mut self, view_h: usize) {
        let total = self.total_items();
        if total == 0 {
            self.cursor = 0;
            self.scroll = 0;
        } else {
            if self.cursor >= total {
                self.cursor = total - 1;
            }
            if self.cursor < self.scroll {
                self.scroll = self.cursor;
            } else if self.cursor >= self.scroll + view_h {
                self.scroll = self.cursor + 1 - view_h;
            }
        }
    }

    fn current_dir_path(&mut self) -> PathBuf {
        let current = self.cursor_node();
        let Some((id, store)) = current.zip(self.vm.store()) else {
            return self.root_path.clone();
        };
        let path = store.full_path(id);
        if store.get(id).is_some_and(|n| n.is_dir()) {
            path
        } else {
            path.parent().unwrap_or(&self.root_path).to_path_buf()
        }
    }

    fn resolve_targets(&mut self) -> Vec<NodeId> {
        if self.marked.is_empty() {
            return self
                .cursor_node()
                .filter(|id| *id != NodeId::ROOT)
                .into_iter()
                .collect();
        }
        let visible: Vec<_> = match self.tab {
            Tab::Details => self
                .vm
                .visible_rows()
                .iter()
                .map(|r| r.id)
                .filter(|id| self.marked.contains(id))
                .collect(),
            Tab::Cleanup | Tab::TopFiles => ids!(self)
                .iter()
                .copied()
                .filter(|id| self.marked.contains(id))
                .collect(),
            _ => return Vec::new(),
        };
        let Some(store) = self.vm.store() else {
            return Vec::new();
        };
        let mut ids = store.dedup_selection(&visible);
        ids.sort_unstable();
        ids
    }

    fn refresh_dir_if_in_tree(&mut self, dir: &std::path::Path, scan_opts: &ScanOptions) {
        let tid = self.vm.store().and_then(|s| {
            s.find_node_by_path(dir).filter(|&nid| {
                s.get(nid)
                    .map(|n| n.is_dir() && !n.is_deleted())
                    .unwrap_or(false)
            })
        });
        if let Some(id) = tid {
            let _ = self.vm.dispatch(Command::RefreshSubtree {
                id,
                options: scan_opts.clone(),
            });
            self.sync_caches();
        }
    }
}

fn load_tui_prefs() -> TuiPrefs {
    let mut default_mode = "auto".to_string();
    let mut lang = detect_lang();
    let mut heatmap = Heatmap::YellowGreen;
    let mut ctrl_c_copy = true; // Standard: Windows/Notepad-Modus (Strg+C kopiert, q beendet!)
    let mut editor_line_numbers = true;
    let mut editor_word_wrap = false;
    let mut audit_log_enabled = true;
    let mut default_sort = DefaultSort::Size;
    let mut start_split = false;
    let mut mc_features = McFeatures::all();
    let mut move_targets = Vec::new();
    let mut active_move_target = 0usize;
    let mut bookmarks = Vec::new();
    let parse_b = |v: &str| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes");
    if let Some(path) = settings_conf_path() {
        if let Ok(content) = std::fs::read_to_string(path) {
            for line in content.lines() {
                if let Some((k, v)) = line.trim().split_once('=') {
                    match k.trim() {
                        "default_mode" => {
                            let m = v.trim();
                            if matches!(m, "auto" | "gui" | "tui") {
                                default_mode = m.to_string();
                            }
                        }
                        "lang" => {
                            lang = if v.trim().eq_ignore_ascii_case("de") {
                                Lang::De
                            } else {
                                Lang::En
                            };
                        }
                        "heatmap_preset" => {
                            heatmap = match v.trim() {
                                "cyan_blue" => Heatmap::CyanBlue,
                                "violet_indigo" => Heatmap::VioletIndigo,
                                "red_green" => Heatmap::RedGreen,
                                _ => Heatmap::YellowGreen,
                            };
                        }
                        "ctrl_c_copy" => ctrl_c_copy = parse_b(v),
                        "editor_line_numbers" => editor_line_numbers = parse_b(v),
                        "editor_word_wrap" => editor_word_wrap = parse_b(v),
                        "audit_log_enabled" => audit_log_enabled = parse_b(v),
                        "default_sort" => {
                            if let Some(d) = DefaultSort::parse(v) {
                                default_sort = d;
                            }
                        }
                        "start_split" => start_split = parse_b(v),
                        "feat_file_ops" => mc_features.file_ops = parse_b(v),
                        "feat_search_filter" => mc_features.search_filter = parse_b(v),
                        "feat_batch_select" => mc_features.batch_select = parse_b(v),
                        "feat_shell_tools" => mc_features.shell_tools = parse_b(v),
                        "feat_pro_extras" => mc_features.pro_extras = parse_b(v),
                        "move_target" => {
                            if let Some(t) = MoveTarget::from_config_value(v) {
                                move_targets.push(t);
                            }
                        }
                        "bookmark" => {
                            if let Some(bm) = MoveTarget::from_config_value(v) {
                                bookmarks.push(bm);
                            }
                        }
                        "active_move_target" => {
                            if let Ok(idx) = v.trim().parse::<usize>() {
                                active_move_target = idx;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if !move_targets.is_empty() && active_move_target >= move_targets.len() {
        active_move_target = 0;
    }
    TuiPrefs {
        default_mode,
        lang,
        heatmap,
        ctrl_c_copy,
        editor_line_numbers,
        editor_word_wrap,
        audit_log_enabled,
        default_sort,
        start_split,
        mc_features,
        move_targets,
        active_move_target,
        bookmarks,
    }
}

fn detect_lang() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let low = val.trim().to_ascii_lowercase();
            if !low.is_empty() && low != "c" && low != "posix" {
                return if low.starts_with("de") {
                    Lang::De
                } else {
                    Lang::En
                };
            }
        }
    }
    Lang::En
}

fn fmt_size(bytes: u64, lang: Lang) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    let s = format!("{val:.1} {}", UNITS[idx]);
    if lang == Lang::De {
        s.replace('.', ",")
    } else {
        s
    }
}

fn fmt_int(n: u64, lang: Lang) -> String {
    let sep = if lang == Lang::De { '.' } else { ',' };
    let d = n.to_string();
    let len = d.len();
    if len <= 3 {
        return d;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in d.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

fn fmt_date(unix_secs: i64, lang: Lang) -> String {
    if unix_secs <= 0 {
        return "-".into();
    }
    let (year, m, d) = dirsize_core::civil_from_days(unix_secs.div_euclid(86_400));
    match lang {
        Lang::De => format!("{d:02}.{m:02}.{year:04}"),
        Lang::En => format!("{year:04}-{m:02}-{d:02}"),
    }
}

/// Wie `truncate_chars`, kürzt aber in der **Mitte**, damit Anfang (inkl. Einrückung/Icon)
/// und Dateiendung sichtbar bleiben: `llama-finetune-st…8000.safetensors`.
/// Neutralisiert dabei Terminal-Escape- & Unicode-Bidi-Zeichen aus Dateinamen.
fn truncate_name_mid(s: &str, max_chars: usize) -> String {
    let clean = dirsize_core::sanitize_terminal_text(s);
    let chars: Vec<char> = clean.chars().collect();
    let n = chars.len();
    if n <= max_chars || max_chars < 8 {
        return truncate_chars(&clean, max_chars);
    }
    let ext_len = clean
        .rfind('.')
        .map(|i| clean[i..].chars().count())
        .filter(|&l| l > 1 && l <= 12)
        .unwrap_or(0);
    let suffix_len = (ext_len + 4).min(max_chars / 2);
    let prefix_len = max_chars - 1 - suffix_len;
    let mut out: String = chars[..prefix_len].iter().collect();
    out.push('…');
    out.extend(chars[n - suffix_len..].iter());
    out
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let clean = dirsize_core::sanitize_terminal_text(s);
    let count = clean.chars().count();
    if count <= max_chars {
        let mut out = clean;
        for _ in count..max_chars {
            out.push(' ');
        }
        return out;
    }
    if max_chars <= 1 {
        return "…".into();
    }
    let mut out: String = clean.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Kürzt lange Pfade von LINKS (`…/ordner/datei.ext`), damit der Dateiname am Ende
/// immer vollständig lesbar bleibt (z. B. in Top-Dateien & der Statuszeile).
fn truncate_path_left(s: &str, max_chars: usize) -> String {
    let clean = dirsize_core::sanitize_terminal_text(s);
    let chars: Vec<char> = clean.chars().collect();
    let count = chars.len();
    if count <= max_chars {
        return clean;
    }
    if max_chars <= 1 {
        return "…".into();
    }
    let mut out = String::with_capacity(max_chars + 3);
    out.push('…');
    out.extend(chars[count - (max_chars - 1)..].iter());
    out
}

fn render_heat_bar(ratio: f32, width: usize, heatmap: Heatmap, is_sel: bool) -> String {
    let ratio = ratio.clamp(0.0, 1.0);
    let filled = ((ratio * width as f32).round() as usize).min(width);
    let (r, g, b) = heatmap.rgb(ratio);
    let bg = if is_sel { "\x1b[48;2;34;64;104m" } else { "" };
    let mut s = String::with_capacity(width * 4 + 48);
    s.push_str(bg);
    s.push_str(&format!("\x1b[38;2;{r};{g};{b}m"));
    for _ in 0..filled {
        s.push('█');
    }
    s.push_str("\x1b[38;2;66;78;100m");
    for _ in filled..width {
        s.push('░');
    }
    s.push_str("\x1b[0m");
    s
}

fn capture_cursor_anchor(
    vm: &mut ViewModel,
    tab: Tab,
    cursor: usize,
    scroll: usize,
    top_files: &[NodeId],
    removing: &[NodeId],
    keep_current: bool,
) -> CursorAnchor {
    let mut candidate_paths: Vec<PathBuf> = Vec::new();
    let screen_offset = cursor.saturating_sub(scroll);
    let removed_set: HashSet<NodeId> = removing.iter().copied().collect();

    let is_being_removed = |store: &dirsize_core::TreeStore, nid: NodeId| -> bool {
        if removed_set.is_empty() {
            return false;
        }
        store
            .ancestors(nid)
            .into_iter()
            .any(|a| removed_set.contains(&a))
    };

    let mut push_unique = |p: PathBuf| {
        if !candidate_paths.contains(&p) {
            candidate_paths.push(p);
        }
    };

    match tab {
        Tab::Details => {
            let rows = vm.visible_rows().to_vec();
            let Some(store) = vm.store() else {
                return CursorAnchor {
                    candidate_paths,
                    screen_offset,
                };
            };
            if let Some(cur_row) = rows.get(cursor) {
                let cur_parent = store.get(cur_row.id).map(|n| n.parent);
                if keep_current && !is_being_removed(store, cur_row.id) {
                    push_unique(store.full_path(cur_row.id));
                }
                // 1. Nächster nicht-entfernter Geschwisterknoten im selben Ordner unterhalb des Cursors
                for r in rows.iter().skip(cursor + 1) {
                    if store.get(r.id).map(|n| n.parent) == cur_parent
                        && !is_being_removed(store, r.id)
                    {
                        push_unique(store.full_path(r.id));
                        break;
                    }
                }
                // 2. Vorheriger nicht-entfernter Geschwisterknoten im selben Ordner oberhalb des Cursors
                for r in rows[..cursor].iter().rev() {
                    if store.get(r.id).map(|n| n.parent) == cur_parent
                        && !is_being_removed(store, r.id)
                    {
                        push_unique(store.full_path(r.id));
                        break;
                    }
                }
                // 3. Direkter Elternordner und darüberliegende Vorfahren (von unten nach oben)
                let mut ancs = store.ancestors(cur_row.id);
                ancs.reverse();
                for anc in ancs {
                    if anc != cur_row.id && !is_being_removed(store, anc) {
                        push_unique(store.full_path(anc));
                    }
                }
                // 4. Falls das alles fehlte: nächster nicht-entfernter Eintrag in der sichtbaren Liste
                for r in rows.iter().skip(cursor + 1) {
                    if !is_being_removed(store, r.id) {
                        push_unique(store.full_path(r.id));
                        break;
                    }
                }
                for r in rows[..cursor].iter().rev() {
                    if !is_being_removed(store, r.id) {
                        push_unique(store.full_path(r.id));
                        break;
                    }
                }
            }
        }
        Tab::TopFiles | Tab::Cleanup => {
            if let Some(store) = vm.store() {
                if let Some(&cid) = top_files.get(cursor) {
                    if keep_current && !is_being_removed(store, cid) {
                        push_unique(store.full_path(cid));
                    }
                }
                for &nid in top_files.iter().skip(cursor + 1) {
                    if !is_being_removed(store, nid) {
                        push_unique(store.full_path(nid));
                        break;
                    }
                }
                for &nid in top_files[..cursor.min(top_files.len())].iter().rev() {
                    if !is_being_removed(store, nid) {
                        push_unique(store.full_path(nid));
                        break;
                    }
                }
            }
        }
        _ => {}
    }

    CursorAnchor {
        candidate_paths,
        screen_offset,
    }
}

fn restore_cursor_anchor(
    anchor: &CursorAnchor,
    vm: &mut ViewModel,
    tab: Tab,
    cursor: &mut usize,
    scroll: &mut usize,
    list_height: usize,
    top_files: &[NodeId],
) {
    if anchor.candidate_paths.is_empty() {
        return;
    }
    let target_id = {
        let Some(store) = vm.store() else { return };
        anchor.candidate_paths.iter().find_map(|p| {
            store
                .find_node_by_path(p)
                .filter(|&nid| store.get(nid).map(|n| !n.is_deleted()).unwrap_or(false))
        })
    };
    let Some(found_id) = target_id else {
        return;
    };

    match tab {
        Tab::Details => {
            let _ = vm.dispatch(Command::RevealNode(found_id));
            let rows = vm.visible_rows();
            if let Some(new_idx) = rows.iter().position(|r| r.id == found_id) {
                *cursor = new_idx;
                let total = rows.len();
                let desired_scroll = new_idx.saturating_sub(anchor.screen_offset);
                let max_scroll = total.saturating_sub(list_height);
                *scroll = desired_scroll.min(max_scroll);
            }
        }
        Tab::TopFiles | Tab::Cleanup => {
            if let Some(new_idx) = top_files.iter().position(|&id| id == found_id) {
                *cursor = new_idx;
                let desired_scroll = new_idx.saturating_sub(anchor.screen_offset);
                let max_scroll = top_files.len().saturating_sub(list_height);
                *scroll = desired_scroll.min(max_scroll);
            }
        }
        _ => {}
    }
}

fn sort_key_label(key: SortKey, lang: Lang) -> &'static str {
    match (key, lang) {
        (SortKey::Name, _) => "Name",
        (SortKey::Allocated, Lang::De) => "Belegt",
        (SortKey::Allocated, Lang::En) => "Alloc",
        (SortKey::Logical, Lang::De) => "Größe",
        (SortKey::Logical, Lang::En) => "Size",
        (SortKey::Files, Lang::De) => "Dateien",
        (SortKey::Files, Lang::En) => "Files",
        (SortKey::Dirs, Lang::De) => "Verz.",
        (SortKey::Dirs, Lang::En) => "Dirs",
        (SortKey::Modified, Lang::De) => "Änderung",
        (SortKey::Modified, Lang::En) => "Modified",
    }
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    dirsize_core::expand_tilde_path(raw)
}

#[cfg(any(unix, windows))]
pub fn run_tui(
    path: std::path::PathBuf,
    backend: dirsize_scanner::BackendKind,
    threads: usize,
    one_file_system: bool,
) -> Result<(), String> {
    event_loop::run_tui(path, backend, threads, one_file_system)
}

#[cfg(not(any(unix, windows)))]
pub fn run_tui(
    _path: std::path::PathBuf,
    _backend: dirsize_scanner::BackendKind,
    _threads: usize,
    _one_file_system: bool,
) -> Result<(), String> {
    Err("Interaktive TUI wird auf dieser Plattform nicht unterstützt.".into())
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    #[test]
    fn cleanup_operations_follow_the_displayed_row_even_when_top_files_differ() {
        let tmp = dirsize_core::temp_dir::TempDir::new().unwrap();
        let root = tmp.path();
        let cache = root.join("cache");
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(
            cache.join("CACHEDIR.TAG"),
            dirsize_core::cleanup::CACHEDIR_SIGNATURE,
        )
        .unwrap();
        std::fs::write(root.join("original"), vec![1u8; 65536]).unwrap();
        let mut pane =
            PaneState::scan(root.into(), &ScanOptions::default(), DefaultSort::Size).unwrap();
        pane.cleanup_rules = dirsize_core::cleanup::builtin_rules();
        pane.tab = Tab::Cleanup;
        pane.cursor = 0;
        pane.sync_caches();
        let expected = pane.vm.store().unwrap().find_node_by_path(&cache).unwrap();
        assert_ne!(pane.top_files_cache[0], expected);
        assert_eq!(pane.resolve_targets(), [expected]);
        assert_eq!(pane.current_dir_path(), cache);
        pane.marked.insert(pane.top_files_cache[0]);
        assert!(pane.resolve_targets().is_empty());
    }
}

#[test]
fn top_filter_precedes_limit_and_exports_only_visible_rows() {
    let dir = dirsize_core::temp_dir::TempDir::new().unwrap();
    let root = dir.path();
    for i in 0..105 {
        std::fs::write(root.join(format!("{i}.txt")), vec![0; 8192]).unwrap();
    }
    std::fs::write(root.join("x.jpg"), b"1").unwrap();
    let mut p = PaneState::scan(root.into(), &ScanOptions::default(), DefaultSort::Size).unwrap();
    p.tab = Tab::TopFiles;
    p.marked.insert(p.top_files_cache[0]);
    p.set_top_filter("*.jpg".into()).unwrap();
    assert_eq!(p.top_files_cache.len(), 1);
    assert!(p.marked.is_empty());
    let path = root.join("report.csv");
    p.export_top(&path, Lang::En).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("x.jpg") && !text.contains(".txt"));
    assert!(p.export_top(&path, Lang::En).is_err());
    assert!(p.set_top_filter("jpg oops".into()).is_err());
    p.set_top_filter("* 1 0".into()).unwrap();
    assert!(p.top_files_cache.is_empty());
}
