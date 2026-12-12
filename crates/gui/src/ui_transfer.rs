//! Two-pane operations only run from an immutable, revalidated review.
use super::*;
use dirsize_core::snapshot::{stamp, Stamp};
use std::path::Path;

pub(super) struct RightDrag(pub Vec<PathBuf>);
pub(super) struct Transfer {
    right: bool,
    moving: bool,
    dir: PathBuf,
    destination: Stamp,
    sources: Vec<(NodeId, PathBuf, Stamp)>,
}

pub(super) fn new_folder(base: &Path, archive: &Path) -> PathBuf {
    let stem = archive
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("extracted");
    let mut dst = base.join(stem);
    for n in 2..10000 {
        if matches!(dst.try_exists(), Ok(false)) && std::fs::symlink_metadata(&dst).is_err() {
            break;
        }
        dst = base.join(format!("{stem} ({n})"));
    }
    dst
}

impl Transfer {
    fn dest(&self, src: &Path) -> PathBuf {
        self.dir.join(src.file_name().unwrap())
    }
    fn check(&self, store: &dirsize_core::TreeStore) -> bool {
        if stamp(&self.dir).as_ref().ok() != Some(&self.destination) {
            return false;
        }
        let mut names = HashSet::new();
        self.sources.iter().all(|(id, src, old)| {
            let dst = self.dest(src);
            store.get(*id).is_some_and(|n| !n.is_deleted())
                && store.full_path(*id) == *src
                && stamp(src).as_ref().ok() == Some(old)
                && !self.dir.starts_with(src)
                && names.insert(dst.clone())
                && std::fs::symlink_metadata(dst)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
    }
}

#[derive(Default)]
pub(super) struct SearchPanel {
    pub open: bool,
    pub returning: bool,
    query: String,
    hits: Vec<PathBuf>,
    marks: HashSet<usize>,
    anchor: Option<usize>,
    offset: f32,
}
impl SearchPanel {
    pub fn from_search(sm: GuiSearchModal) -> Self {
        Self {
            open: true,
            query: sm.query,
            hits: sm.results.into_iter().map(|r| r.2).collect(),
            ..Default::default()
        }
    }
}
impl DirectorySizeApp {
    pub(super) fn search_panel_active(&self) -> bool {
        self.dual_pane
            && self.main_view == MainView::Details
            && self.panels[usize::from(self.right_active)].open
    }

    fn source_vm(&self, right: bool) -> Option<&ViewModel> {
        if right {
            self.secondary_pane.as_ref().map(|s| &s.vm)
        } else {
            Some(&self.vm)
        }
    }
    pub(super) fn plan_transfer(
        &mut self,
        right: bool,
        moving: bool,
        ids: Vec<NodeId>,
        dir: PathBuf,
    ) {
        let Some(vm) = self.source_vm(right) else {
            return;
        };
        if vm.is_busy() || self.vm.is_busy() || self.panels.iter().any(|p| p.open) {
            self.status_toast = Some((
                self.settings
                    .lang
                    .text(
                        "Zuerst Scan beenden und Trefferlisten schließen.",
                        "Finish scanning and close search results first.",
                    )
                    .into(),
                true,
            ));
            return;
        }
        let Some(s) = vm.store() else { return };
        let planned = (|| {
            let destination = stamp(&dir).ok().filter(|d| d.dir && !d.link)?;
            let sources = s
                .dedup_selection(&ids)
                .into_iter()
                .map(|id| {
                    let p = s.full_path(id);
                    if id == NodeId::ROOT || p.file_name().is_none() {
                        return None;
                    }
                    let st = stamp(&p).ok()?;
                    Some((id, p, st))
                })
                .collect::<Option<Vec<_>>>()?;
            if sources.is_empty() {
                return None;
            }
            Some(Transfer {
                right,
                moving,
                dir,
                destination,
                sources,
            })
        })();
        if planned.is_none() {
            self.status_toast = Some((
                self.settings
                    .lang
                    .text(
                        "Quelle oder Ziel nicht verfügbar.",
                        "Source or destination unavailable.",
                    )
                    .into(),
                true,
            ));
        }
        self.transfer = planned;
    }
    pub(super) fn review_transfer(&mut self, ui: &mut egui::Ui) {
        let t = self.transfer.as_ref().unwrap();
        let lang = self.settings.lang;
        let mut cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let mut apply = false;
        let label = if t.moving {
            lang.text("Verschieben", "Move")
        } else {
            lang.text("Kopieren", "Copy")
        };
        let blocked = self
            .source_vm(t.right)
            .and_then(|vm| vm.store())
            .is_none_or(|s| !t.check(s));
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading(format!(
                "{label} · {} · {}",
                t.sources.len(),
                if t.right {
                    lang.text("Rechts → Links", "Right → Left")
                } else {
                    lang.text("Links → Rechts", "Left → Right")
                }
            ));
            if blocked {
                ui.colored_label(
                    self.palette.danger,
                    lang.text(
                        "Ziel belegt oder Auswahl geändert. Vorgang gesperrt.",
                        "Destination exists or selection changed. Operation blocked.",
                    ),
                );
            }
            ui.horizontal(|ui| {
                cancel |= ui.button(lang.text("Abbrechen", "Cancel")).clicked();
                apply = ui.add_enabled(!blocked, egui::Button::new(label)).clicked();
            });
            ScrollArea::vertical().show(ui, |ui| {
                for (_, p, _) in &t.sources {
                    ui.separator();
                    ui.label(format!(
                        "{}  {}",
                        lang.text("Quelle", "Source"),
                        p.display()
                    ));
                    ui.strong(format!(
                        "{}  {}",
                        lang.text("Ziel", "Destination"),
                        t.dest(p).display()
                    ));
                }
            });
        });
        if cancel {
            self.transfer = None;
        } else if apply && !blocked {
            let t = self.transfer.take().unwrap();
            let ids = t.sources.into_iter().map(|e| e.0).collect();
            if t.right {
                self.execute_secondary_op(if t.moving {
                    SecondaryOp::MoveToLeft(ids)
                } else {
                    SecondaryOp::CopyToLeft(ids)
                });
            } else if t.moving {
                self.trigger_move_to_dir(ids, t.dir);
            } else {
                self.trigger_copy_to_dir(ids, t.dir);
            }
        }
    }

    pub(super) fn drag_between(&mut self, ui: &mut egui::Ui, left: Rect, right: Rect) {
        let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        let (from_right, paths, zone, dir) = if right.contains(pos) {
            let Some(payload) = egui::DragAndDrop::payload::<ui_basket::CollectDrag>(ui.ctx())
            else {
                return;
            };
            (
                false,
                payload.0.clone(),
                right,
                self.secondary_pane.as_ref().unwrap().current_dir_path(),
            )
        } else if left.contains(pos) {
            let Some(payload) = egui::DragAndDrop::payload::<RightDrag>(ui.ctx()) else {
                return;
            };
            (true, payload.0.clone(), left, self.current_nav_dir_path())
        } else {
            return;
        };
        if ui.ctx().layer_id_at(pos) != Some(ui.layer_id()) || self.panels.iter().any(|p| p.open) {
            return;
        }
        let moving = ui.input(|i| i.modifiers.shift);
        let lang = self.settings.lang;
        let label = if moving {
            lang.text("Verschieben", "Move")
        } else {
            lang.text(
                "Kopieren · Umschalt zum Verschieben",
                "Copy · Shift to move",
            )
        };
        let painter = ui.painter_at(zone);
        painter.rect_filled(zone, 0, self.palette.bg_base.gamma_multiply(0.9));
        painter.text(
            zone.center(),
            Align2::CENTER_CENTER,
            format!("{label}\n{}", dir.display()),
            FontId::proportional(15.),
            self.palette.accent,
        );
        if ui.input(|i| i.pointer.primary_released()) {
            egui::DragAndDrop::clear_payload(ui.ctx());
            let Some(store) = self.source_vm(from_right).and_then(|vm| vm.store()) else {
                return;
            };
            if let Some(ids) = paths
                .iter()
                .map(|p| store.find_node_by_path(p))
                .collect::<Option<Vec<_>>>()
            {
                self.plan_transfer(from_right, moving, ids, dir);
            }
        }
    }

    pub(super) fn show_search_panel(&mut self, ui: &mut egui::Ui, right: bool) -> bool {
        let lang = self.settings.lang;
        let p = &mut self.panels[usize::from(right)];
        if p.hits.is_empty() {
            return false;
        }
        if !p.open {
            if ui
                .small_button(format!("← {} ({})", p.query, p.hits.len()))
                .clicked()
            {
                p.open = true;
            }
            return p.open;
        }
        let mut jump = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "{} · {} / {}",
                p.query,
                p.marks.len(),
                p.hits.len()
            ));
            if ui.button(lang.text("Zum Ordner", "Show folder")).clicked() {
                p.open = false;
                p.returning = false;
            }
            if ui.button("×").clicked() {
                *p = Default::default();
            }
        });
        let result = ScrollArea::vertical()
            .id_salt(("panel-results", right))
            .vertical_scroll_offset(p.offset)
            .show_rows(ui, 23., p.hits.len(), |ui, range| {
                for i in range {
                    let row = ui
                        .add_sized(
                            [ui.available_width(), 23.],
                            egui::Button::selectable(
                                p.marks.contains(&i),
                                p.hits[i].display().to_string(),
                            )
                            .truncate(),
                        )
                        .on_hover_text(p.hits[i].display().to_string());
                    if row.double_clicked() {
                        jump = Some(p.hits[i].clone());
                    } else if row.clicked() {
                        let (ctrl, shift) = ui.input(|i| {
                            (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift)
                        });
                        if !ctrl {
                            p.marks.clear();
                        }
                        if shift {
                            let a = p.anchor.unwrap_or(i);
                            p.marks.extend(a.min(i)..=a.max(i));
                        } else {
                            p.anchor = Some(i);
                            if !p.marks.remove(&i) {
                                p.marks.insert(i);
                            }
                        }
                    }
                }
            });
        p.offset = result.state.clamped_offset().y;
        if let Some(path) = jump {
            let Some(store) = self.source_vm(right).and_then(|v| v.store()) else {
                return true;
            };
            if let Some(id) = store.find_node_by_path(&path) {
                let dir = store.get(id).unwrap().parent;
                self.panels[usize::from(right)].open = false;
                self.panels[usize::from(right)].returning = true;
                if right {
                    let sp = self.secondary_pane.as_mut().unwrap();
                    sp.enter_dir(dir, false);
                    sp.selected = Some(id);
                    sp.scroll_to_sel = true;
                } else {
                    self.navigate_to_dir(dir, true);
                    self.select_single(id);
                    self.kbd_scroll = true;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_suggests_fresh_name_even_if_stem_exists() {
        let d = dirsize_core::temp_dir::TempDir::new().unwrap();
        let base = d.path();
        std::fs::create_dir(base.join("A")).unwrap();
        std::fs::write(base.join("A (2)"), b"keep").unwrap();
        assert_eq!(new_folder(base, &base.join("A.zip")), base.join("A (3)"));
    }
    #[test]
    fn source_replacement_or_destination_conflict_cancels_the_review() {
        let d = dirsize_core::temp_dir::TempDir::new().unwrap();
        let dest = d.path().join("other");
        std::fs::create_dir(&dest).unwrap();
        let src = d.path().join("test");
        std::fs::write(&src, b"abc").unwrap();
        let mut vm = ViewModel::default();
        vm.dispatch(Command::ScanSync {
            path: d.path().into(),
            options: ScanOptions::default(),
        })
        .unwrap();
        let store = vm.store().unwrap();
        let id = store.find_node_by_path(&src).unwrap();
        let plan = Transfer {
            right: false,
            moving: true,
            dir: dest.clone(),
            destination: stamp(&dest).unwrap(),
            sources: vec![(id, src.clone(), stamp(&src).unwrap())],
        };
        assert!(plan.check(store));
        std::fs::rename(&src, d.path().join("old")).unwrap();
        std::fs::write(&src, b"abc").unwrap();
        assert!(!plan.check(store));
        std::fs::write(dest.join("test"), b"existing").unwrap();
        assert!(!plan.check(store));
    }
}
