use super::*;
use dirsize_analysis::duplicates::merge::Plan;
use std::sync::atomic::Ordering;

enum Stage {
    Review(Plan),
    Complete(PathBuf),
}
type Answer = Result<Stage, String>;
#[derive(Default)]
pub(super) struct Merge {
    worker: Option<(Arc<Progress>, mpsc::Receiver<Answer>, usize)>,
    review: Option<Plan>,
    result: Option<Result<PathBuf, String>>,
}
impl Drop for Merge {
    fn drop(&mut self) {
        if let Some((p, _, _)) = &self.worker {
            p.cancel.store(true, Ordering::Relaxed);
        }
    }
}
impl Merge {
    fn start(
        &mut self,
        ctx: &egui::Context,
        count: usize,
        run: impl FnOnce(&Progress) -> Answer + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let p = Arc::new(Progress::default());
        self.worker = Some((p.clone(), rx, count));
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(run(&p));
            ctx.request_repaint();
        });
    }
    pub fn offer(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        a: &Path,
        b: &Path,
        photos: &[similar::Photo],
    ) {
        if ui
            .button(lang.text(
                "Archive zusammenführen · Ziel wählen …",
                "Merge archives · Choose destination…",
            ))
            .clicked()
        {
            if let Some(dir) = pick_folder_dialog(None) {
                let (a, b) = (a.to_owned(), b.to_owned());
                let photos: Vec<_> = photos
                    .iter()
                    .filter(|p| p.path.starts_with(&a) || p.path.starts_with(&b))
                    .cloned()
                    .collect();
                self.start(ui.ctx(), photos.len(), move |p| {
                    platform::require_scan_access(&a)?;
                    platform::require_scan_access(&b)?;
                    platform::require_destination_access(&dir)?;
                    Plan::prepare(&a, &b, &dir, &photos, p)
                        .map(Stage::Review)
                        .map_err(|e| e.to_string())
                });
            }
        }
    }
    pub fn active(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        if let Some((p, rx, n)) = &self.worker {
            match rx.try_recv() {
                Ok(Ok(Stage::Review(plan))) => self.review = Some(plan),
                Ok(Ok(Stage::Complete(path))) => self.result = Some(Ok(path)),
                Ok(Err(e)) => self.result = Some(Err(e)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.result = Some(Err("Worker stopped".into()))
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!(
                            "{} · {} / {n}",
                            lang.text("Fotos prüfen und zusammenführen", "Check and merge photos"),
                            p.checked.load(Ordering::Relaxed)
                        ));
                        if ui.button(lang.text("Stoppen", "Stop")).clicked() {
                            p.cancel.store(true, Ordering::Relaxed);
                        }
                    });
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    return true;
                }
            }
            self.worker = None;
        }
        if let Some(res) = &self.result {
            match res {
                Ok(path) => {
                    ui.heading(lang.text(
                        "Archiv erstellt und geprüft",
                        "Archive created and verified",
                    ));
                    ui.label(path.display().to_string());
                }
                Err(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
            }
            if ui
                .button(lang.text("Zum Vergleich", "Back to comparison"))
                .clicked()
            {
                self.result = None;
            }
            return true;
        }
        let Some(plan) = &self.review else {
            return false;
        };
        let items = plan.items();
        let dup = items.iter().filter(|i| i.duplicate).count();
        let renamed = items.iter().filter(|i| i.conflict).count();
        ui.heading(plan.output().display().to_string());
        ui.label(lang.text("Neues Archiv mit JPG, PNG und WebP. A hat bei Namenskonflikten Vorrang. Gleiche Inhalte werden einmal kopiert. Beide Quellen bleiben unverändert.","New JPG, PNG and WebP archive. A takes priority on name collisions. Identical contents are copied once. Both sources stay unchanged."));
        ui.strong(format!(
            "{} {} · {:.1} MiB · {dup} {} · {renamed} {}",
            items.len() - dup,
            lang.text("Kopien", "copies"),
            plan.bytes as f64 / 1048576.,
            lang.text("bytegleich", "identical"),
            lang.text("umbenannt", "renamed")
        ));
        let mut confirm = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            cancel = ui.button(lang.text("Zurück", "Back")).clicked();
            confirm = ui
                .button(lang.text("Neues Archiv erstellen", "Create new archive"))
                .clicked();
        });
        ScrollArea::vertical().show_rows(ui, 46., items.len(), |ui, range| {
            for item in &items[range] {
                ui.add(egui::Label::new(item.source.display().to_string()).truncate())
                    .on_hover_text(item.source.display().to_string());
                let tag = if item.duplicate {
                    lang.text("Identisch", "Identical")
                } else if item.conflict {
                    lang.text("Namenskonflikt", "Renamed")
                } else {
                    "→"
                };
                ui.add(egui::Label::new(format!("{tag}  {}", item.relative.display())).truncate())
                    .on_hover_text(plan.output().join(&item.relative).display().to_string());
            }
        });
        if cancel {
            self.review = None;
        } else if confirm {
            let plan = self.review.take().unwrap();
            self.start(ui.ctx(), plan.items().len(), move |p| {
                platform::require_destination_access(plan.output())?;
                plan.apply(p).map_err(|e| e.to_string())?;
                Ok(Stage::Complete(plan.output().to_owned()))
            });
        }
        true
    }
}
