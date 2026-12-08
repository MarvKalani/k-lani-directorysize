//! Seite „Ausgelassene Ordner“: Ordner und Muster, die der Scanner nicht öffnet. Mit Suche,
//! Gruppen nach Herkunft und Übernahme der Ordner ohne Zugriff aus dem letzten Scan.

use super::*;
use dirsize_core::exclude::{ExcludeEntry, ExcludeKind};

/// Zustand der Seite (Eingabe, Suche, letzte Meldung).
#[derive(Default)]
pub(super) struct ExcludesPage {
    input: String,
    search: String,
    message: Option<(String, bool)>,
}

fn t(de: bool, de_text: &'static str, en_text: &'static str) -> &'static str {
    if de {
        de_text
    } else {
        en_text
    }
}

enum ExcludeAction {
    Add(ExcludeKind, Vec<String>),
    Remove(String),
    ClearGroup(ExcludeKind),
    Recheck,
    Close,
}

impl DirectorySizeApp {
    /// Trägt Ordner in die Ausschlussliste ein (doppelte und ungültige werden übergangen).
    /// Liefert die Zahl der neuen Einträge.
    pub(super) fn add_excludes(&mut self, kind: ExcludeKind, values: &[String]) -> usize {
        let mut added = 0;
        for v in values {
            let Some(e) = ExcludeEntry::new(kind, v) else {
                continue;
            };
            if self
                .settings
                .scan_excludes
                .iter()
                .any(|o| o.value == e.value)
            {
                continue;
            }
            self.settings.scan_excludes.push(e);
            added += 1;
        }
        if added > 0 {
            self.save_settings();
        }
        added
    }

    /// Rechtsklick „Beim Scannen auslassen“ / „Nicht mehr auslassen“ für einen Ordner.
    pub(super) fn toggle_exclude_path(&mut self, path: &std::path::Path) {
        let tr = self.settings.lang.strings();
        let v = path.to_string_lossy().into_owned();
        if self.settings.scan_excludes.iter().any(|e| e.value == v) {
            self.settings.scan_excludes.retain(|e| e.value != v);
            self.save_settings();
            self.status_toast = Some((format!("{}: {v}", tr.toast_unexcluded), false));
        } else if self.add_excludes(ExcludeKind::Manual, std::slice::from_ref(&v)) > 0 {
            self.status_toast = Some((format!("{}: {v}", tr.toast_excluded), false));
        }
    }

    /// Öffnet die Seite „Ausgelassene Ordner“.
    pub(super) fn open_excludes_page(&mut self) {
        if self.main_view != MainView::Excludes {
            self.toggle_side_view(MainView::Excludes);
        }
    }

    pub(super) fn show_excludes_page(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let de = self.settings.lang == Lang::De;
        let mut action: Option<ExcludeAction> = None;

        // Kopf
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} ({})",
                    t(de, "Ausgelassene Ordner", "Excluded folders"),
                    self.settings.scan_excludes.len()
                ))
                .strong()
                .size(14.5)
                .color(pal.text_primary),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(t(de, "Schließen", "Close")).clicked() {
                    action = Some(ExcludeAction::Close);
                }
            });
        });
        ui.label(
            RichText::new(t(
                de,
                "Diese Ordner öffnet der Scanner nicht. Im Baum stehen sie als „ausgelassen“, ihre Größe fehlt in den Summen. Gilt ab dem nächsten Scan; der Startordner selbst wird immer gelesen.",
                "The scanner does not open these folders. The tree shows them as “excluded” and their size is missing from the totals. Applies from the next scan; the folder you scan is always read.",
            ))
            .size(11.5)
            .color(pal.text_muted),
        );
        ui.add_space(6.0);

        // Hinzufügen
        ui.horizontal_wrapped(|ui| {
            let resp = ui.add(
                TextEdit::singleline(&mut self.excludes_page.input)
                    .desired_width(360.0)
                    .hint_text(t(
                        de,
                        "Pfad oder Muster, z. B. node_modules oder /Volumes/*/Backups",
                        "Path or pattern, e.g. node_modules or /Volumes/*/Backups",
                    )),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui.button(t(de, "Hinzufügen", "Add")).clicked() || enter {
                let v = self.excludes_page.input.trim().to_string();
                if ExcludeEntry::new(ExcludeKind::Manual, &v).is_some() {
                    action = Some(ExcludeAction::Add(ExcludeKind::Manual, vec![v]));
                } else {
                    self.excludes_page.message = Some((
                        t(
                            de,
                            "Bitte einen absoluten Pfad, einen Ordnernamen oder ein Muster angeben, das nicht alles trifft.",
                            "Enter an absolute path, a folder name or a pattern that does not match everything.",
                        )
                        .into(),
                        true,
                    ));
                }
            }
            if ui.button(t(de, "Ordner wählen …", "Choose folder …")).clicked() {
                if let Some(p) = pick_folder_dialog(None) {
                    action = Some(ExcludeAction::Add(
                        ExcludeKind::Manual,
                        vec![p.to_string_lossy().into_owned()],
                    ));
                }
            }
        });
        ui.label(
            RichText::new(t(
                de,
                "Muster ohne / gelten für den Ordnernamen (node_modules, *.photoslibrary), Muster mit / für den ganzen Pfad. Groß-/Kleinschreibung egal.",
                "Patterns without / match the folder name (node_modules, *.photoslibrary), patterns with / the full path. Case does not matter.",
            ))
            .size(11.0)
            .color(pal.text_muted),
        );
        if let Some((msg, err)) = &self.excludes_page.message {
            ui.label(RichText::new(msg.as_str()).size(12.0).color(if *err {
                pal.danger
            } else {
                pal.accent
            }));
        }
        ui.add_space(6.0);

        // Ordner ohne Zugriff aus dem letzten Scan
        let known: HashSet<&str> = self
            .settings
            .scan_excludes
            .iter()
            .map(|e| e.value.as_str())
            .collect();
        let (prot_new, unix_new): (Vec<String>, Vec<String>) = self
            .last_scan
            .as_ref()
            .map(|s| {
                let mut prot = Vec::new();
                let mut unix = Vec::new();
                for d in &s.denied_dirs {
                    let v = d.path.to_string_lossy().into_owned();
                    if known.contains(v.as_str()) {
                        continue;
                    }
                    if d.protected {
                        prot.push(v);
                    } else {
                        unix.push(v);
                    }
                }
                (prot, unix)
            })
            .unwrap_or_default();
        drop(known);
        ui_settings::settings_card(
            ui,
            pal,
            t(
                de,
                "Ordner ohne Zugriff im letzten Scan",
                "Folders without access in the last scan",
            ),
            |ui| {
                if self.last_scan.is_none() {
                    ui.label(
                        RichText::new(t(
                            de,
                            "Noch kein Scan in dieser Sitzung.",
                            "No scan in this session yet.",
                        ))
                        .color(pal.text_muted),
                    );
                    return;
                }
                ui.label(
                    RichText::new(format!(
                        "{} {} · {} {}",
                        prot_new.len(),
                        t(
                            de,
                            "vom System gesperrt (macOS-Datenschutz/Systemschutz; kostet je Ordner Millisekunden)",
                            "blocked by the system (macOS privacy/system protection; costs milliseconds per folder)",
                        ),
                        unix_new.len(),
                        t(
                            de,
                            "ohne Leserechte (kostet kaum Zeit)",
                            "without read permission (costs almost no time)",
                        ),
                    ))
                    .size(12.0)
                    .color(pal.text_secondary),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !prot_new.is_empty(),
                            egui::Button::new(format!(
                                "{} ({})",
                                t(de, "Gesperrte übernehmen", "Add blocked ones"),
                                prot_new.len()
                            )),
                        )
                        .clicked()
                    {
                        action = Some(ExcludeAction::Add(ExcludeKind::Denied, prot_new.clone()));
                    }
                    if ui
                        .add_enabled(
                            !unix_new.is_empty(),
                            egui::Button::new(format!(
                                "{} ({})",
                                t(de, "Auch ohne Leserechte", "Also without permission"),
                                unix_new.len()
                            )),
                        )
                        .clicked()
                    {
                        action = Some(ExcludeAction::Add(ExcludeKind::Denied, unix_new.clone()));
                    }
                });
                ui.label(
                    RichText::new(t(
                        de,
                        "Mit „Festplattenvollzugriff“ für die App (Systemeinstellungen > Datenschutz & Sicherheit) wären die gesperrten Ordner lesbar; danach „Erneut prüfen“.",
                        "With “Full Disk Access” for the app (System Settings > Privacy & Security) the blocked folders become readable; then use “Check again”.",
                    ))
                    .size(11.0)
                    .color(pal.text_muted),
                );
            },
        );
        ui.add_space(8.0);

        // Suche + Liste
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
            paint_icon(ui.painter(), r, Icon::Filter, pal.text_muted);
            ui.add(
                TextEdit::singleline(&mut self.excludes_page.search)
                    .desired_width(280.0)
                    .hint_text(t(de, "In der Liste suchen", "Search the list")),
            );
        });
        let needle = self.excludes_page.search.trim().to_lowercase();
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for kind in [ExcludeKind::Manual, ExcludeKind::Denied] {
                    let all: Vec<&ExcludeEntry> = self
                        .settings
                        .scan_excludes
                        .iter()
                        .filter(|e| e.kind == kind)
                        .collect();
                    let shown: Vec<&ExcludeEntry> = all
                        .iter()
                        .copied()
                        .filter(|e| needle.is_empty() || e.value.to_lowercase().contains(&needle))
                        .collect();
                    let title = match kind {
                        ExcludeKind::Manual => t(de, "Selbst eingetragen", "Added by you"),
                        ExcludeKind::Denied => {
                            t(de, "Ohne Zugriff übernommen", "Added for missing access")
                        }
                    };
                    let header = if needle.is_empty() {
                        format!("{title} ({})", all.len())
                    } else {
                        format!("{title} ({} / {})", shown.len(), all.len())
                    };
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(header).strong().color(pal.accent));
                        if !all.is_empty() {
                            if kind == ExcludeKind::Denied
                                && ui
                                    .small_button(t(de, "Erneut prüfen", "Check again"))
                                    .on_hover_text(t(
                                        de,
                                        "Versucht jeden Ordner zu öffnen und entfernt die, die inzwischen lesbar sind oder nicht mehr existieren.",
                                        "Tries to open each folder and removes those that are readable now or no longer exist.",
                                    ))
                                    .clicked()
                            {
                                action = Some(ExcludeAction::Recheck);
                            }
                            if ui
                                .small_button(t(de, "Gruppe leeren", "Clear group"))
                                .clicked()
                            {
                                action = Some(ExcludeAction::ClearGroup(kind));
                            }
                        }
                    });
                    if all.is_empty() {
                        ui.label(
                            RichText::new(t(de, "Keine Einträge.", "No entries."))
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                        continue;
                    }
                    for e in shown {
                        ui.horizontal(|ui| {
                            if ui
                                .small_button(RichText::new("×").color(pal.danger).strong())
                                .on_hover_text(t(de, "Aus der Liste entfernen", "Remove from list"))
                                .clicked()
                            {
                                action = Some(ExcludeAction::Remove(e.value.clone()));
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(e.value.as_str())
                                        .monospace()
                                        .size(12.0)
                                        .color(pal.text_primary),
                                )
                                .truncate(),
                            );
                            if e.is_pattern() {
                                ui.label(
                                    RichText::new(t(de, "Muster", "pattern"))
                                        .size(11.0)
                                        .color(pal.text_muted),
                                );
                            }
                        });
                    }
                }
            });

        match action {
            Some(ExcludeAction::Add(kind, values)) => {
                let n = self.add_excludes(kind, &values);
                if kind == ExcludeKind::Manual {
                    self.excludes_page.input.clear();
                }
                self.excludes_page.message = Some((
                    if de {
                        format!("{n} hinzugefügt. Gilt ab dem nächsten Scan.")
                    } else {
                        format!("{n} added. Applies from the next scan.")
                    },
                    false,
                ));
            }
            Some(ExcludeAction::Remove(v)) => {
                self.settings.scan_excludes.retain(|e| e.value != v);
                self.save_settings();
                self.excludes_page.message = None;
            }
            Some(ExcludeAction::ClearGroup(kind)) => {
                let before = self.settings.scan_excludes.len();
                self.settings.scan_excludes.retain(|e| e.kind != kind);
                let n = before - self.settings.scan_excludes.len();
                self.save_settings();
                self.excludes_page.message = Some((
                    if de {
                        format!("{n} entfernt.")
                    } else {
                        format!("{n} removed.")
                    },
                    false,
                ));
            }
            Some(ExcludeAction::Recheck) => {
                let before = self.settings.scan_excludes.len();
                self.settings.scan_excludes.retain(|e| {
                    e.kind != ExcludeKind::Denied
                        || e.is_pattern()
                        || matches!(
                            std::fs::read_dir(&e.value),
                            Err(err) if err.kind() != std::io::ErrorKind::NotFound
                        )
                });
                let n = before - self.settings.scan_excludes.len();
                if n > 0 {
                    self.save_settings();
                }
                self.excludes_page.message = Some((
                    if de {
                        format!("{n} wieder lesbar oder verschwunden, aus der Liste entfernt.")
                    } else {
                        format!("{n} readable again or gone, removed from the list.")
                    },
                    false,
                ));
            }
            Some(ExcludeAction::Close) => self.toggle_side_view(MainView::Excludes),
            None => {}
        }
    }
}
