//! Optional, read-only drill-down. It never imports or changes cleanup selections.
mod timeline;
use super::*;
use dirsize_analysis::{
    duplicates::Progress,
    profiles::{Detection, Profile, Report, ResultSet, ALL},
};
use std::sync::{mpsc, Arc};

struct Running {
    progress: Arc<Progress>,
    steps: usize,
    rx: mpsc::Receiver<std::io::Result<ResultSet>>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}
#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    detection: Option<Detection>,
    selected: Vec<Profile>,
    running: Option<Running>,
    result: Option<ResultSet>,
    error: Option<String>,
    tab: Option<Profile>,
}
impl Panel {
    pub fn detect(&mut self, store: &TreeStore, area: &scope::Scope, ignore: &[Profile]) {
        if self.detection.is_none() {
            let detection = Detection::new(store, area);
            self.selected = ALL
                .into_iter()
                .filter(|k| detection.stats[k].detected && !ignore.contains(k))
                .collect();
            self.detection = Some(detection);
        }
    }

    pub fn button(&mut self, ui: &mut egui::Ui, l: Lang, pal: Palette) {
        if self.detection.is_none() {
            return;
        }
        let title = if self.running.is_some() {
            l.text("Tiefenanalyse läuft", "Deep analysis running")
        } else if self.result.is_some() {
            l.text("Ergebnisse ansehen", "View results")
        } else {
            l.text("Speicherprofile", "Storage profiles")
        };
        let count = self.selected.len();
        if ui
            .button(RichText::new(format!("{title} · {count}  →")).color(pal.accent))
            .clicked()
        {
            self.open = true;
        }
    }
    fn start(&mut self, ctx: &egui::Context, store: &TreeStore, area: &scope::Scope) {
        let Some(d) = &self.detection else { return };
        if self.selected.is_empty() || self.running.is_some() {
            return;
        }
        self.error = None;
        let job = match d.prepare(store, area, &self.selected) {
            Ok(job) => job,
            Err(e) => {
                self.error = Some(e.to_string());
                return;
            }
        };
        let progress = Arc::new(Progress::default());
        let p = progress.clone();
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.running = Some(Running {
            progress,
            steps: job.steps,
            rx,
        });
        std::thread::spawn(move || {
            let _ = tx.send(job.run(&p));
            ctx.request_repaint();
        });
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        store: &TreeStore,
        area: &scope::Scope,
        settings: &mut AppSettings,
        errors: u64,
    ) -> bool {
        let l = settings.lang;
        let de = l == Lang::De;
        let unit = settings.size_unit_style;
        let fmt = |b| format_size_locale(b, unit, l);
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(l.text("← Zur Belegung", "← Back to usage"))
                .clicked()
            {
                self.open = false;
            }
            ui.heading(l.text("Speicherprofile", "Storage profiles"));
            ui.label(store.root_path().display().to_string());
        });
        if errors > 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "{errors} {}",
                    l.text(
                        "Scanfehler · nur erfasste Inhalte",
                        "scan errors · visible data only"
                    )
                ),
            );
        }
        if let Some(worker) = &self.running {
            match worker.rx.try_recv() {
                Ok(Ok(out)) => {
                    self.tab = if out.len() == 1 {
                        out.keys().next().copied()
                    } else {
                        None
                    };
                    self.result = Some(out);
                }
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::Interrupted => {
                    self.error = Some(l.text("Analyse gestoppt", "Analysis stopped").into())
                }
                Ok(Err(e)) => self.error = Some(e.to_string()),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some(
                        l.text("Analyse unterbrochen", "Analysis interrupted")
                            .into(),
                    )
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let done = worker.progress.checked.load(Ordering::Relaxed);
                    ui.add_space(16.);
                    ui.heading(l.text("Tiefenanalyse · nur lesen", "Deep analysis · read only"));
                    ui.add(
                        egui::ProgressBar::new(done as f32 / worker.steps.max(1) as f32)
                            .corner_radius(0)
                            .text(format!("{done} / {}", worker.steps)),
                    );
                    if ui.button(l.text("Stoppen", "Stop")).clicked() {
                        worker.progress.cancel.store(true, Ordering::Relaxed);
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    return false;
                }
            }
            self.running = None;
        }
        let Some(d) = self.detection.as_ref() else {
            return false;
        };
        if let Some(results) = &self.result {
            let mut reset = false;
            ui.horizontal_wrapped(|ui| {
                reset = ui
                    .button(l.text("Profile ändern", "Change profiles"))
                    .clicked();
                ui.selectable_value(&mut self.tab, None, l.text("Übersicht", "Summary"));
                for &k in results.keys() {
                    ui.selectable_value(&mut self.tab, Some(k), k.label(de));
                }
            });
            ui.separator();
            if let Some(kind) = self.tab {
                ScrollArea::vertical()
                    .id_salt(("deep", kind))
                    .show(ui, |ui| {
                        report(ui, store, d, kind, &results[&kind], l, unit);
                    });
            } else {
                ScrollArea::vertical().id_salt("profile-summary").show(ui,|ui|{
                    ui.heading(l.text("Ergebnis der Tiefenanalyse","Deep analysis results"));
                    ui.weak(l.text("Nur geprüft. Öffne einen Bereich für die Pfade und Hinweise. Gleiche Inhalte allein sind kein Löschgrund.",
                        "Read-only results. Open a category for paths and guidance. Identical contents alone do not justify deletion."));
                    for (&kind,r) in results{
                        ui.separator();
                        let used=d.stats[&kind].bytes;
                        let detail=match kind {
                            Profile::Dev=>format!("{} · ≈ {} · {} {}",l.text("Risikoarme Rust-Caches","Low-risk Rust caches"),fmt(r.low()),r.busy_caches,l.text("aktiv oder ungeprüft","busy or unverified")),
                            Profile::Disks=>format!("{} {}",r.disks.len(),if r.disks.len()==1 { l.text("Abbild · im zugehörigen Werkzeug prüfen","image · check in its manager") } else { l.text("Abbilder · im zugehörigen Werkzeug prüfen","images · check in their manager") }),
                            Profile::Logs=>format!("{} {} · {} {}",r.logs.iter().filter(|v|v.growth>0).count(),l.text("gewachsen","grew"),r.logs.iter().filter(|v|v.worth_checking()).count(),l.text("zur Prüfung","to review")),
                            _=>format!("{} {} · ≈ {} {}",r.copies.len(),groups_label(r,l),fmt(r.redundant()),l.text("zusätzliche Kopien","in additional copies")),
                        };
                        ui.horizontal_wrapped(|ui|{
                            if ui.button(RichText::new(format!("{}  →",kind.label(de))).strong().size(16.)).clicked(){self.tab=Some(kind);}
                            ui.label(format!("{} {}",fmt(used),l.text("belegt","used")));
                        });
                        ui.label(detail);
                        if r.skipped!=0{ui.colored_label(ui.visuals().warn_fg_color,format!("{} {}",r.skipped,l.text("übersprungen","skipped")));}
                        ui.add_space(6.);
                    }
                });
            }
            if reset {
                self.result = None;
                self.tab = None;
            }
            return false;
        }
        if let Some(message) = &self.error {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
        ui.label(l.text("Erkannt aus Dateitypen und Ordnern. Mehrere Bereiche sind möglich. Die Größen zeigen Belegung, keine Löschfreigabe.",
                        "Detected from file types and folders. Choose any combination. Sizes show usage, not permission to delete."));
        let mut order = ALL;
        order.sort_by_key(|k| {
            (
                settings.ignored_profiles.contains(k),
                !d.stats[k].detected,
                std::cmp::Reverse(d.stats[k].bytes),
            )
        });
        let maximum = order
            .iter()
            .map(|k| d.stats[k].bytes)
            .max()
            .unwrap_or(1)
            .max(1);
        let mut start = false;
        ui.horizontal_wrapped(|ui| {
            start = ui
                .add_enabled(
                    !self.selected.is_empty(),
                    egui::Button::new(format!(
                        "{} ({})",
                        l.text("Tiefenanalyse starten", "Start deep analysis"),
                        self.selected.len()
                    ))
                    .min_size(egui::vec2(178., 34.)),
                )
                .clicked();
            ui.weak(l.text(
                "Lokal · keine Übertragung oder Löschung. Große Dateien können Zeit beanspruchen.",
                "Local only · no upload or deletion. Large files can take time.",
            ));
        });
        ui.separator();
        ScrollArea::vertical().id_salt("profiles").show(ui,|ui|{
            for k in order{
                let s=&d.stats[&k];
                let hidden=settings.ignored_profiles.contains(&k);
                ui.push_id(k,|ui|{
                    ui.horizontal_wrapped(|ui|{
                        let mut pick=self.selected.contains(&k);
                        if ui.add_enabled(!hidden,egui::Checkbox::new(&mut pick,RichText::new(k.label(de)).strong().size(16.))).changed(){
                            if pick{self.selected.push(k);}else{self.selected.retain(|p|*p!=k);}
                        }
                        ui.weak(if hidden{l.text("Ignoriert","Ignored")}else if s.strong{l.text("Deutliche Hinweise","Strong signals")}else if s.detected{l.text("Möglich","Possible")}else{l.text("Manuell","Manual")});
                        ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                            if ui.small_button(if hidden{l.text("Zulassen","Enable")}else{l.text("Ignorieren","Ignore")}).on_hover_text(l.text("Für alle zukünftigen Scans","For future scans")).clicked(){
                                if hidden{settings.ignored_profiles.retain(|p|*p!=k);}else{settings.ignored_profiles.push(k);self.selected.retain(|p|*p!=k);}
                                changed=true;
                            }
                            ui.strong(fmt(s.bytes));
                            if !hidden&&ui.available_width()>176.{
                                ui.add(egui::ProgressBar::new(s.bytes as f32/maximum as f32).desired_width(160.).desired_height(5.).corner_radius(0));
                            }
                        });
                    });
                    if !hidden {
                        let evidence=s.evidence().iter().take(3).map(|(part,b)|format!("{} × {}",b.count,part.label(de))).collect::<Vec<_>>().join("   ·   ");
                        if !evidence.is_empty(){ui.label(evidence);}
                    }
                    ui.add_space(4.);ui.separator();
                });
            }
            ui.weak(format!("{} {} · {}",fmt(d.unclassified),l.text("ohne Zuordnung","unclassified"),l.text("Jede Datei zählt höchstens einmal. Browser- und Builddaten können die Schätzung beeinflussen.","Files count at most once. Browser and build data can affect these estimates.")));
            changed|=timeline::show(ui,store,settings,d,errors);
        });
        if start {
            self.start(ui.ctx(), store, area);
        }
        changed
    }
}

fn path(ui: &mut egui::Ui, p: &std::path::Path) {
    ui.add(
        egui::Label::new(p.display().to_string())
            .selectable(true)
            .wrap(),
    );
}
fn groups_label(report: &Report, l: Lang) -> &'static str {
    if report.copies.len() == 1 {
        l.text("Gruppe mit identischen Dateien", "group of identical files")
    } else {
        l.text(
            "Gruppen mit identischen Dateien",
            "groups of identical files",
        )
    }
}

fn report(
    ui: &mut egui::Ui,
    store: &TreeStore,
    d: &Detection,
    k: Profile,
    r: &Report,
    l: Lang,
    unit: SizeUnitStyle,
) {
    let de = l == Lang::De;
    let fmt = |b| format_size_locale(b, unit, l);
    let s = &d.stats[&k];
    ui.heading(format!(
        "{} · {} {}",
        k.label(de),
        fmt(s.bytes),
        l.text("belegt", "used")
    ));
    ui.label(k.advice(de));
    if r.skipped + r.busy_caches > 0 {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            format!(
                "{} {} · {} {}",
                r.skipped,
                l.text("übersprungen", "skipped"),
                r.busy_caches,
                l.text(
                    "Caches aktiv oder nicht verifizierbar",
                    "caches busy or unverified"
                )
            ),
        );
    }
    for (part, b) in s.evidence() {
        ui.collapsing(
            format!("{} · {} × · {}", part.label(de), b.count, fmt(b.bytes)),
            |ui| {
                if let Some((bytes, id)) = b.largest {
                    ui.label(format!(
                        "{} · {}",
                        l.text("Größte Datei", "Largest file"),
                        fmt(bytes)
                    ));
                    path(ui, &store.full_path(id));
                }
            },
        );
    }
    ui.separator();
    if k == Profile::Dev {
        ui.heading(format!(
            "{} · ≈ {}",
            l.text("Risikoarme Rust-Caches", "Low-risk Rust caches"),
            fmt(r.low())
        ));
        for c in &r.caches {
            ui.strong(format!("{} · {}", c.risk.label(de), fmt(c.bytes)));
            path(ui, &c.path);
        }
    }
    if k == Profile::Logs {
        ui.strong(format!(
            "{} {} s",
            l.text("Beobachtungsdauer", "Observation window"),
            r.observed_secs
        ));
        for (i, key) in [
            l.text("Rotiert", "Rotated"),
            l.text("Letzte 24 Stunden", "Modified in 24 h"),
            l.text("Mindestens 30 Tage unverändert", "Unchanged for 30+ days"),
            l.text("Offen erkannt", "Observed open"),
            l.text("Gewachsen", "Grew"),
            l.text(
                "Debug-, Trace- oder Verbose-Name",
                "Debug, trace or verbose filename",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let (n, b) = r
                .logs
                .iter()
                .filter(|log| match i {
                    0 => log.rotated,
                    1 => log.age_days == Some(0),
                    2 => log.age_days.is_some_and(|age| age >= 30),
                    3 => log.open,
                    4 => log.growth > 0,
                    _ => log.debug_hint(),
                })
                .fold((0, 0u64), |(n, b), log| {
                    (n + 1, b + if i == 4 { log.growth } else { log.bytes })
                });
            ui.label(format!("{key} · {n} · {}", fmt(b)));
        }
        ui.weak(l.text("Kategorien können sich überschneiden. Nur Metadaten, keine Logtexte. Offen-Erkennung nur unter Linux, soweit zugänglich.","Categories may overlap. Only metadata, no log text. Open files detected on Linux where accessible."));
        ui.separator();
        ui.strong(l.text(
            "Größte und auffällige Protokolle",
            "Largest and notable logs",
        ));
        ui.label(l.text("Prüfhinweis bei Wachstum, ab 100 MiB oder bei aktuellem Debug-/Trace-Namen. Der Dateiname belegt keine aktive Debug-Einstellung.",
            "Review growth, files of at least 100 MiB and recent debug or trace names. A filename cannot confirm active debugging."));
        for log in r
            .logs
            .iter()
            .enumerate()
            .filter(|(i, f)| *i < 20 || f.worth_checking() || f.open)
            .map(|(_, f)| f)
        {
            if log.worth_checking() {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    l.text("Protokollierung prüfen", "Check logging settings"),
                );
            }
            ui.label(format!(
                "{} · {} {} {} {}",
                fmt(log.bytes),
                log.age_days.map(|n| format!("{n} d")).unwrap_or_default(),
                if log.rotated {
                    l.text("rotiert", "rotated")
                } else {
                    ""
                },
                if log.open {
                    l.text("offen", "open")
                } else {
                    ""
                },
                if log.growth > 0 {
                    format!("+{}", fmt(log.growth))
                } else {
                    String::new()
                }
            ));
            path(ui, &log.path);
        }
    }
    if k == Profile::Disks {
        ui.label(l.text("Es wurden nur Dateimetadaten geprüft. Die virtuelle Größe kann die Belegung deutlich übersteigen.","File metadata only. Logical size may exceed disk usage."));
        for disk in &r.disks {
            ui.strong(format!(
                "{} {} · {} {} {}",
                fmt(disk.bytes),
                l.text("belegt", "used"),
                fmt(disk.logical),
                l.text("logisch", "logical"),
                if disk.open {
                    l.text("· offen", "· open")
                } else {
                    ""
                }
            ));
            path(ui, &disk.path);
        }
    }
    if k == Profile::General {
        for (a, b) in &r.older {
            ui.label(l.text(
                "Neuere Paketversion im selben Ordner",
                "Newer package version in the same folder",
            ));
            path(ui, a);
            path(ui, b);
        }
    }
    if k == Profile::Photos || k == Profile::Ai {
        ui.label(format!(
            "{} {}",
            r.related,
            if k == Profile::Photos {
                l.text("mögliche RAW/JPEG-Paare", "possible RAW/JPEG pairs")
            } else {
                l.text(
                    "GGUF-Namensgruppen mit mehreren Quantisierungen",
                    "GGUF name groups with multiple quantizations",
                )
            }
        ));
    }
    if !matches!(k, Profile::Disks | Profile::Logs) {
        ui.heading(format!(
            "{} {} · ≈ {}",
            r.copies.len(),
            groups_label(r, l),
            fmt(r.redundant())
        ));
        ui.weak(format!("{} {}. {}",r.comparisons,l.text("Dateien mit passender Größe geprüft","size-matched files checked"),l.text("Rechnerisches Potenzial mit einer verbleibenden Kopie. Auch identische Dateien können an mehreren Orten erforderlich sein.","Estimated potential if one copy remains. Identical files may be needed at multiple locations.")));
        for (i, g) in r.copies.iter().enumerate() {
            ui.push_id(i, |ui| {
                let name = g.paths[0].file_name().unwrap_or_default().to_string_lossy();
                ui.collapsing(
                    format!("{} × {name} · ≈ {}", g.paths.len(), fmt(g.bytes)),
                    |ui| {
                        for f in &g.paths {
                            path(ui, f);
                        }
                    },
                );
            });
        }
    }
}
