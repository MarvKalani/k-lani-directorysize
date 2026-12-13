//! Sammelkorb in der Desktop-App: Vormerken, Abgleich mit dem Scan und die Korb-Leiste rechts.

use super::*;
use basket::{BasketEntry, ToggleOutcome};
use dirsize_core::explain::managed_folder;
use std::path::Path;

/// Paths remain meaningful if a scan finishes between drag and drop.
pub(super) struct CollectDrag(pub Vec<PathBuf>);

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
                e.is_dir = n.is_dir();
            } else if e.path.starts_with(&root) && std::fs::symlink_metadata(&e.path).is_err() {
                // Im gescannten Bereich und auf der Platte verschwunden: gelöscht oder verschoben.
                gone.push(e.path.clone());
            }
        }
        if !gone.is_empty() {
            self.basket.retain(|e| !gone.contains(&e.path));
        }
        let ids: Vec<_> = self
            .basket
            .entries()
            .iter()
            .filter_map(|e| e.node)
            .collect();
        let mut sizes = store.reclaimable_sizes(&ids).into_iter();
        for entry in self.basket.entries_mut() {
            if entry.node.is_some() {
                entry.bytes = sizes.next().unwrap();
            }
        }
        self.basket.sort_by_size();
        self.basket_sync_key = Some(key);
    }

    /// Merkt die Knoten vor oder hebt die Vormerkung auf (alle schon vorgemerkt → entfernen).
    pub(super) fn toggle_basket_nodes(&mut self, ids: &[NodeId]) {
        self.collect_nodes(ids, true);
    }

    pub(super) fn collect_nodes(&mut self, ids: &[NodeId], toggle: bool) {
        let tr = self.settings.lang.strings();
        let Some(store) = self.vm.store() else {
            return;
        };
        let mut items: Vec<BasketEntry> = store
            .dedup_selection(ids)
            .into_iter()
            .filter_map(|id| {
                let n = store.get(id)?;
                let path = store.full_path(id);
                let bytes = n.allocated_size;
                let mut e = BasketEntry::new(path, bytes, n.is_dir());
                e.node = Some(id);
                Some(e)
            })
            .collect();
        let before = items.len();
        if self.settings.hide_managed_cleanup {
            items.retain(|e| managed_folder(&e.path).is_none());
        }
        let skipped = before - items.len();
        if skipped > 0 && items.is_empty() {
            self.status_toast = Some((self.settings.lang.text("System- und Programmordner sind vom Löschkorb ausgenommen (Einstellungen → Aufräumen).", "System and application folders are excluded from the basket (Settings → Cleanup).").into(), true));
        }
        if items.is_empty() {
            return;
        }
        let selected = items.len();
        let what = if selected == 1 {
            format!("„{}“", display_name(&items[0].path))
        } else {
            format!("{} {}", selected, tr.toast_entries)
        };
        let outcome = if toggle {
            self.basket.toggle_all(items)
        } else {
            let added = items
                .into_iter()
                .map(|e| usize::from(self.basket.add(e)))
                .sum::<usize>();
            ToggleOutcome::Added {
                added,
                covered: selected - added,
            }
        };
        self.basket_sync_key = None;
        self.sync_basket();
        let total = format!(
            "{}: {} · {}",
            tr.tab_basket,
            self.basket.len(),
            self.fmt_size(self.basket.total_bytes())
        );
        let mut msg = match outcome {
            ToggleOutcome::Added { added, covered } if added == 0 && covered > 0 => {
                format!("{what} {}", tr.toast_basket_covered)
            }
            ToggleOutcome::Added { added, .. } => {
                if toggle {
                    self.basket_open = true;
                }
                let what = if added == selected {
                    what
                } else {
                    format!("{added} {}", tr.toast_entries)
                };
                format!("{what} {} ({total})", tr.toast_basket_added)
            }
            ToggleOutcome::Removed(_) => format!("{what} {} ({total})", tr.toast_basket_removed),
        };
        if skipped > 0 {
            msg.push_str(&format!(
                " · {skipped} {}",
                self.settings.lang.text("ausgenommen", "excluded")
            ));
        }
        self.status_toast = Some((msg, false));
    }

    /// Löscht alle vorgemerkten Einträge, die im aktuellen Scan liegen.
    /// Endgültig geht über die bestehende Rückfrage, der Papierkorb direkt.
    fn delete_basket(&mut self, permanent: bool) {
        if self.vm.is_busy() {
            return;
        }
        let Some(store) = self.vm.store() else { return };
        let mut ids = Vec::new();
        for entry in self.basket.entries() {
            let Some(id) = store
                .find_node_by_path(&entry.path)
                .filter(|id| *id != NodeId::ROOT)
            else {
                continue;
            };
            if !entry.original.as_ref().is_some_and(|expected| {
                dirsize_core::snapshot::stamp(&entry.path).as_ref().ok() == Some(expected)
            }) {
                self.status_toast = Some((
                    format!(
                        "{} · {}",
                        entry.path.display(),
                        self.settings.lang.text(
                            "Seit dem Vormerken geändert. Bitte erneut auswählen.",
                            "Changed since collection. Please select again."
                        )
                    ),
                    true,
                ));
                return;
            }
            ids.push(id);
        }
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

    pub(super) fn show_collector_strip(&mut self, ui: &mut egui::Ui) {
        if self.vm.store().is_none() {
            return;
        }
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let count = self.basket.len();
        let eligible = self
            .basket
            .entries()
            .iter()
            .filter(|e| e.node.is_some())
            .count();
        let dragging = egui::DragAndDrop::has_payload_of_type::<CollectDrag>(ui.ctx());
        let celebration = self
            .deletion_celebration
            .filter(|(t, _)| t.elapsed().as_secs_f32() < 1.65);
        self.deletion_celebration = celebration;
        egui::Panel::bottom("collector_strip")
            .frame(egui::Frame::NONE.fill(pal.bg_panel))
            .show(ui, |ui| {
                let frame = egui::Frame::NONE
                    .fill(pal.bg_panel)
                    .stroke(Stroke::new(
                        1.0,
                        if dragging { pal.accent } else { pal.border },
                    ))
                    .inner_margin(egui::Margin::symmetric(14, 8));
                if dragging {
                    ui.visuals_mut().widgets.active.bg_fill = pal.bg_row_selected;
                    ui.visuals_mut().widgets.active.bg_stroke = Stroke::new(2., pal.accent);
                }
                let (zone, dropped) = ui.dnd_drop_zone::<CollectDrag, _>(frame, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(18.), Sense::hover());
                        paint_icon(ui.painter(), r, Icon::Trash, pal.accent);
                        if ui.button(lang.text("Löschkorb", "Delete basket")).clicked() {
                            self.basket_open = !self.basket_open;
                        }
                        ui.label(format!(
                            "≈ {} {} · {count} {}",
                            self.fmt_size(self.basket.total_bytes()),
                            lang.text("freigebbar", "reclaimable"),
                            if count == 1 {
                                tr.entry_one
                            } else {
                                tr.toast_entries
                            }
                        ));
                        if let Some((_, n)) = celebration {
                            ui.label(
                                RichText::new(format!(
                                    "✓ {n} {}",
                                    lang.text("gelöscht", "deleted")
                                ))
                                .color(pal.success),
                            );
                        } else if dragging || count == 0 {
                            ui.label(
                                RichText::new(
                                    lang.text("Zum Sammeln hier ablegen", "Drop here to collect"),
                                )
                                .color(if dragging {
                                    pal.accent
                                } else {
                                    pal.text_secondary
                                }),
                            );
                        }
                        if count > 0 {
                            let label = if eligible == count {
                                tr.basket_delete_perm.to_owned()
                            } else {
                                format!("{} ({eligible}/{count})", tr.basket_delete_perm)
                            };
                            if ui
                                .add_enabled(
                                    eligible > 0
                                        && !self.vm.is_busy()
                                        && self.pending_perm_delete.is_none(),
                                    egui::Button::new(RichText::new(label).color(Color32::WHITE))
                                        .fill(pal.danger),
                                )
                                .clicked()
                            {
                                self.delete_basket(true);
                            }
                        }
                    });
                });
                if let Some(payload) = egui::DragAndDrop::payload::<CollectDrag>(ui.ctx()) {
                    if let (Some(first), Some(mouse)) =
                        (payload.0.first(), ui.input(|i| i.pointer.hover_pos()))
                    {
                        let label = if payload.0.len() > 1 {
                            format!("+ {} {}", payload.0.len(), tr.toast_entries)
                        } else {
                            format!("+ {}", display_name(first))
                        };
                        let paint = ui.ctx().layer_painter(egui::LayerId::new(
                            egui::Order::Tooltip,
                            egui::Id::unique("collect_drag_label"),
                        ));
                        let galley = paint.layout_no_wrap(
                            label,
                            FontId::proportional(14.),
                            pal.text_primary,
                        );
                        let pos = mouse + Vec2::new(14., -27.);
                        let bounds = Rect::from_min_size(pos, galley.size()).expand(5.);
                        paint.rect_filled(bounds, 0, pal.bg_elevated);
                        paint.rect_stroke(
                            bounds,
                            0,
                            Stroke::new(1., pal.accent),
                            egui::StrokeKind::Inside,
                        );
                        paint.galley(pos, galley, pal.text_primary);
                    }
                }
                if let Some(payload) = dropped {
                    if !self.vm.is_busy() {
                        let store = self.vm.store().unwrap();
                        let ids: Vec<_> = payload
                            .0
                            .iter()
                            .filter_map(|p| store.find_node_by_path(p))
                            .collect();
                        self.collect_nodes(&ids, false);
                    }
                }
                if self.settings.reduce_motion {
                    if let Some((start, _)) = celebration {
                        ui.ctx().request_repaint_after(
                            Duration::from_secs_f32(1.65).saturating_sub(start.elapsed()),
                        );
                    }
                } else if let Some((start, _)) = celebration {
                    let t = start.elapsed().as_secs_f32() / 1.65;
                    let origin = zone.response.rect.left_center() + Vec2::new(115., 0.);
                    let painter = ui.ctx().layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::unique("deletion_confetti"),
                    ));
                    for i in 0..32 {
                        let u = (i as f32 * 0.618034).fract();
                        let pos = origin
                            + Vec2::new(
                                (u - 0.5) * 260. * t,
                                -t * (180. + (i % 7) as f32 * 28.) + 310. * t * t,
                            );
                        let col = [pal.accent, pal.success, pal.folder_tint, pal.text_primary]
                            [i % 4]
                            .gamma_multiply((1. - t).sqrt());
                        let tail = Vec2::angled(u * std::f32::consts::TAU + t * 9.) * 5.;
                        painter.line_segment([pos - tail, pos + tail], Stroke::new(2.5, col));
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(16));
                }
            });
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
                                        if resp.hovered() && !*is_dir {
                                            self.basket_preview = *node;
                                        }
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
                            if let Some(kind) = managed_folder(path) {
                                ui.colored_label(
                                    pal.accent,
                                    kind.warning(self.settings.lang == Lang::De),
                                );
                            }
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
            self.basket_sync_key = None;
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
