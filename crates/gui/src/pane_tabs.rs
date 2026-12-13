//! A workspace may have multiple independent locations on either Commander side.
//! Only the active location lives in the existing UI fields.
use super::*;
type Right = (SecondaryPane, ui_transfer::SearchPanel);
#[derive(Default)]
pub(super) struct PaneTabs {
    left: Strip<TabState>,
    right: Strip<Right>,
}
struct Strip<T> {
    slots: Vec<Option<T>>,
    current: usize,
}
impl<T> Default for Strip<T> {
    fn default() -> Self {
        Self {
            slots: vec![None],
            current: 0,
        }
    }
}
enum Edit {
    Switch(usize),
    Close(usize),
    Open(PathBuf),
}
impl<T> Strip<T> {
    fn change(&mut self, old: T, action: Edit, new: Option<T>) -> Option<T> {
        self.slots[self.current] = Some(old);
        match action {
            Edit::Open(_) => {
                self.current = self.slots.len();
                self.slots.push(new);
            }
            Edit::Switch(i) => self.current = i,
            Edit::Close(i) => {
                if self.slots.len() > 1 {
                    self.slots.remove(i);
                    if i < self.current || self.current == self.slots.len() {
                        self.current -= 1;
                    }
                }
            }
        }
        self.slots[self.current].take()
    }
    fn bar(
        &self,
        ui: &mut egui::Ui,
        lang: Lang,
        path: &std::path::Path,
        title: impl Fn(&T) -> PathBuf,
    ) -> Option<Edit> {
        let mut action = None;
        ui.horizontal(|ui| {
            if ui
                .button("+")
                .on_hover_text(lang.text(
                    "Ordner in neuem Panel-Tab öffnen",
                    "Open folder in new pane tab",
                ))
                .clicked()
            {
                action = pick_folder_dialog(Some(path)).map(Edit::Open);
            }
            ScrollArea::horizontal().max_height(26.).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, t) in self.slots.iter().enumerate() {
                        let p = t.as_ref().map(&title).unwrap_or_else(|| path.to_owned());
                        let label = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                        let r = ui
                            .selectable_label(i == self.current, label)
                            .on_hover_text(p.display().to_string());
                        if r.clicked() && i != self.current {
                            action = Some(Edit::Switch(i));
                        }
                        if self.slots.len() > 1
                            && (ui.small_button("×").clicked() || r.middle_clicked())
                        {
                            action = Some(Edit::Close(i));
                        }
                    }
                });
            });
        });
        action
    }
}
impl PaneTabs {
    pub(super) fn invalidate_link_history(&mut self) {
        for tab in self.left.slots.iter_mut().flatten() {
            tab.analysis.links.invalidate();
        }
    }
}

impl DirectorySizeApp {
    pub(super) fn pane_tab_bar(&mut self, ui: &mut egui::Ui, right: bool) -> bool {
        let lang = self.settings.lang;
        let Some(peer) = self.secondary_pane.as_ref() else {
            return false;
        };
        let enabled = !self.vm.is_busy()
            && !peer.vm.is_busy()
            && self.transfer.is_none()
            && self.pending_perm_delete.is_none();
        let change = ui
            .push_id(("pane-tabs", right), |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    if right {
                        self.pane_tabs
                            .right
                            .bar(ui, lang, &peer.current_dir_path(), |t| {
                                t.0.current_dir_path()
                            })
                    } else {
                        self.pane_tabs
                            .left
                            .bar(ui, lang, &self.current_nav_dir_path(), |t| {
                                t.vm.store()
                                    .map(|s| s.full_path(t.nav_dir))
                                    .unwrap_or_else(|| t.path_input.clone().into())
                            })
                    }
                })
                .inner
            })
            .inner;
        let Some(change) = change else { return false };
        let open = if let Edit::Open(p) = &change {
            Some(p.clone())
        } else {
            None
        };
        if right {
            let new = if let Some(path) = open {
                match SecondaryPane::open(path, &self.scan_options(), self.pane_setup()) {
                    Ok(peer) => Some((peer, Default::default())),
                    Err(e) => {
                        self.status_toast = Some((e, true));
                        return false;
                    }
                }
            } else {
                None
            };
            let old = (
                self.secondary_pane.take().unwrap(),
                std::mem::take(&mut self.panels[1]),
            );
            let (peer, search) = self.pane_tabs.right.change(old, change, new).unwrap();
            self.secondary_pane = Some(peer);
            self.panels[1] = search;
        } else {
            if let Some(path) = &open {
                if let Err(e) = platform::require_scan_access(path) {
                    self.status_toast = Some((e, true));
                    return false;
                }
            }
            // Keep the opposite pane and its search results out of the parked left state.
            let mut tabs = std::mem::take(&mut self.pane_tabs);
            let peer = self.secondary_pane.take();
            let search = std::mem::take(&mut self.panels[1]);
            let current = self.park_active_tab();
            if let Some(t) = tabs.left.change(current, change, None) {
                self.restore_tab(t);
            } else if let Some(path) = open {
                self.start_scan_with(path, false);
            }
            self.pane_tabs = tabs;
            self.secondary_pane = peer;
            self.panels[1] = search;
            self.dual_pane = true;
            self.main_view = MainView::Details;
            self.cleanup_cache = None;
            self.basket_sync_key = None;
        }
        self.right_active = right;
        true
    }
}
#[test]
fn closing_or_switching_one_strip_leaves_the_other_alone() {
    let mut left = Strip::default();
    let mut right = Strip::default();
    assert_eq!(left.change(1, Edit::Open("b".into()), Some(2)), Some(2));
    assert_eq!(right.change(3, Edit::Open("c".into()), Some(4)), Some(4));
    assert_eq!(left.change(2, Edit::Switch(0), None), Some(1));
    assert_eq!(right.current, 1);
    assert_eq!(right.change(4, Edit::Close(1), None), Some(3));
    assert_eq!(left.change(1, Edit::Close(0), None), Some(2));
}
