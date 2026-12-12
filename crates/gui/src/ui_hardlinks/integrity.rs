use super::*;
use duplicates::integrity::{Check, History, Status};

pub(super) enum Request {
    One,
    All,
    Remember,
}

pub(super) fn detail(
    ui: &mut egui::Ui,
    check: &Check,
    lang: Lang,
    pal: theme::Palette,
) -> Option<Request> {
    let mut request = None;
    let color = if check.alert() {
        pal.danger
    } else if check.status == Status::Equal {
        pal.success
    } else {
        pal.text_secondary
    };
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(color, RichText::new(check.label(lang == Lang::De)).strong());
        if let Some(date) = &check.reference {
            let kind = if check.at_link {
                lang.text("Verknüpft", "Linked")
            } else {
                lang.text("Referenz", "Reference")
            };
            ui.label(format!("{kind} · {date}"));
        }
        if check.status == Status::Unknown {
            if ui
                .button(lang.text("Heutigen Stand merken", "Record current content"))
                .on_hover_text(lang.text(
                    "SHA-512 ab heute. Frühere Änderungen lassen sich nicht beurteilen.",
                    "Start tracking now. Earlier changes cannot be inferred.",
                ))
                .clicked()
            {
                request = Some(Request::Remember);
            }
        } else if check.status != Status::Replaced
            && ui
                .button(lang.text("Inhalt prüfen", "Check content"))
                .clicked()
        {
            request = Some(Request::One);
        }
    });
    if let Some(date) = &check.first_difference {
        ui.colored_label(
            pal.danger,
            format!(
                "{} · {date}",
                lang.text("Erste erkannte Abweichung", "First detected mismatch")
            ),
        );
    }
    if check.status == Status::Changed {
        ui.colored_label(pal.danger,lang.text("Alle verknüpften Namen greifen auf den geänderten Inhalt zu. Version und Sicherung vor der weiteren Verwendung prüfen.",
            "All linked names use the changed content. Check the version and your backups before continuing."));
    } else if check.modified_time_differs {
        ui.weak(lang.text(
            "Änderungszeit weicht ab. Ein Zeitstempel allein belegt keine Inhaltsänderung.",
            "Modification time differs. A timestamp alone cannot prove a content change.",
        ));
    }
    if let Some(error) = &check.warning {
        ui.colored_label(pal.danger, error);
    }
    request
}

impl Workspace {
    pub(super) fn verify(
        &mut self,
        request: Request,
        visible: &[usize],
        ctx: &egui::Context,
        lang: Lang,
    ) {
        let Some(list) = &self.listing else { return };
        let remember = matches!(request, Request::Remember);
        let all = matches!(request, Request::All);
        let items: Vec<_> = visible
            .iter()
            .copied()
            .filter(|&i| all || i == self.index)
            .filter_map(|i| {
                let g = &list.groups[i];
                if all && g.check.as_ref()?.status == Status::Unknown {
                    return None;
                }
                Some((i, g.names.clone(), g.info.clone()))
            })
            .collect();
        let unknown = if all { visible.len() - items.len() } else { 0 };
        if items.is_empty() {
            self.message = Some((
                lang.text(
                    "Keine Referenzen in dieser Auswahl.",
                    "No references in this selection.",
                )
                .into(),
                false,
            ));
            return;
        }
        self.message = None;
        self.start(
            ctx,
            lang.text("SHA-512 prüfen", "Checking SHA-512"),
            items.len(),
            move |progress| {
                let mut history = History::load();
                let mut checks = Vec::new();
                for (i, names, info) in items {
                    if progress.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = (|| -> Result<Check, String> {
                        let source = &names[0];
                        platform::require_scan_access(source)?;
                        let mut check = if remember {
                            history.remember(source, &info, progress)
                        } else {
                            history.check(source, &info, progress)
                        }
                        .map_err(|e| e.to_string())?;
                        // A third-party updater may have replaced just one name.
                        for name in &names {
                            if !file_info(name)
                                .is_ok_and(|current| current.stamp.same_object(&info.stamp))
                            {
                                if check.status != Status::Changed {
                                    check.status = Status::Replaced;
                                }
                                check.warning = Some(format!(
                                    "{} · {}",
                                    lang.text("Pfad neu prüfen", "Rescan path"),
                                    name.display()
                                ));
                                break;
                            }
                        }
                        Ok(check)
                    })();
                    if progress.cancel.load(Ordering::Relaxed) && result.is_err() {
                        break;
                    }
                    checks.push((i, result.unwrap_or_else(Check::error)));
                    progress.checked.fetch_add(1, Ordering::Relaxed);
                }
                Ok(Outcome::Checked {
                    checks,
                    cancelled: progress.cancel.load(Ordering::Relaxed),
                    unknown,
                    remember,
                })
            },
        );
    }
}
