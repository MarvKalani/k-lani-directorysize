use super::*;
use dirsize_analysis::{
    duplicates::{self, Action, Findings, Progress},
    history,
};
use dirsize_core::report::Column;
use std::path::Path;
use std::sync::{mpsc, Arc};

#[derive(Default)]
pub(super) struct Analysis {
    pub rings: Option<super::ui_rings::Rings>,
    pub similar: super::ui_similar::Similar,
    pub reviewed: HashSet<NodeId>,
    pub hide_reviewed: bool,
    pub age: Option<usize>,
    pub ages: [(u64, u64); 4],
    pub scan_excludes: Vec<String>,
    search: Option<Search>,
    found: Option<Findings>,
    scope: Option<PathBuf>,
    group: usize,
    keep: usize,
    pending: Option<PathBuf>,
    method: Action,
    old_snapshot: String,
    comparison: Vec<String>,
    #[cfg(not(feature = "mac-app-store"))]
    schedule: ScheduleForm,
}

struct Search {
    progress: Arc<Progress>,
    count: usize,
    rx: mpsc::Receiver<Result<Findings, String>>,
}
impl Drop for Search {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}
#[cfg(not(feature = "mac-app-store"))]
struct ScheduleForm {
    name: String,
    time: String,
    output: String,
    /// Report tasks created by k-dirsize (Linux/macOS), loaded when the section opens.
    tasks: Option<Vec<String>>,
}
#[cfg(not(feature = "mac-app-store"))]
impl Default for ScheduleForm {
    fn default() -> Self {
        Self {
            name: "K-LANI DirectorySize".into(),
            time: "18:00".into(),
            output: String::new(),
            tasks: None,
        }
    }
}

pub fn age_bin(now: i64, mtime: i64) -> usize {
    if mtime == 0 {
        return 3;
    }
    match now.saturating_sub(mtime) / 86_400 {
        ..=29 => 0,
        30..=364 => 1,
        _ => 2,
    }
}

impl DirectorySizeApp {
    pub(super) fn analysis_filters(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let labels = if lang == Lang::De {
            ["< 30 Tage", "30–364 Tage", "≥ 365 Tage", "Unbekannt"]
        } else {
            ["< 30 days", "30–364 days", "≥ 365 days", "Unknown"]
        };
        ui.horizontal_wrapped(|ui| {
            if ui
                .checkbox(
                    &mut self.analysis.hide_reviewed,
                    lang.text("Geprüfte ausblenden", "Hide reviewed"),
                )
                .changed()
            {
                self.lists_cache.focus_dir = None;
            }
            ui.menu_button(lang.text("Änderungsalter", "Modification age"), |ui| {
                if ui
                    .selectable_label(self.analysis.age.is_none(), lang.text("Alle", "All"))
                    .clicked()
                {
                    self.analysis.age = None;
                    self.lists_cache.focus_dir = None;
                    ui.close();
                }
                for (i, label) in labels.iter().enumerate() {
                    let (count, bytes) = self.analysis.ages[i];
                    let label = format!(
                        "{label} · {count} · {}",
                        dirsize_core::format_bytes_iec(bytes)
                    );
                    if ui
                        .selectable_label(self.analysis.age == Some(i), label)
                        .clicked()
                    {
                        self.analysis.age = Some(i);
                        self.lists_cache.focus_dir = None;
                        ui.close();
                    }
                }
            });
            if let Some(i) = self.analysis.age {
                ui.label(labels[i]);
            }
            ui.menu_button(lang.text("Berichtsspalten", "Report columns"), |ui| {
                for c in Column::ALL {
                    let mut selected = self.export_columns.contains(&c);
                    if ui
                        .add_enabled(
                            !selected || self.export_columns.len() > 1,
                            egui::Checkbox::new(&mut selected, c.label(lang == Lang::De)),
                        )
                        .changed()
                    {
                        if selected {
                            self.export_columns.push(c)
                        } else {
                            self.export_columns.retain(|v| *v != c)
                        }
                    }
                }
            });
        });
        ui.collapsing(lang.text("Filtervorlage", "Filter preset"), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(TextEdit::singleline(&mut self.preset_path).hint_text("filter.json"));
                if ui.button(lang.text("Ordner…", "Folder…")).clicked() {
                    if let Some(dir) = pick_folder_dialog(None) {
                        self.preset_path = dir.join("filter.json").display().to_string()
                    }
                }
                let path = Path::new(self.preset_path.trim());
                if ui.button(lang.text("Speichern", "Save")).clicked() {
                    let result = platform::require_destination_access(path).and_then(|_| {
                        dirsize_analysis::preset::save(
                            path,
                            &self.top_filter_input,
                            &self.export_columns,
                        )
                        .map_err(|e| e.to_string())
                    });
                    self.status_toast = Some(match result {
                        Ok(()) => (path.display().to_string(), false),
                        Err(e) => (e, true),
                    });
                }
                if ui.button(lang.text("Laden", "Load")).clicked() {
                    let result = platform::require_scan_access(path).and_then(|_| {
                        dirsize_analysis::preset::load(path).map_err(|e| e.to_string())
                    });
                    match result {
                        Ok((filter, columns)) => {
                            self.top_filter_input = filter.clone();
                            self.top_filter = filter;
                            self.export_columns = columns;
                            self.lists_cache.focus_dir = None;
                        }
                        Err(e) => self.status_toast = Some((e, true)),
                    }
                }
            });
        });
    }

    pub(super) fn show_analysis(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        self.show_space_check(ui);
        egui::CollapsingHeader::new(lang.text("Ordner als Ringdiagramm", "Folder ring chart"))
            .default_open(true)
            .show(ui, |ui| self.show_rings(ui, lang));
        let Some(store) = self.vm.store() else { return };
        let scope = store.full_path(self.nav_dir);
        if self.analysis.scope.as_ref() != Some(&scope) {
            self.analysis.search = None;
            self.analysis.found = None;
            self.analysis.pending = None;
            self.analysis.scope = Some(scope.clone());
        }
        ui.heading(lang.text("Duplikate", "Duplicates"));
        ui.label(scope.display().to_string());
        if ui
            .add_enabled(
                !self.vm.is_busy() && self.analysis.search.is_none(),
                egui::Button::new(lang.text("Dateiinhalte vergleichen", "Compare file contents")),
            )
            .clicked()
        {
            self.analysis.found = None;
            self.analysis.group = 0;
            self.analysis.keep = 0;
            self.analysis.pending = None;
            let candidates = duplicates::candidates(store, self.nav_dir);
            let count = candidates.count;
            let progress = Arc::new(Progress::default());
            let worker = progress.clone();
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = tx.send(duplicates::find(candidates, &worker).map_err(|e| e.to_string()));
                ctx.request_repaint();
            });
            self.analysis.search = Some(Search {
                progress,
                count,
                rx,
            });
        }
        if let Some(search) = &self.analysis.search {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{} / {}",
                    search.progress.checked.load(Ordering::Relaxed),
                    search.count
                ));
                if ui.button(lang.text("Abbrechen", "Cancel")).clicked() {
                    search.progress.cancel.store(true, Ordering::Relaxed);
                }
            });
            match search.rx.try_recv() {
                Ok(result) => {
                    self.analysis.search = None;
                    match result {
                        Ok(f) => self.analysis.found = Some(f),
                        Err(e) => self.status_toast = Some((e, true)),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.analysis.search = None;
                    self.status_toast = Some(("Search interrupted".into(), true));
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(150))
                }
            }
        }
        self.duplicate_results(ui, lang);
        ui.separator();
        self.show_similar_photos(ui, lang);
        ui.separator();
        self.history_controls(ui, lang);
        #[cfg(not(feature = "mac-app-store"))]
        self.schedule_controls(ui, lang);
    }

    fn duplicate_results(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let Some(found) = &self.analysis.found else {
            return;
        };
        let bytes: u128 = found
            .groups
            .iter()
            .map(|g| u128::from(g.bytes_per_file) * (g.paths.len() - 1) as u128)
            .sum();
        ui.label(format!(
            "{} {} · {} B {} · {} {}",
            found.groups.len(),
            lang.text("Gruppen", "groups"),
            bytes,
            lang.text("redundanter Dateiinhalt", "redundant file content"),
            found.skipped,
            lang.text("übersprungen", "skipped")
        ));
        if found.groups.is_empty() {
            return;
        }
        let index = &mut self.analysis.group;
        ui.horizontal(|ui| {
            let old = *index;
            if ui.add_enabled(*index > 0, egui::Button::new("«")).clicked() {
                *index -= 1
            }
            ui.label(format!("{} / {}", *index + 1, found.groups.len()));
            if ui
                .add_enabled(*index + 1 < found.groups.len(), egui::Button::new("»"))
                .clicked()
            {
                *index += 1
            }
            if *index != old {
                self.analysis.keep = 0;
                self.analysis.pending = None;
            }
        });
        let paths = &found.groups[*index].paths;
        ui.label(lang.text(
            "Original zum Behalten auswählen",
            "Choose the original to keep",
        ));
        ScrollArea::vertical()
            .id_salt("duplicate-files")
            .max_height(165.0)
            .show_rows(ui, 22.0, paths.len(), |ui, range| {
                for i in range {
                    ui.horizontal(|ui| {
                        if ui
                            .radio_value(&mut self.analysis.keep, i, paths[i].display().to_string())
                            .changed()
                        {
                            self.analysis.pending = None
                        }
                        if i != self.analysis.keep
                            && ui
                                .button(lang.text("Kopie auswählen", "Select copy"))
                                .clicked()
                        {
                            self.analysis.pending = Some(paths[i].clone());
                            self.analysis.method = Action::Trash;
                        }
                    });
                }
            });
        let Some(copy) = self.analysis.pending.clone() else {
            return;
        };
        let original = paths[self.analysis.keep].clone();
        ui.label(format!(
            "{} → {}",
            lang.text("Ausgewählte Kopie", "Selected copy"),
            copy.display()
        ));
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(
                &mut self.analysis.method,
                Action::Trash,
                lang.text("In den Papierkorb", "Move to trash"),
            );
            ui.radio_value(
                &mut self.analysis.method,
                Action::Hardlink,
                lang.text("Durch Hardlink ersetzen", "Replace with hard link"),
            );
        });
        if self.analysis.method == Action::Hardlink {
            ui.label(lang.text("Beide Namen teilen künftig Inhalt und Dateirechte des Originals. Die bisherige Kopie kommt in den Papierkorb.","Both names will share the original's contents and file permissions. The old copy goes to trash."));
        }
        ui.horizontal(|ui| {
            if ui
                .button(lang.text("Auswahl verwerfen", "Cancel selection"))
                .clicked()
            {
                self.analysis.pending = None;
            }
            if ui
                .button(lang.text("Für diese Kopie ausführen", "Apply to this copy"))
                .clicked()
            {
                let result = platform::require_destination_access(&copy)
                    .and_then(|_| platform::require_scan_access(&original))
                    .and_then(|_| {
                        duplicates::dedupe(&original, &copy, self.analysis.method, true)
                            .map_err(|e| e.to_string())
                    });
                match result {
                    Ok(()) => {
                        if let Some(root) = self.vm.store().map(|s| s.root_path().to_owned()) {
                            self.start_scan_with(root, false)
                        }
                        self.log_dirty = true;
                        self.status_toast = Some((copy.display().to_string(), false));
                    }
                    Err(e) => self.status_toast = Some((e, true)),
                }
            }
        });
    }

    fn current_snapshot(&self) -> Result<history::Snapshot, String> {
        let scan = self
            .last_scan
            .as_ref()
            .ok_or("Scan abschließen / Finish scan")?;
        let store = self.vm.store().ok_or("Scan missing")?;
        history::capture(
            store,
            scan.backend,
            scan.errors,
            self.analysis.scan_excludes.clone(),
        )
        .map_err(|e| e.to_string())
    }

    fn history_controls(&mut self, ui: &mut egui::Ui, lang: Lang) {
        ui.heading(lang.text("Speicherverlauf", "Storage history"));
        if self.vm.is_busy() || self.last_scan.is_none() {
            ui.label(lang.text("Warte auf vollständigen Scan", "Waiting for completed scan"));
            return;
        }
        if ui
            .button(lang.text(
                "Scanstand der gesamten Scanwurzel speichern…",
                "Save snapshot of entire scan root…",
            ))
            .clicked()
        {
            if let Some(dir) = pick_folder_dialog(None) {
                let out = dir.join(format!(
                    "k-dirsize-{}.json",
                    dirsize_core::report::filename_timestamp()
                ));
                let result = platform::require_destination_access(&out)
                    .and_then(|_| self.current_snapshot())
                    .and_then(|s| s.save(&out).map_err(|e| e.to_string()));
                match result {
                    Ok(()) => {
                        self.analysis.old_snapshot = out.display().to_string();
                        self.status_toast = Some((out.display().to_string(), false));
                    }
                    Err(e) => self.status_toast = Some((e, true)),
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(lang.text("Früherer Scanstand", "Earlier snapshot"));
            ui.text_edit_singleline(&mut self.analysis.old_snapshot);
            if ui
                .button(lang.text("Ordner freigeben…", "Choose folder…"))
                .clicked()
            {
                if let Some(dir) = pick_folder_dialog(None) {
                    if let Ok(files) = dir.read_dir() {
                        let latest = files
                            .flatten()
                            .map(|e| e.path())
                            .filter(|p| {
                                p.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                                    s.starts_with("k-dirsize-") && s.ends_with(".json")
                                })
                            })
                            .max();
                        self.analysis.old_snapshot = latest.unwrap_or(dir).display().to_string();
                    }
                }
            }
            if ui
                .button(lang.text("Mit diesem Scan vergleichen", "Compare with this scan"))
                .clicked()
            {
                let path = Path::new(&self.analysis.old_snapshot);
                let result = platform::require_scan_access(path)
                    .and_then(|_| history::Snapshot::open(path).map_err(|e| e.to_string()))
                    .and_then(|old| {
                        history::comparison_text(&old, &self.current_snapshot()?)
                            .map_err(|e| e.to_string())
                    });
                self.analysis.comparison.clear();
                match result {
                    Ok(text) => {
                        self.analysis.comparison = text.lines().map(str::to_owned).collect()
                    }
                    Err(e) => self.status_toast = Some((e, true)),
                }
            }
        });
        if !self.analysis.comparison.is_empty() {
            ScrollArea::both()
                .id_salt("snapshot-deltas")
                .max_height(230.)
                .show_rows(ui, 20., self.analysis.comparison.len(), |ui, rows| {
                    for i in rows {
                        ui.monospace(&self.analysis.comparison[i]);
                    }
                });
        }
    }

    #[cfg(not(feature = "mac-app-store"))]
    fn schedule_controls(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let title = if cfg!(windows) {
            lang.text(
                "Geplante Berichte (Windows-Aufgabenplanung)",
                "Scheduled reports (Windows Task Scheduler)",
            )
        } else if cfg!(target_os = "macos") {
            lang.text("Geplante Berichte (launchd)", "Scheduled reports (launchd)")
        } else {
            lang.text(
                "Geplante Berichte (systemd-Timer)",
                "Scheduled reports (systemd timer)",
            )
        };
        ui.collapsing(title, |ui| {
            let Some(store) = self.vm.store() else { return };
            let root = store.full_path(self.nav_dir);
            let form = &mut self.analysis.schedule;
            ui.label(root.display().to_string());
            ui.horizontal(|ui| {
                ui.label(lang.text("Aufgabenname", "Task name"));
                ui.text_edit_singleline(&mut form.name);
                ui.label(lang.text("täglich um", "daily at"));
                ui.add(TextEdit::singleline(&mut form.time).desired_width(55.));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(lang.text("Berichtsdatei", "Report file"));
                ui.text_edit_singleline(&mut form.output);
                if ui.button(lang.text("Ordner…", "Folder…")).clicked() {
                    if let Some(dir) = pick_folder_dialog(None) {
                        form.output = dir.join("k-dirsize-{timestamp}.html").display().to_string();
                    }
                }
            });
            if ui
                .button(lang.text("Tägliche Aufgabe anlegen", "Create daily task"))
                .clicked()
            {
                let cli = if cfg!(windows) { "k-dirsize.exe" } else { "k-dirsize" };
                let result = std::env::current_exe().and_then(|exe| {
                    dirsize_analysis::schedule::register(
                        &exe.with_file_name(cli),
                        &root,
                        Path::new(&form.output),
                        &form.name,
                        &form.time,
                    )
                });
                form.tasks = None;
                self.status_toast = Some(match result {
                    Ok(_) => (form.name.clone(), false),
                    Err(e) => (e.to_string(), true),
                });
            }
            #[cfg(windows)]
            if ui
                .button(lang.text(
                    "Aufgaben im Windows-Aufgabenplaner bearbeiten…",
                    "Edit tasks in Task Scheduler…",
                ))
                .clicked()
            {
                if let Some(system) = std::env::var_os("SystemRoot") {
                    let dir = Path::new(&system).join("System32");
                    if let Err(e) = std::process::Command::new(dir.join("mmc.exe"))
                        .arg(dir.join("taskschd.msc"))
                        .spawn()
                    {
                        self.status_toast = Some((e.to_string(), true));
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let tasks = form
                    .tasks
                    .get_or_insert_with(|| dirsize_analysis::schedule::list().unwrap_or_default());
                let mut removed = None;
                for t in tasks.iter() {
                    ui.horizontal(|ui| {
                        ui.monospace(t);
                        if ui.small_button(lang.text("Entfernen", "Remove")).clicked() {
                            removed = Some(t.clone());
                        }
                    });
                }
                if let Some(t) = removed {
                    form.tasks = None;
                    self.status_toast = Some(match dirsize_analysis::schedule::remove(&t) {
                        Ok(()) => (format!("{}: {t}", lang.text("Entfernt", "Removed")), false),
                        Err(e) => (e.to_string(), true),
                    });
                }
                #[cfg(target_os = "linux")]
                ui.label(
                    RichText::new(lang.text(
                        "Läuft, solange du angemeldet bist; verpasste Läufe werden nachgeholt. „loginctl enable-linger“ lässt den Timer auch ohne Anmeldung laufen.",
                        "Runs while you are logged in; missed runs are caught up. 'loginctl enable-linger' lets the timer run without a login.",
                    ))
                    .size(11.0)
                    .color(self.palette.text_muted),
                );
            }
        });
    }
}
