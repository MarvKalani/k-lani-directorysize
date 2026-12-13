//! Guided disk usage, cleanup choices and an explicit, reversible trash step.
//! A guide selection is scoped to one completed scan. Never inherit expert marks.
mod overview;
mod profiles;
mod review;
mod scope;

use super::*;
use dirsize_core::{snapshot::Stamp, TreeStore};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    #[default]
    Space,
    Suggestions,
    Review,
}
#[derive(Default)]
pub(super) struct Guide {
    profiles: profiles::Panel,
    step: Step,
    overview: overview::Overview,
    area: scope::Scope,
    picks: HashMap<NodeId, Stamp>,
    estimate: u64,
    detail: Option<NodeId>,
    entered_review: Option<f64>,
    scope: Option<(PathBuf, u64)>,
}

fn primary(ui: &mut egui::Ui, pal: Palette, label: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).size(15.).strong().color(pal.on_accent))
            .fill(pal.accent)
            .stroke(Stroke::NONE)
            .min_size(egui::vec2(160., 37.)),
    )
}

fn steps(ui: &mut egui::Ui, step: &mut Step, lang: Lang, pal: Palette) {
    let narrow = ui.available_width() < 845.;
    let labels = if narrow {
        [
            lang.text("Belegung", "Usage"),
            lang.text("Aufräumen", "Cleanup"),
            lang.text("Gewinn", "Savings"),
        ]
    } else {
        [
            lang.text("Was belegt den Platz?", "What takes up space?"),
            lang.text("Was kann ich entfernen?", "What can I remove?"),
            lang.text("Wie viel wird frei?", "How much can I reclaim?"),
        ]
    };
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), if narrow { 42. } else { 58. }),
        Sense::hover(),
    );
    let width = rect.width() / 3.;
    for (i, key) in [Step::Space, Step::Suggestions, Step::Review]
        .into_iter()
        .enumerate()
    {
        let r = Rect::from_min_size(
            rect.left_top() + Vec2::new(width * i as f32, 0.),
            Vec2::new(width, rect.height()),
        );
        let resp = ui
            .interact(r, ui.scope_id().with(("step", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            *step = key;
        }
        let active = *step == key;
        let p = ui.painter_at(r);
        if resp.hovered() || resp.has_focus() {
            p.rect_filled(r, 0, pal.bg_row_hover);
        }
        let ink = if active { pal.accent } else { pal.text_muted };
        let pad = if narrow { 6. } else { 14. };
        p.text(
            r.left_center() + Vec2::new(pad, 0.),
            Align2::LEFT_CENTER,
            format!("{:02}", i + 1),
            FontId::monospace(if narrow { 12. } else { 15. }),
            ink,
        );
        p.text(
            r.left_center() + Vec2::new(pad + if narrow { 23. } else { 33. }, 0.),
            Align2::LEFT_CENTER,
            labels[i],
            theme::title_font(if narrow { 14. } else { 18. }),
            if active {
                pal.text_primary
            } else {
                pal.text_secondary
            },
        );
        p.rect_filled(
            Rect::from_min_max(
                r.left_bottom() - Vec2::new(0., if active { 3. } else { 1. }),
                r.right_bottom() - Vec2::new(4., 0.),
            ),
            0,
            if active { ink } else { pal.border },
        );
    }
}

impl DirectorySizeApp {
    pub(super) fn enter_guide(&mut self) {
        self.expert = false;
        self.guide = Guide::default();
        self.multi_selected.clear();
        self.selection_anchor = None;
        self.pending_tab = false;
        self.basket_open = false;
        self.status_toast = None;
        if self.guide_side_page() {
            self.main_view = self.prev_view;
        }
    }

    fn enter_expert(&mut self, commander: bool) {
        self.expert = true;
        self.guide = Guide::default();
        if self.guide_side_page() {
            self.main_view = self.prev_view;
        }
        if commander || (self.pending_start_split && self.vm.store().is_some()) {
            self.pending_start_split = false;
            self.main_view = MainView::Details;
            if !self.dual_pane {
                self.toggle_dual_pane();
            }
        }
    }

    fn guide_side_page(&self) -> bool {
        matches!(
            self.main_view,
            MainView::Settings | MainView::Excludes | MainView::Log
        )
    }

    pub(super) fn guide_input(&mut self, ctx: &egui::Context) {
        if self.preview_modal.is_some()
            || self.show_errors_modal
            || self.guide_side_page()
            || self.editor_modal.is_some()
            || self.update_dialog
        {
            if ctx.input(|i| i.key_pressed(Key::Escape)) && !ctx.egui_wants_keyboard_input() {
                if self.preview_modal.is_some() {
                    self.preview_modal = None;
                } else if self.show_errors_modal {
                    self.show_errors_modal = false;
                } else if self.guide_side_page() {
                    self.main_view = self.prev_view;
                }
            }
            return;
        }
        if self.vm.is_busy() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.vm.cancel_active_job();
            }
            return;
        }
        self.handle_dropped_files(ctx);
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::F9)) && self.vm.store().is_some() {
            self.enter_expert(true);
        } else if ctx.input(|i| {
            i.key_pressed(Key::Escape)
                || i.key_pressed(Key::Backspace)
                || i.pointer.button_clicked(egui::PointerButton::Extra1)
        }) {
            if self.guide.profiles.open {
                self.guide.profiles.open = false;
                return;
            }
            match self.guide.step {
                Step::Review => self.guide.step = Step::Suggestions,
                Step::Suggestions => self.guide.step = Step::Space,
                Step::Space => self.guide_up(),
            }
        }
    }

    fn guide_up(&mut self) {
        if let Some(parent) = self
            .vm
            .store()
            .and_then(|s| s.get(self.nav_dir))
            .map(|n| n.parent)
            .filter(|p| p.is_some())
        {
            self.navigate_to_dir(parent, false);
        }
    }

    fn guide_header(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let l = self.settings.lang;
        let side = self.guide_side_page();
        egui::Panel::top("guide-header")
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg_panel)
                    .inner_margin(egui::Margin::symmetric(20, 10))
                    .stroke(Stroke::new(1., pal.border)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.set_min_height(29.);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(22.), Sense::hover());
                    paint_icon(ui.painter(), r, Icon::FolderOpen, pal.accent);
                    ui.label(RichText::new("DirectorySize").strong().size(17.));
                    ui.add_space(12.);
                    if side {
                        if ui.button(l.text("← Zurück", "← Back")).clicked() {
                            self.main_view = self.prev_view;
                        }
                    } else if self.vm.is_busy() {
                        if ui
                            .button(if self.vm.scan_paused() {
                                l.strings().resume
                            } else {
                                l.strings().pause
                            })
                            .clicked()
                        {
                            self.vm.set_scan_paused(!self.vm.scan_paused());
                        }
                        if ui.button(l.strings().stop).clicked() {
                            self.vm.cancel_active_job();
                        }
                    } else if self.vm.store().is_some() {
                        if ui
                            .button(l.text("Ordner wählen …", "Choose folder…"))
                            .clicked()
                        {
                            if let Some(dir) = pick_folder_dialog(None) {
                                self.start_scan(dir);
                            }
                        }
                        if !platform::MAC_APP_STORE {
                            self.show_places_menu(ui);
                        }
                        ui.menu_button(l.text("Ausnahmen","Exclusions"), |ui|{
                            ui.set_max_width(450.);
                            if ui.button(l.text("Scan-Ausschlüsse bearbeiten …","Edit scan exclusions…")).clicked(){
                                self.open_excludes_page();
                                ui.close();
                            }
                            ui.weak(l.text("Rechtsklick auf einen Eintrag blendet ihn aus und nimmt ihn aus den Vorschlägen.","Right-click an item to hide it and exclude it from suggestions."));
                            let mut restore=None;
                            ScrollArea::vertical().max_height(240.).show(ui,|ui|{
                                for (i,p) in self.settings.cleanup_ignored.iter().enumerate(){
                                    ui.horizontal_wrapped(|ui|{
                                        if ui.button(l.text("Einblenden","Show")).clicked(){restore=Some(i);}
                                        ui.label(p.display().to_string());
                                    });
                                }
                            });
                            if let Some(i)=restore{
                                self.settings.cleanup_ignored.remove(i);
                                self.save_settings();ui.close();
                            }
                        });
                        if icon_only_button(
                            ui,
                            Icon::Refresh,
                            pal.text_secondary,
                            pal,
                            true,
                            l.text("Erneut scannen", "Rescan"),
                        )
                        .clicked()
                        {
                            if let Some(root) = self.vm.store().map(|s| s.root_path().to_owned()) {
                                self.start_scan_with(root, false);
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_only_button(
                            ui,
                            Icon::Settings,
                            pal.text_primary,
                            pal,
                            !self.vm.is_busy(),
                            l.text("Einstellungen", "Settings"),
                        )
                        .clicked()
                        {
                            self.toggle_side_view(MainView::Settings);
                        }
                        if ui
                            .add_enabled(
                                !self.vm.is_busy(),
                                egui::Button::new(l.text("Expertenmodus", "Expert mode"))
                                    .min_size(egui::vec2(118., 28.)),
                            )
                            .clicked()
                        {
                            self.enter_expert(false);
                        }
                    });
                });
            });
    }

    pub(super) fn show_guide(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let lang = self.settings.lang;
        self.guide_header(ui);
        self.show_status_bar(ui);
        self.show_receipt(ui);
        if self.guide_side_page() {
            self.show_right_main_panel(ui);
            return;
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(pal.bg_base).inner_margin(egui::Margin::symmetric(26,12))).show(ui,|ui|{
            if self.vm.is_busy(){
                ui.add_space(60.);
                ui.vertical_centered(|ui|{
                    ui.label(RichText::new(lang.text("Speicher wird analysiert","Analyzing disk usage")).font(theme::title_font(26.)));
                    ui.label(&self.path_input);
                    ui.add_space(16.);
                    if let Some((p,_))=self.vm.active_scan_progress(){
                        ui.add(egui::ProgressBar::new(p.progress_ratio()).desired_width(ui.available_width().min(500.)).corner_radius(0).fill(pal.accent));
                        ui.label(format!("{} {} · {}",format_int_locale(p.files.load(Ordering::Relaxed),lang),lang.text("Dateien","files"),self.fmt_size(p.allocated_bytes.load(Ordering::Relaxed))));
                    }else{ui.spinner();}
                });
                return;
            }
            let Some(store)=self.vm.store()else{self.show_welcome(ui);return;};
            let key=(store.root_path().to_owned(),store.generation());
            if self.guide.scope.as_ref()!=Some(&key) || !scope::current(&self.guide.area,&self.settings){
                self.guide=Guide{scope:Some(key),area:scope::build(store,&self.settings),..Default::default()};
                self.cleanup_cache=None;
            }
            if self.guide.area.blocked_root{
                ui.add_space(38.);
                ui.label(RichText::new(lang.text("Dieser Bereich ist ausgenommen","This location is excluded")).font(theme::title_font(26.)));
                ui.label(store.root_path().display().to_string());
                ui.add_space(10.);
                let reason=if let Some(kind)=dirsize_core::explain::managed_folder(store.root_path()){
                    kind.warning(lang==Lang::De)
                }else{lang.text("Die einfache Ansicht überspringt geschützte und ausgeschlossene Ordner.","Simple view skips protected and excluded folders.")};
                ui.label(reason);
                ui.add_space(16.);
                ui.horizontal_wrapped(|ui|{
                    if !platform::MAC_APP_STORE && primary(ui,pal,lang.text("Persönlichen Ordner scannen","Scan home folder"),true).clicked(){
                        if let Some(home)=dirsize_core::cleanup::user_home(){self.start_scan(home);}
                    }
                    if ui.button(lang.text("Scan im Expertenmodus anzeigen","View scan in expert mode")).clicked(){self.enter_expert(false);}
                });
                return;
            }
            if !self.guide.area.contains(self.nav_dir){ self.navigate_to_dir(NodeId::ROOT,false); }
            self.ensure_valid_nav_dir();
            if self.guide.profiles.open{
                let Some(store)=self.vm.store()else{return};
                let errors=self.last_scan.as_ref().map_or(0,|s|s.errors);
                let changed=self.guide.profiles.show(ui,store,&self.guide.area,&mut self.settings,errors);
                if changed{self.save_settings();}
                return;
            }
            steps(ui,&mut self.guide.step,lang,pal);
            if self.guide.step!=Step::Review{self.guide.entered_review=None;}
            ui.add_space(12.);
            if self.vm.last_scan_stopped()||self.last_scan.as_ref().is_some_and(|s|s.errors>0){
                ui.colored_label(pal.accent,lang.text("Scan unvollständig · Die Angaben beziehen sich nur auf gelesene Einträge.","Incomplete scan · Only scanned items are included."));
            }
            match self.guide.step{
                Step::Space=>self.guide_overview(ui),
                Step::Suggestions|Step::Review=>self.guide_review(ui),
            }
        });
    }
}
