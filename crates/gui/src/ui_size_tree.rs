use super::*;
use dirsize_viewmodel::VisibleRow;
use std::sync::Arc;

impl DirectorySizeApp {
    pub(super) fn size_tree_active(&self) -> bool {
        self.settings.size_tree && self.main_view == MainView::Details && !self.dual_pane
    }

    pub(super) fn details_rows(&self) -> Arc<[VisibleRow]> {
        if self.min_size() > 0 {
            return Arc::clone(&self.large_rows().rows);
        }
        self.vm.result_rows(self.nav_dir, self.size_tree_active())
    }

    pub(super) fn toggle_tree_folder(&mut self, id: NodeId) {
        self.select_single(id);
        let _ = self.vm.dispatch(Command::ToggleExpand(id));
    }

    pub(super) fn show_places_menu(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let mut target = None;
        ui.menu_button(lang.text("Orte", "Places"), |ui| {
            if self.settings.show_quick_access && !self.settings.bookmarks.is_empty() {
                ui.label(lang.strings().qa_title);
                for bookmark in &self.settings.bookmarks {
                    if ui
                        .button(&bookmark.label)
                        .on_hover_text(bookmark.path.display().to_string())
                        .clicked()
                    {
                        target = Some(bookmark.path.clone());
                        ui.close();
                    }
                }
                ui.separator();
            }
            for mount in &self.mounts {
                if ui
                    .button(&mount.label)
                    .on_hover_text(mount.path.display().to_string())
                    .clicked()
                {
                    target = Some(mount.path.clone());
                    ui.close();
                }
            }
        });
        if let Some(path) = target {
            if self.expert {
                self.open_quick_access(path);
            } else {
                self.start_scan(path);
            }
        }
    }

    pub(super) fn show_tree_heading(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let tr = lang.strings();
        let store = self.vm.store().unwrap();
        let path = store.full_path(self.nav_dir);
        let n = *store.get(self.nav_dir).unwrap();
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(path.display().to_string()).font(theme::title_font(30.0)));
            if let Some(kind) = dirsize_core::explain::managed_folder(&path) {
                ui.colored_label(self.palette.accent, kind.label(lang == Lang::De))
                    .on_hover_text(kind.warning(lang == Lang::De));
            }
            ui.add_space(12.0);
            ui.label(
                RichText::new(format!(
                    "{} {}   ·   {} {}",
                    self.fmt_size(n.allocated_size),
                    lang.text("belegt", "allocated"),
                    format_int_locale(n.file_count as u64, lang),
                    tr.col_files
                ))
                .color(self.palette.text_secondary),
            );
            if self.history.can_back()
                && ui
                    .small_button(if self.returning_to_top_files() {
                        "← Top 100"
                    } else {
                        "←"
                    })
                    .on_hover_text(history_tip(&self.history, lang, false))
                    .clicked()
            {
                self.history_step(false);
            }
            if self.history.can_forward()
                && ui
                    .small_button("→")
                    .on_hover_text(history_tip(&self.history, lang, true))
                    .clicked()
            {
                self.history_step(true);
            }
            if self.nav_dir != NodeId::ROOT
                && ui.small_button("↑").on_hover_text(tr.nav_up_tip).clicked()
            {
                self.navigate_up();
            }
        });
        ui.add_space(7.0);
    }

    pub(super) fn show_tree_inspector(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.vm.selected().filter(|id| *id != self.nav_dir) else {
            return;
        };
        let Some(row) = self.details_rows().iter().find(|r| r.id == id).copied() else {
            return;
        };
        // At high zoom keep the table usable; the same inspector opens below the heading.
        if ui.available_width() < 720.0 {
            ui.collapsing(
                self.settings
                    .lang
                    .text("Auswahldetails", "Selection details"),
                |ui| {
                    self.selection_details(ui, row);
                },
            );
        } else {
            egui::Panel::right("tree_selection")
                .resizable(true)
                .default_size(272.0)
                .size_range(218.0..=ui.available_width() * 0.43)
                .frame(
                    egui::Frame::NONE
                        .fill(self.palette.bg_panel)
                        .inner_margin(16),
                )
                .show(ui, |ui| {
                    ScrollArea::vertical()
                        .id_salt("selection_details")
                        .show(ui, |ui| self.selection_details(ui, row));
                });
        }
    }

    fn selection_details(&mut self, ui: &mut egui::Ui, row: VisibleRow) {
        let lang = self.settings.lang;
        let tr = lang.strings();
        let targets = self.selected_action_nodes();
        let multiple = targets.len() > 1;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(lang.text("Auswahl", "Selection"))
                    .size(12.0)
                    .color(self.palette.text_secondary),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .small_button("×")
                    .on_hover_text(lang.text("Auswahl schließen", "Close selection"))
                    .clicked()
                {
                    self.multi_selected.clear();
                    self.selection_anchor = None;
                    let _ = self.vm.dispatch(Command::Select(None));
                }
            });
        });
        let store = self.vm.store().unwrap();
        if multiple {
            ui.heading(format!(
                "{} {}",
                format_int_locale(targets.len() as u64, lang),
                lang.text("markiert", "selected")
            ));
            let allocated = targets
                .iter()
                .filter_map(|&id| store.get(id))
                .fold(0u64, |sum, n| sum.saturating_add(n.allocated_size));
            ui.label(format!(
                "{} {}",
                self.fmt_size(allocated),
                lang.text("belegt", "allocated")
            ));
        } else {
            let path = store.full_path(row.id);
            let name = store.name_lossy(row.id).into_owned();
            let explanation = dirsize_core::explain::explain(
                store,
                row.id,
                &ui_cleanup::rules_from(&self.settings),
                dirsize_core::cleanup::user_home().as_deref(),
                lang == Lang::De,
            );
            ui.weak(if row.is_dir {
                tr.kind_dir
            } else {
                tr.kind_file
            });
            ui.label(RichText::new(name).font(theme::title_font(27.0)));
            ui.label(RichText::new(path.display().to_string()).color(self.palette.text_secondary));
            ui.add_space(14.0);
            ui.label(RichText::new(self.fmt_size(row.allocated_size)).size(29.0));
            ui.label(lang.text("Auf dem Datenträger belegt", "Allocated on disk"));
            ui.add_space(12.0);
            ui.separator();
            let mut field = |label: &str, value: String| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(self.palette.text_secondary));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(value));
                });
            };
            field(tr.col_size, self.fmt_size(row.logical_size));
            if row.is_dir {
                field(tr.col_files, format_int_locale(row.file_count as u64, lang));
                field(tr.col_dirs, format_int_locale(row.dir_count as u64, lang));
            }
            field(tr.col_mtime, format_date_locale(row.mtime_secs, lang));
            if let Some(e) = explanation {
                ui.separator();
                ui_details::explanation_ui(ui, "", &e, lang == Lang::De);
            }
            ui.add_space(12.0);
            if ui
                .button(lang.text("Im Dateimanager zeigen", "Show in file manager"))
                .clicked()
            {
                if let Err(e) = open_in_file_manager(&path) {
                    self.status_toast = Some((e, true));
                }
            }
            if ui.button(lang.text("Pfad kopieren", "Copy path")).clicked() {
                ui.ctx().copy_text(path.display().to_string());
            }
            if row.is_dir
                && !self
                    .settings
                    .cleanup_ignored
                    .iter()
                    .any(|p| path.starts_with(p))
                && ui
                    .button(lang.text("Nie zum Aufräumen vorschlagen", "Never suggest for cleanup"))
                    .clicked()
            {
                self.never_suggest(path.clone());
            }
            if !row.is_dir
                && ui
                    .button(lang.text("Hardlinks anzeigen", "Show hard links"))
                    .clicked()
            {
                self.analysis.links.focus(path);
                self.main_view = MainView::Hardlinks;
            }
            if !row.is_dir && ui.button(tr.preview_tip).clicked() {
                self.open_preview(row.id);
            }
        }
        let marked = self.vm.store().is_some_and(|s| {
            targets
                .iter()
                .all(|&id| self.basket.mark(&s.full_path(id)) == basket::BasketMark::Exact)
        });
        let label = if marked {
            lang.text("Vormerkung aufheben", "Unmark selection")
        } else {
            lang.text("Für Löschkorb vormerken", "Mark for collection")
        };
        let can_collect = !self.settings.hide_managed_cleanup
            || self.vm.store().is_some_and(|s| {
                targets
                    .iter()
                    .any(|&id| dirsize_core::explain::managed_folder(&s.full_path(id)).is_none())
            });
        if !targets.is_empty()
            && ui
                .add_enabled(can_collect, egui::Button::new(label))
                .on_disabled_hover_text(lang.text(
                    "In den Aufräum-Einstellungen ausgenommen.",
                    "Excluded in Cleanup settings.",
                ))
                .clicked()
        {
            self.toggle_basket_nodes(&targets);
        }
    }
}
