//! "Only from 1 GB": hides small entries in the folder tree and list and says what is hidden.
use super::*;
use dirsize_viewmodel::{LargeRows, Rest};
use std::sync::Arc;

const PRESETS_MIB: [u32; 5] = [100, 500, 1024, 5 * 1024, 10 * 1024];
pub(super) const DEFAULT_MIB: u32 = 1024;
pub(super) const MAX_MIB: u32 = 1024 * 1024;

/// A small entry that stays listed because something jumped to it (Top Files, typed path,
/// back). It stays until the folder or the tree changes, so no row moves under the pointer.
#[derive(Default)]
pub(super) struct MinKeep {
    place: Option<(NodeId, u64)>,
    id: Option<NodeId>,
}

impl DirectorySizeApp {
    /// Smallest size listed in bytes, 0 = everything. The two-pane view compares and copies
    /// folders and therefore always lists everything.
    pub(super) fn min_size(&self) -> u64 {
        if self.dual_pane {
            0
        } else {
            self.limit().bytes()
        }
    }

    pub(super) fn large_rows(&self) -> Arc<LargeRows> {
        self.vm.large_rows(
            self.nav_dir,
            self.size_tree_active(),
            self.min_size(),
            self.min_keep.id,
        )
    }

    /// Keeps the selected entry listed if it is smaller than the limit.
    pub(super) fn sync_min_keep(&mut self, jump: Option<NodeId>) {
        let min = self.min_size();
        let place = Some((self.nav_dir, self.vm.tree_generation()));
        if self.min_keep.place != place {
            self.min_keep = MinKeep { place, id: None };
        }
        let small = |id: &NodeId| {
            self.vm.store().and_then(|s| s.get(*id)).is_some_and(|n| {
                min > match self.vm.size_mode() {
                    SizeMode::Allocated => n.allocated_size,
                    SizeMode::Logical => n.logical_size,
                }
            })
        };
        if let Some(id) = jump.or(self.vm.selected()).filter(small) {
            self.min_keep.id = Some(id);
        }
    }

    pub(super) fn limit(&self) -> Limit {
        Limit {
            on: self.settings.min_size_on,
            mib: self.settings.min_size_mib,
            unit: self.settings.size_unit_style,
            lang: self.settings.lang,
        }
    }

    pub(super) fn set_limit(&mut self, limit: Limit) {
        self.settings.min_size_on = limit.on;
        self.settings.min_size_mib = limit.mib.clamp(1, MAX_MIB);
        // Nothing may stay selected that is no longer listed.
        self.multi_selected.clear();
        self.selection_anchor = None;
        self.min_keep = MinKeep::default();
        let _ = self.vm.dispatch(Command::Select(None));
        self.save_settings();
    }

    pub(super) fn rest_text(&self, rest: Rest) -> String {
        let lang = self.settings.lang;
        format!(
            "{} {} · {}",
            format_int_locale(rest.entries, lang),
            match (lang, rest.entries) {
                (Lang::De, 1) => "kleinerer",
                (Lang::De, _) => "kleinere",
                (Lang::En, _) => "smaller",
            },
            self.fmt_size(rest.bytes)
        )
    }

    /// Line below the list: how much the limit hides in the open folder.
    pub(super) fn show_hidden_rest(&mut self, ui: &mut egui::Ui, rest: Option<Rest>) {
        let Some(rest) = rest else { return };
        let limit = self.limit();
        let pal = self.palette;
        let all = egui::Panel::bottom("min_size_rest")
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 6)))
            .show(ui, |ui| {
                ui.horizontal(|ui| limit.show_rest(ui, pal, rest)).inner
            });
        if let Some(limit) = all.inner {
            self.set_limit(limit);
        }
    }
}

/// The size limit as the user set it, with what its controls need to draw themselves.
#[derive(Clone, Copy)]
pub(super) struct Limit {
    on: bool,
    mib: u32,
    unit: SizeUnitStyle,
    lang: Lang,
}

impl Limit {
    /// Smallest size listed, 0 = everything.
    pub(super) fn bytes(self) -> u64 {
        if self.on {
            u64::from(self.mib) << 20
        } else {
            0
        }
    }

    fn label(self, mib: u32) -> String {
        // "1 GB" instead of "1,0 GB".
        format_size_locale(u64::from(mib) << 20, self.unit, self.lang)
            .replace(",0 ", " ")
            .replace(".0 ", " ")
    }

    /// Switch "From 1 GB". Returns the limit after a click.
    pub(super) fn switch(self, ui: &mut egui::Ui) -> Option<Self> {
        let label = format!("{} {}", self.lang.text("Ab", "From"), self.label(self.mib));
        ui.selectable_label(self.on, label)
            .on_hover_text(self.lang.text(
                "Nur Ordner und Dateien ab dieser Größe zeigen. Der Rest steht als Summe unter der Liste.",
                "Show only folders and files from this size. The rest is summed up below the list.",
            ))
            .clicked()
            .then_some(Self {
                on: !self.on,
                ..self
            })
    }

    /// Arrow next to the switch, opens the choice of sizes.
    pub(super) fn menu(self, ui: &mut egui::Ui, pal: Palette) -> Option<Self> {
        let mut pick = None;
        let arrow = icon_only_button(
            ui,
            Icon::ChevronDown,
            pal.text_secondary,
            pal,
            true,
            self.lang.text("Grenze ändern", "Change limit"),
        );
        egui::Popup::menu(&arrow)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                for mib in PRESETS_MIB {
                    if ui
                        .radio(self.on && self.mib == mib, self.label(mib))
                        .clicked()
                    {
                        pick = Some(mib);
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(self.lang.text("Eigene Grenze", "Other limit"));
                    let mut own = self.mib;
                    let edit = ui.add(
                        egui::DragValue::new(&mut own)
                            .range(1..=MAX_MIB)
                            .speed(10)
                            .update_while_editing(false)
                            .suffix(" MB"),
                    );
                    if edit.changed() {
                        pick = Some(own);
                    }
                });
            });
        pick.map(|mib| Self {
            on: true,
            mib,
            ..self
        })
    }

    /// "12 entries below 1 GB hidden · 3.2 GB [Show all]"
    pub(super) fn show_rest(self, ui: &mut egui::Ui, pal: Palette, rest: Rest) -> Option<Self> {
        let limit = self.label(self.mib);
        let count = format_int_locale(rest.entries, self.lang);
        let sum = format_size_locale(rest.bytes, self.unit, self.lang);
        let text = match (self.lang, rest.entries) {
            (Lang::De, 1) => format!("1 Eintrag unter {limit} ausgeblendet · {sum}"),
            (Lang::De, _) => format!("{count} Einträge unter {limit} ausgeblendet · {sum}"),
            (Lang::En, 1) => format!("1 entry below {limit} hidden · {sum}"),
            (Lang::En, _) => format!("{count} entries below {limit} hidden · {sum}"),
        };
        ui.label(RichText::new(text).color(pal.text_secondary));
        ui.button(self.lang.text("Alle zeigen", "Show all"))
            .clicked()
            .then_some(Self { on: false, ..self })
    }
}
