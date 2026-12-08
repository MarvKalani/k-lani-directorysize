//! Sammelkorb in der Desktop-App: Vormerken, Abgleich mit dem Scan und die Korb-Leiste rechts.

use super::*;
use basket::{BasketEntry, ToggleOutcome};
use std::path::Path;

impl DirectorySizeApp {
    /// Gleicht den Korb mit dem aktuellen Scan ab, sobald sich der Baum geändert hat:
    /// Knoten zuordnen, Größen nachführen und Einträge entfernen, die es nicht mehr gibt.
    pub(super) fn sync_basket(&mut self) {
        if self.basket.is_empty() {
            self.basket_sync_key = None;
            return;
        }
        if self.vm.is_busy() {
            return;
        }
        let Some(store) = self.vm.store() else {
            for e in self.basket.entries_mut() {
                e.node = None;
            }
            return;
        };
        let key = (store.root_path().to_path_buf(), store.generation());
        if self.basket_sync_key.as_ref() == Some(&key) {
            return;
        }
        let root = key.0.clone();
        let mut gone: Vec<PathBuf> = Vec::new();
        for e in self.basket.entries_mut() {
            e.node = store
                .find_node_by_path(&e.path)
                .filter(|&id| id != NodeId::ROOT);
            if let Some(n) = e.node.and_then(|id| store.get(id)) {
                e.bytes = n.allocated_size;
                e.is_dir = n.is_dir();
            } else if e.path.starts_with(&root) && std::fs::symlink_metadata(&e.path).is_err() {
                // Im gescannten Bereich und auf der Platte verschwunden: gelöscht oder verschoben.
                gone.push(e.path.clone());
            }
        }
        if !gone.is_empty() {
            self.basket.retain(|e| !gone.contains(&e.path));
        }
        self.basket.sort_by_size();
        self.basket_sync_key = Some(key);
    }

    /// Merkt die Knoten vor oder hebt die Vormerkung auf (alle schon vorgemerkt → entfernen).
    pub(super) fn toggle_basket_nodes(&mut self, ids: &[NodeId]) {
        let tr = self.settings.lang.strings();
        let Some(store) = self.vm.store() else {
            return;
        };
        let items: Vec<BasketEntry> = store
            .dedup_selection(ids)
            .into_iter()
            .filter_map(|id| {
                let n = store.get(id)?;
                let mut e = BasketEntry::new(store.full_path(id), n.allocated_size, n.is_dir());
                e.node = Some(id);
                Some(e)
            })
            .collect();
        if items.is_empty() {
            return;
        }
        let selected = items.len();
        let what = if selected == 1 {
            format!("„{}“", display_name(&items[0].path))
        } else {
            format!("{} {}", selected, tr.toast_entries)
        };
        let outcome = self.basket.toggle_all(items);
        self.basket.sort_by_size();
        self.basket_sync_key = None;
        let total = format!(
            "{}: {} · {}",
            tr.tab_basket,
            self.basket.len(),
            self.fmt_size(self.basket.total_bytes())
        );
        let msg = match outcome {
            ToggleOutcome::Added { added, covered } if added == 0 && covered > 0 => {
                format!("{what} {}", tr.toast_basket_covered)
            }
            ToggleOutcome::Added { added, .. } => {
                self.basket_open = true;
                let what = if added == selected {
                    what
                } else {
                    format!("{added} {}", tr.toast_entries)
                };
                format!("{what} {} ({total})", tr.toast_basket_added)
            }
            ToggleOutcome::Removed(_) => format!("{what} {} ({total})", tr.toast_basket_removed),
        };
        self.status_toast = Some((msg, false));
    }

    /// Löscht alle vorgemerkten Einträge, die im aktuellen Scan liegen.
    /// Endgültig geht über die bestehende Rückfrage, der Papierkorb direkt.
    fn delete_basket(&mut self, permanent: bool) {
        let ids: Vec<NodeId> = self
            .basket
            .entries()
            .iter()
            .filter_map(|e| e.node)
            .collect();
        if ids.is_empty() {
            let tr = self.settings.lang.strings();
            self.status_toast = Some((tr.toast_basket_none_in_scan.into(), true));
            return;
        }
        if permanent {
            self.ask_permanent_delete_nodes(ids);
        } else {
            self.trigger_trash_nodes(ids);
        }
        // Nach dem Löschen ist die Baum-Generation neu: der nächste Abgleich räumt den Korb auf.
        self.basket_sync_key = None;
    }

    /// Springt in der Ordneransicht zum Eintrag.
    fn reveal_basket_node(&mut self, id: NodeId) {
        if let Some(parent) = self
            .vm
            .store()
            .and_then(|s| s.get(id))
            .map(|n| n.parent)
            .filter(|p| p.is_some())
        {
            self.navigate_to_dir(parent, true);
        }
        self.select_single(id);
        self.kbd_scroll = true;
        self.main_view = MainView::Details;
    }

    /// Korb-Leiste rechts (nur wenn geöffnet).
    pub(super) fn show_basket_panel(&mut self, ui: &mut egui::Ui) {
        if !self.basket_open {
            return;
        }
        let pal = self.palette;
        let tr = self.settings.lang.strings();
        let total_label = self.fmt_size(self.basket.total_bytes());
        let count = self.basket.len();
        let in_scan = self
            .basket
            .entries()
            .iter()
            .filter(|e| e.node.is_some())
            .count();
        let outside = count - in_scan;
        let rows: Vec<(PathBuf, String, bool, Option<NodeId>)> = self
            .basket
            .entries()
            .iter()
            .map(|e| (e.path.clone(), self.fmt_size(e.bytes), e.is_dir, e.node))
            .collect();

        let mut remove: Option<PathBuf> = None;
        let mut reveal: Option<NodeId> = None;
        let mut do_perm = false;
        let mut do_trash = false;
        let mut do_clear = false;
        let mut close = false;

        egui::Panel::right("basket_panel")
            .resizable(true)
            .default_size(330.0)
            .min_size(250.0)
            .max_size(600.0)
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg_panel)
                    .inner_margin(egui::Margin::same(10))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    paint_icon(ui.painter(), r, Icon::Trash, pal.danger);
                    ui.label(RichText::new(tr.basket_title).strong().size(14.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("×").size(15.0).color(pal.text_secondary),
                                )
                                .frame(false),
                            )
                            .on_hover_text(tr.basket_close)
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                ui.label(
                    RichText::new(format!(
                        "{count} {} · {total_label}",
                        if count == 1 {
                            tr.entry_one
                        } else {
                            tr.toast_entries
                        }
                    ))
                    .size(13.0)
                    .strong()
                    .color(if count > 0 {
                        pal.danger
                    } else {
                        pal.text_muted
                    }),
                );
                ui.add_space(4.0);
                ui.separator();

                if rows.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr.basket_hint).color(pal.text_muted));
                    return;
                }

                let footer_h = if outside > 0 { 132.0 } else { 112.0 };
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - footer_h).max(80.0))
                    .show(ui, |ui| {
                        for (path, size, is_dir, node) in &rows {
                            ui.horizontal(|ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                let (icon, col) = if *is_dir {
                                    (Icon::Folder, pal.folder_tint)
                                } else {
                                    (Icon::File, pal.text_muted)
                                };
                                paint_icon(ui.painter(), r, icon, col);
                                let name_w = (ui.available_width() - 100.0).max(60.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(name_w, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        let name_col = if node.is_some() {
                                            pal.text_primary
                                        } else {
                                            pal.text_muted
                                        };
                                        let resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(display_name(path))
                                                        .color(name_col),
                                                )
                                                .truncate()
                                                .sense(Sense::click()),
                                            )
                                            .on_hover_text(path.to_string_lossy().as_ref());
                                        if resp.clicked() {
                                            reveal = *node;
                                        }
                                    },
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("×")
                                                    .size(15.0)
                                                    .color(pal.text_secondary),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(tr.basket_remove_tip)
                                        .clicked()
                                    {
                                        remove = Some(path.clone());
                                    }
                                    ui.label(
                                        RichText::new(size)
                                            .monospace()
                                            .size(12.0)
                                            .color(pal.text_primary),
                                    );
                                });
                            });
                            let sub = match (node, path.parent()) {
                                (None, _) => tr.basket_outside.to_string(),
                                (Some(_), Some(parent)) => parent.to_string_lossy().into_owned(),
                                (Some(_), None) => String::new(),
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(sub).size(11.0).color(pal.text_muted),
                                )
                                .truncate(),
                            );
                            ui.add_space(3.0);
                        }
                    });

                ui.separator();
                if outside > 0 {
                    ui.label(
                        RichText::new(format!("{outside} {}", tr.basket_outside))
                            .size(11.5)
                            .color(pal.text_muted),
                    );
                }
                let full_w = ui.available_width();
                if ui
                    .add_enabled(
                        in_scan > 0,
                        egui::Button::new(
                            RichText::new(tr.basket_delete_perm)
                                .color(Color32::WHITE)
                                .strong(),
                        )
                        .fill(pal.danger)
                        .min_size(Vec2::new(full_w, 28.0)),
                    )
                    .clicked()
                {
                    do_perm = true;
                }
                if ui
                    .add_enabled(
                        in_scan > 0,
                        egui::Button::new(tr.basket_trash).min_size(Vec2::new(full_w, 24.0)),
                    )
                    .clicked()
                {
                    do_trash = true;
                }
                ui.label(
                    RichText::new(tr.basket_trash_note)
                        .size(11.0)
                        .color(pal.text_muted),
                );
                if ui
                    .add(egui::Button::new(tr.basket_clear).frame(false))
                    .on_hover_text(tr.basket_remove_tip)
                    .clicked()
                {
                    do_clear = true;
                }
            });

        if close {
            self.basket_open = false;
        }
        if let Some(p) = remove {
            self.basket.remove(&p);
        }
        if do_clear {
            self.basket.clear();
        }
        if let Some(id) = reveal {
            self.reveal_basket_node(id);
        }
        if do_perm {
            self.delete_basket(true);
        } else if do_trash {
            self.delete_basket(false);
        }
    }
}

/// Dateiname für die Anzeige (Laufwerks-Wurzeln haben keinen, dann der ganze Pfad).
fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}
