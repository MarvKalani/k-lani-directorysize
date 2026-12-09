use super::*;

impl DirectorySizeApp {
    pub(super) fn save_settings(&mut self) {
        if let Err(e) = self.settings.save() {
            self.status_toast = Some((e, true));
        }
    }

    /// Zoom der ganzen Oberfläche setzen, anzeigen und speichern.
    pub(super) fn set_ui_zoom(&mut self, ctx: &egui::Context, z: u16) {
        let z = zoom::clamp(z);
        self.settings.ui_zoom = z;
        ctx.set_zoom_factor(zoom::factor(z));
        self.status_toast = Some((
            format!("{}: {z} %", self.settings.lang.strings().zoom_label),
            false,
        ));
        self.save_settings();
    }

    pub(super) fn fmt_size(&self, bytes: u64) -> String {
        format_size_locale(bytes, self.settings.size_unit_style, self.settings.lang)
    }

    pub(super) fn scan_options(&self) -> ScanOptions {
        ScanOptions {
            one_file_system: self.settings.one_file_system,
            skip_pseudo_fs: self.settings.skip_pseudo_fs,
            threads: self.settings.threads,
            backend: self.settings.backend,
            estimated_nodes: 32_768,
            exclude: std::sync::Arc::new(dirsize_core::exclude::ExcludeSet::new(
                &self.settings.scan_excludes,
            )),
        }
    }

    /// While a scan is still running the tree is a partial copy: file operations wait until
    /// it is done (the next copy would otherwise bring removed entries back).
    pub(super) fn block_while_live_scan(&mut self) -> bool {
        if self.vm.is_live_partial() {
            let tr = self.settings.lang.strings();
            self.status_toast = Some((tr.live_partial_hint.to_string(), true));
            return true;
        }
        false
    }

    pub(super) fn start_scan(&mut self, path: PathBuf) {
        self.start_scan_with(path, true);
    }

    /// `record = false` für Zurück/Vor selbst (sonst würde der Schritt den Verlauf überschreiben).
    pub(super) fn start_scan_with(&mut self, path: PathBuf, record: bool) {
        if let Err(error) = platform::require_scan_access(&path) {
            self.status_toast = Some((error, true));
            return;
        }
        self.analysis = Default::default();
        let options = self.scan_options();
        self.analysis.scan_excludes =
            dirsize_analysis::history::scan_scope(&options, &self.settings.scan_excludes);
        self.last_scan = None;
        if record {
            if let Some(cur) = self.current_location() {
                self.history.visit(cur, &NavPoint::at(&path, path.clone()));
            }
            self.pending_nav = None;
        }
        self.path_input = path.to_string_lossy().into_owned();
        self.status_toast = None;
        self.nav_dir = NodeId::ROOT;
        if matches!(self.main_view, MainView::Settings | MainView::Excludes) {
            self.main_view = MainView::Details;
        }

        let is_mountpoint = self
            .mounts
            .iter()
            .any(|m| m.label != "Home" && m.path == path);
        let expected_bytes = if is_mountpoint {
            filesystem_used_bytes(&path)
        } else {
            None
        };

        self.vm.start_scan_async(path, options, expected_bytes);
    }

    /// Navigiert den rechten Bereich auf einen Ordner `dir_id` und klappt dessen Pfad links auf.
    pub(super) fn navigate_to_dir(&mut self, dir_id: NodeId, push_history: bool) {
        let valid_dir = self
            .vm
            .store()
            .and_then(|s| s.get(dir_id))
            .map(|n| n.is_dir() && !n.is_deleted())
            .unwrap_or(false);
        if !valid_dir {
            return;
        }
        if push_history && self.nav_dir != dir_id {
            if let (Some(from), Some(to)) = (
                self.current_location(),
                self.vm.store().map(|s| NavPoint {
                    view: from_view(self.main_view),
                    ..NavPoint::at(s.root_path(), s.full_path(dir_id))
                }),
            ) {
                self.history.visit(from, &to);
            }
        }
        let came_from = self
            .vm
            .store()
            .and_then(|s| child_on_path(s, dir_id, self.nav_dir));
        self.nav_dir = dir_id;
        self.nav_dir_path = self.vm.store().map(|s| s.full_path(dir_id));
        let _ = self.vm.dispatch(Command::RevealNode(dir_id));
        // Nach oben (auch per Zurück oder Pfadleiste): der Ordner, aus dem man kam, wird
        // ausgewählt und in den sichtbaren Bereich gerollt, wo immer er jetzt in der Liste steht.
        if let Some(child) = came_from {
            self.select_single(child);
            self.kbd_scroll = true;
        }
        if matches!(self.main_view, MainView::Settings | MainView::Excludes) {
            self.main_view = MainView::Details;
        }
    }

    /// Enter im Pfadfeld: Ordner im aktuellen Scan direkt öffnen, sonst neu einlesen.
    pub(super) fn open_typed_path(&mut self) {
        let raw = self.path_input.trim();
        let p = path_complete::expand_home(raw);
        let p = if p.is_relative() {
            self.current_location().map(|l| l.dir.join(&p)).unwrap_or(p)
        } else {
            p
        };
        self.open_path(p);
    }

    /// Ordner öffnen: im aktuellen Scan direkt hinspringen, sonst neu einlesen.
    /// Eine Datei öffnet ihren Ordner und wählt sie aus.
    pub(super) fn open_path(&mut self, p: PathBuf) {
        if !p.is_dir() {
            if let Some(parent) = p.parent().filter(|_| p.exists()).map(|x| x.to_path_buf()) {
                self.open_path(parent);
                if let Some(id) = self.vm.store().and_then(|s| s.find_node_by_path(&p)) {
                    let _ = self.vm.dispatch(Command::RevealNode(id));
                    let _ = self.vm.dispatch(Command::Select(Some(id)));
                }
                return;
            }
        }
        let in_tree = self.vm.store().and_then(|s| {
            s.find_node_by_path(&p).filter(|&id| {
                id != NodeId::ROOT && s.get(id).is_some_and(|n| n.is_dir() && !n.is_deleted())
            })
        });
        match in_tree {
            Some(id) if !self.vm.is_busy() => {
                self.navigate_to_dir(id, true);
                self.main_view = MainView::Details;
            }
            _ => self.start_scan(p),
        }
    }

    pub(super) fn fresh_vm(&self) -> ViewModel {
        let mut vm = ViewModel::default();
        vm.set_live_scan(true);
        let _ = vm.dispatch(Command::SetSizeMode(self.settings.percent_mode));
        let _ = vm.dispatch(
            self.settings
                .default_sort
                .command(self.settings.percent_mode),
        );
        let _ = vm.dispatch(Command::SetShowHidden(self.vm.show_hidden()));
        vm
    }

    pub(super) fn park_active_tab(&mut self) -> TabState {
        let vm = self.fresh_vm();
        let state = TabState {
            analysis: std::mem::take(&mut self.analysis),
            scan_info: self.last_scan.take(),
            vm: std::mem::replace(&mut self.vm, vm),
            nav_dir: std::mem::replace(&mut self.nav_dir, NodeId::ROOT),
            history: std::mem::take(&mut self.history),
            path_input: std::mem::take(&mut self.path_input),
            pending_nav: self.pending_nav.take(),
        };
        self.multi_selected.clear();
        self.selection_anchor = None;
        self.lists_cache = ListsCache::default();
        self.nav_dir_path = None;
        state
    }

    pub(super) fn restore_tab(&mut self, t: TabState) {
        self.analysis = t.analysis;
        self.last_scan = t.scan_info;
        self.vm = t.vm;
        self.history = t.history;
        self.path_input = t.path_input;
        self.pending_nav = t.pending_nav;
        self.multi_selected.clear();
        self.selection_anchor = None;
        self.lists_cache = ListsCache::default();
        self.nav_dir = NodeId::ROOT;
        self.nav_dir_path = None;
        if self.vm.store().is_some() {
            self.navigate_to_dir(t.nav_dir, false);
        }
    }

    /// Neuer Tab rechts vom aktuellen, mit `path` als Scan-Wurzel (wie "In neuem Tab öffnen").
    pub(super) fn new_tab(&mut self, path: PathBuf) {
        let parked = self.park_active_tab();
        self.tabs[self.active_tab] = Some(parked);
        self.active_tab += 1;
        self.tabs.insert(self.active_tab, None);
        self.main_view = MainView::Details;
        self.start_scan_with(path, false);
    }

    pub(super) fn switch_tab(&mut self, idx: usize) {
        if idx == self.active_tab || idx >= self.tabs.len() {
            return;
        }
        let Some(target) = self.tabs[idx].take() else {
            return;
        };
        let parked = self.park_active_tab();
        self.tabs[self.active_tab] = Some(parked);
        self.active_tab = idx;
        self.restore_tab(target);
    }

    pub(super) fn close_tab(&mut self, idx: usize) {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return;
        }
        if idx == self.active_tab {
            if self.vm.is_busy() {
                self.vm.cancel_active_job();
            }
            let next = if idx + 1 < self.tabs.len() {
                idx + 1
            } else {
                idx - 1
            };
            let Some(target) = self.tabs[next].take() else {
                return;
            };
            let _closed = self.park_active_tab();
            self.restore_tab(target);
            self.tabs.remove(idx);
            self.active_tab = if next > idx { next - 1 } else { next };
            self.tabs[self.active_tab] = None;
        } else {
            self.tabs.remove(idx);
            if idx < self.active_tab {
                self.active_tab -= 1;
            }
        }
    }

    pub(super) fn tab_title(&self, idx: usize) -> String {
        let path = if idx == self.active_tab {
            self.current_location().map(|l| l.dir)
        } else {
            self.tabs[idx].as_ref().map(|t| {
                t.vm.store()
                    .map(|s| s.full_path(t.nav_dir))
                    .unwrap_or_else(|| PathBuf::from(t.path_input.trim()))
            })
        };
        let path = path.unwrap_or_else(|| PathBuf::from(self.path_input.trim()));
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned())
    }

    /// Tab-Leiste: nur sichtbar, wenn mehr als ein Tab offen ist.
    pub(super) fn show_tab_bar(&mut self, ui: &mut egui::Ui) {
        if self.tabs.len() <= 1 {
            return;
        }
        let pal = self.palette;
        let tr = self.settings.lang.strings();
        let mut switch_to = None;
        let mut close = None;
        let mut add = false;
        ui.horizontal_wrapped(|ui| {
            for i in 0..self.tabs.len() {
                let active = i == self.active_tab;
                let title = self.tab_title(i);
                let resp = ui
                    .selectable_label(active, RichText::new(&title).size(12.5))
                    .on_hover_text(tr.tab_tip);
                if resp.clicked() {
                    switch_to = Some(i);
                }
                if resp.middle_clicked() {
                    close = Some(i);
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("x").size(11.0).color(pal.text_muted))
                            .frame(false),
                    )
                    .on_hover_text(tr.tab_close_tip)
                    .clicked()
                {
                    close = Some(i);
                }
                ui.add_space(6.0);
            }
            if ui.small_button("+").on_hover_text(tr.tab_new_tip).clicked() {
                add = true;
            }
        });
        ui.add_space(2.0);
        if let Some(i) = close {
            self.close_tab(i);
        } else if let Some(i) = switch_to {
            self.switch_tab(i);
        } else if add {
            if let Some(dir) = self.current_location().map(|l| l.dir) {
                self.new_tab(dir);
            }
        }
    }

    /// Wo man gerade ist: Ordner, Ansicht, Auswahl samt Zeile und Scrollposition.
    pub(super) fn current_location(&self) -> Option<NavPoint> {
        let s = self.vm.store()?;
        let mut p = NavPoint::at(s.root_path(), s.full_path(self.nav_dir));
        p.view = from_view(self.main_view);
        let (sel, list, scroll): (Option<NodeId>, Vec<NodeId>, f32) = match p.view {
            MainView::TopFiles => (self.top_sel, self.visible_top_files(), self.top_scroll),
            MainView::Details => (
                self.vm.selected(),
                self.details_rows().iter().map(|r| r.id).collect(),
                self.details_scroll.0,
            ),
            _ => (None, Vec::new(), 0.0),
        };
        p.scroll = scroll;
        if let Some(i) = sel.and_then(|id| list.iter().position(|&x| x == id)) {
            p.row = i;
            p.selected = Some(s.full_path(list[i]));
        }
        Some(p)
    }

    /// Klick auf eine Top-Datei: ihren Ordner in den Details öffnen, die Datei auswählen und
    /// mittig zeigen. Zurück führt wieder zu den Top-Dateien an dieselbe Stelle.
    pub(super) fn reveal_from_top_files(&mut self, fid: NodeId) {
        self.top_sel = Some(fid);
        let from = self.current_location();
        let Some(parent) = self
            .vm
            .store()
            .and_then(|s| s.get(fid))
            .map(|n| n.parent)
            .filter(|p| p.is_some())
        else {
            return;
        };
        self.navigate_to_dir(parent, false);
        self.main_view = MainView::Details;
        // Ein Filter der Detailliste würde die Datei verstecken.
        if !self.vm.children_rows(parent).iter().any(|r| r.id == fid)
            && !self.filter_input.is_empty()
        {
            self.filter_input.clear();
            let _ = self.vm.dispatch(Command::SetFilter(String::new()));
        }
        self.select_single(fid);
        self.kbd_scroll = false;
        self.center_selected = true;
        if let (Some(from), Some(to)) = (from, self.current_location()) {
            self.history.visit(from, &to);
        }
    }

    /// Die Top-Dateien, wie sie gerade angezeigt werden (ohne gelöschte).
    pub(super) fn visible_top_files(&self) -> Vec<NodeId> {
        let Some(s) = self.vm.store() else {
            return Vec::new();
        };
        self.lists_cache
            .top_files
            .iter()
            .copied()
            .filter(|&id| s.get(id).is_some_and(|n| !n.is_deleted()))
            .collect()
    }

    /// Zurück (`forward = false`) bzw. Vor im linken Panel; liegt das Ziel außerhalb
    /// des aktuellen Scans (z. B. nach einem Laufwerkswechsel), wird es neu eingelesen.
    pub(super) fn history_step(&mut self, forward: bool) {
        if self.vm.is_busy() {
            return;
        }
        let Some(cur) = self.current_location() else {
            return;
        };
        let target = if forward {
            self.history.forward(cur, NavPoint::still_there)
        } else {
            self.history.back(cur, NavPoint::still_there)
        };
        let Some(target) = target else {
            return;
        };
        let in_tree = self.vm.store().and_then(|s| {
            s.find_node_by_path(&target.dir)
                .filter(|&id| s.get(id).is_some_and(|n| n.is_dir() && !n.is_deleted()))
        });
        match in_tree {
            Some(id) => {
                self.navigate_to_dir(id, false);
                self.main_view = target.view;
                self.kbd_scroll = false;
                self.center_selected = false;
                // Nur die Listen merken sich Auswahl und Scrollposition.
                self.view_restore = matches!(target.view, MainView::Details | MainView::TopFiles)
                    .then(|| ViewRestore {
                        view: target.view,
                        selected: target.selected.clone(),
                        row: target.row,
                        scroll: target.scroll,
                    });
            }
            None => {
                // Frühere Wurzel neu einlesen und danach in den Ordner von damals springen.
                self.start_scan_with(target.scan_root(), false);
                self.pending_nav = Some(target.dir);
            }
        }
    }

    /// Zurück/Vor für das Panel unter der Maus bzw. das aktive Panel.
    pub(super) fn history_step_in(&mut self, right: bool, forward: bool) {
        if right {
            let opts = self.scan_options();
            let setup = self.pane_setup();
            if let Some(sp) = self.secondary_pane.as_mut() {
                if let Err(e) = sp.history_step(forward, &opts, setup) {
                    self.status_toast = Some((e, true));
                }
            }
        } else {
            self.history_step(forward);
        }
    }

    pub(super) fn navigate_up(&mut self) {
        if self.nav_dir == NodeId::ROOT {
            return;
        }
        if let Some(parent) = self
            .vm
            .store()
            .and_then(|s| s.get(self.nav_dir))
            .map(|n| n.parent)
        {
            if parent.is_some() {
                self.navigate_to_dir(parent, true);
            }
        }
    }

    pub(super) fn ensure_valid_nav_dir(&mut self) {
        let valid = self
            .vm
            .store()
            .and_then(|s| s.get(self.nav_dir))
            .map(|n| n.is_dir() && !n.is_deleted())
            .unwrap_or(false);
        if valid {
            if let Some(store) = self.vm.store() {
                self.nav_dir_path = Some(store.full_path(self.nav_dir));
            }
        } else {
            let mut restored = NodeId::ROOT;
            if let (Some(store), Some(mut p)) = (self.vm.store(), self.nav_dir_path.clone()) {
                loop {
                    if let Some(nid) = store.find_node_by_path(&p) {
                        if store
                            .get(nid)
                            .map(|n| n.is_dir() && !n.is_deleted())
                            .unwrap_or(false)
                        {
                            restored = nid;
                            break;
                        }
                    }
                    let Some(par) = p.parent() else {
                        break;
                    };
                    p = par.to_path_buf();
                }
            }
            self.nav_dir = restored;
            self.nav_dir_path = self.vm.store().map(|s| s.full_path(restored));
        }
        if let Some(store) = self.vm.store() {
            self.multi_selected
                .retain(|&id| store.get(id).map(|n| !n.is_deleted()).unwrap_or(false));
            if let Some(a) = self.selection_anchor {
                if store.get(a).map(|n| n.is_deleted()).unwrap_or(true) {
                    self.selection_anchor = None;
                }
            }
        } else {
            self.multi_selected.clear();
            self.selection_anchor = None;
        }
    }

    pub(super) fn select_single(&mut self, id: NodeId) {
        self.multi_selected.clear();
        self.multi_selected.insert(id);
        self.selection_anchor = Some(id);
        let _ = self.vm.dispatch(Command::Select(Some(id)));
    }

    pub(super) fn toggle_multi_select(&mut self, id: NodeId) {
        if id == NodeId::ROOT {
            return;
        }
        if !self.multi_selected.remove(&id) {
            self.multi_selected.insert(id);
        }
        self.selection_anchor = Some(id);
        let _ = self.vm.dispatch(Command::Select(Some(id)));
    }

    pub(super) fn select_range_in_list(
        &mut self,
        ordered: &[NodeId],
        target_id: NodeId,
        keep_existing: bool,
    ) {
        let Some(end_idx) = ordered.iter().position(|&x| x == target_id) else {
            self.select_single(target_id);
            return;
        };
        let start_idx = self
            .selection_anchor
            .or_else(|| self.vm.selected())
            .and_then(|a| ordered.iter().position(|&x| x == a))
            .unwrap_or(end_idx);
        if !keep_existing {
            self.multi_selected.clear();
        }
        let (lo, hi) = if start_idx <= end_idx {
            (start_idx, end_idx)
        } else {
            (end_idx, start_idx)
        };
        for &nid in &ordered[lo..=hi] {
            if nid != NodeId::ROOT {
                self.multi_selected.insert(nid);
            }
        }
        if self.selection_anchor.is_none() {
            self.selection_anchor = Some(ordered[start_idx]);
        }
        let _ = self.vm.dispatch(Command::Select(Some(target_id)));
    }

    /// Liefert alle aktuell ausgewählten, deduplizierten Knoten (ohne `ROOT` & ohne Kindknoten markierter Eltern).
    pub(super) fn selected_action_nodes(&self) -> Vec<NodeId> {
        let Some(store) = self.vm.store() else {
            return Vec::new();
        };
        if !self.multi_selected.is_empty() {
            let raw: Vec<NodeId> = self.multi_selected.iter().copied().collect();
            let mut deduped = store.dedup_selection(&raw);
            deduped.sort_unstable();
            if !deduped.is_empty() {
                return deduped;
            }
        }
        let single = self.active_action_node();
        if single != NodeId::ROOT {
            vec![single]
        } else {
            Vec::new()
        }
    }

    /// Aktiver Knoten für Kontext-Aktionen (selektierte Zeile rechts, sonst `nav_dir`).
    pub(super) fn active_action_node(&self) -> NodeId {
        if let Some(sel) = self.vm.selected() {
            if self
                .vm
                .store()
                .and_then(|s| s.get(sel))
                .map(|n| !n.is_deleted())
                .unwrap_or(false)
            {
                return sel;
            }
        }
        self.nav_dir
    }

    pub(super) fn trigger_subtree_refresh(&mut self, id: NodeId) {
        let target_dir = {
            let Some(store) = self.vm.store() else { return };
            let Some(node) = store.get(id) else { return };
            if node.is_dir() {
                id
            } else if node.parent.is_some() {
                node.parent
            } else {
                NodeId::ROOT
            }
        };

        if let Err(e) = self
            .vm
            .start_refresh_subtree_async(target_dir, self.scan_options())
        {
            self.status_toast = Some((format!("Refresh: {e}"), true));
        }
    }

    pub(super) fn trigger_trash(&mut self, id: NodeId) {
        self.trigger_trash_nodes(vec![id]);
    }

    pub(super) fn trigger_trash_nodes(&mut self, ids: Vec<NodeId>) {
        if self.block_while_live_scan() {
            return;
        }
        let tr = self.settings.lang.strings();
        let deduped = match self.vm.store() {
            Some(store) => store.dedup_selection(&ids),
            None => Vec::new(),
        };
        if deduped.is_empty() {
            self.status_toast = Some((tr.err_root_delete.into(), true));
            return;
        }
        let mut ok_count = 0usize;
        let mut total_freed = 0u64;
        let mut total_removed = 0u32;
        let mut total_os = Duration::ZERO;
        let mut total_tree = Duration::ZERO;
        let mut last_err = None;

        for id in deduped {
            match self.vm.dispatch(Command::DeleteNode {
                id,
                mode: DeleteMode::Trash,
            }) {
                Ok(CommandOutcome::Deleted {
                    delta,
                    os_elapsed,
                    tree_elapsed,
                    ..
                }) => {
                    ok_count += 1;
                    total_freed = total_freed.saturating_add(delta.freed_allocated);
                    total_removed = total_removed.saturating_add(delta.removed_nodes);
                    total_os += os_elapsed;
                    total_tree += tree_elapsed;
                }
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
        }

        self.multi_selected.clear();
        self.ensure_valid_nav_dir();
        self.mount_refresh.request();
        self.log_dirty = true;
        self.refresh_secondary_if_open();

        if ok_count > 0 {
            let freed = self.fmt_size(total_freed);
            let size_label = if platform::MAC_APP_STORE {
                String::new()
            } else {
                format!(" {}", tr.toast_freed)
            };
            let prefix = if ok_count > 1 {
                format!("{} ({ok_count}×)", tr.toast_trashed)
            } else {
                tr.toast_trashed.to_string()
            };
            let mut msg = format!(
                "{prefix}: {freed}{size_label} ({total_removed} {}) • OS {:.1} ms, {} {:.1} µs",
                tr.toast_entries,
                total_os.as_secs_f64() * 1000.0,
                tr.toast_tree_delta,
                total_tree.as_secs_f64() * 1_000_000.0,
            );
            if let Some(e) = last_err {
                msg.push_str(&format!(" • {e}"));
            }
            self.status_toast = Some((msg, false));
        } else if let Some(e) = last_err {
            self.status_toast = Some((e, true));
        }
    }

    pub(super) fn ask_permanent_delete(&mut self, id: NodeId) {
        self.ask_permanent_delete_nodes(vec![id]);
    }

    pub(super) fn ask_permanent_delete_nodes(&mut self, ids: Vec<NodeId>) {
        let tr = self.settings.lang.strings();
        let Some(store) = self.vm.store() else { return };
        let mut deduped = store.dedup_selection(&ids);
        if deduped.is_empty() {
            self.status_toast = Some((tr.err_root_delete.into(), true));
            return;
        }
        // Größte zuerst: die Vorschau zeigt dann, was am meisten Platz bringt.
        deduped.sort_by_key(|&id| std::cmp::Reverse(store.get(id).map_or(0, |n| n.allocated_size)));
        let total_bytes: u64 = deduped
            .iter()
            .filter_map(|&id| store.get(id).map(|n| n.allocated_size))
            .sum();
        let total_size_label = self.fmt_size(total_bytes);
        let headline = if deduped.len() == 1 {
            let id = deduped[0];
            let kind = if store.get(id).map(|n| n.is_dir()).unwrap_or(false) {
                tr.kind_dir
            } else {
                tr.kind_file
            };
            format!("{kind} „{}“ ({total_size_label})", store.name_lossy(id))
        } else {
            format!(
                "{} {} ({total_size_label})",
                deduped.len(),
                tr.toast_entries
            )
        };
        let paths: Vec<PathBuf> = deduped.iter().map(|&id| store.full_path(id)).collect();
        let warnings = ui_cleanup::delete_warnings(store, &deduped, &self.settings);
        self.pending_perm_delete = Some(PendingPermanentDelete {
            paths,
            right: false,
            headline,
            total_size_label,
            warnings,
        });
    }

    /// Shift+Entf im rechten Panel: gleiche Rückfrage wie links, Knoten aus `sp.vm`.
    pub(super) fn ask_permanent_delete_right(&mut self, ids: Vec<NodeId>) {
        let tr = self.settings.lang.strings();
        let Some(store) = self.secondary_pane.as_ref().and_then(|sp| sp.vm.store()) else {
            return;
        };
        let deduped: Vec<NodeId> = store
            .dedup_selection(&ids)
            .into_iter()
            .filter(|&id| id != NodeId::ROOT)
            .collect();
        if deduped.is_empty() {
            self.status_toast = Some((tr.err_root_delete.into(), true));
            return;
        }
        let total_bytes: u64 = deduped
            .iter()
            .filter_map(|&id| store.get(id).map(|n| n.allocated_size))
            .sum();
        let total_size_label = format_size_locale(
            total_bytes,
            self.settings.size_unit_style,
            self.settings.lang,
        );
        let headline = if deduped.len() == 1 {
            let id = deduped[0];
            let kind = if store.get(id).map(|n| n.is_dir()).unwrap_or(false) {
                tr.kind_dir
            } else {
                tr.kind_file
            };
            format!("{kind} „{}“ ({total_size_label})", store.name_lossy(id))
        } else {
            format!(
                "{} {} ({total_size_label})",
                deduped.len(),
                tr.toast_entries
            )
        };
        let paths: Vec<PathBuf> = deduped.iter().map(|&id| store.full_path(id)).collect();
        let warnings = ui_cleanup::delete_warnings(store, &deduped, &self.settings);
        self.pending_perm_delete = Some(PendingPermanentDelete {
            paths,
            right: true,
            headline,
            total_size_label,
            warnings,
        });
    }

    pub(super) fn confirm_permanent_delete_right(&mut self, ids: Vec<NodeId>) {
        let tr = self.settings.lang.strings();
        let opts = self.scan_options();
        let lang = self.settings.lang;
        let unit_style = self.settings.size_unit_style;
        let Some(sp) = self.secondary_pane.as_mut() else {
            return;
        };
        let src_dir = sp.current_dir_path();
        let anchor = sp.cursor_anchor();
        let (mut ok, mut freed, mut last_err) = (0usize, 0u64, None);
        for id in ids {
            match sp.vm.dispatch(Command::DeleteNode {
                id,
                mode: DeleteMode::Permanent,
            }) {
                Ok(CommandOutcome::Deleted { delta, .. }) => {
                    ok += 1;
                    freed = freed.saturating_add(delta.freed_allocated);
                }
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
        }
        sp.marked.clear();
        sp.refresh_current(&opts);
        sp.restore_cursor(anchor);
        self.refresh_main_for_paths(&[src_dir]);
        self.mount_refresh.request();
        self.log_dirty = true;
        if ok > 0 && last_err.is_none() {
            self.deletion_celebration = Some((std::time::Instant::now(), ok));
        }
        self.status_toast = Some(if ok > 0 {
            let mut msg = format!(
                "{} ({ok}×): {} {}",
                tr.toast_deleted,
                format_size_locale(freed, unit_style, lang),
                tr.toast_freed
            );
            if let Some(e) = &last_err {
                msg.push_str(&format!(" • {e}"));
            }
            (msg, false)
        } else {
            (last_err.unwrap_or_default(), true)
        });
    }

    pub(super) fn confirm_permanent_delete(&mut self) {
        if self.block_while_live_scan() {
            return;
        }
        let tr = self.settings.lang.strings();
        let Some(pending) = self.pending_perm_delete.take() else {
            return;
        };
        let store = if pending.right {
            self.secondary_pane.as_ref().and_then(|sp| sp.vm.store())
        } else {
            self.vm.store()
        };
        let Some(ids) = store.and_then(|s| {
            pending
                .paths
                .iter()
                .map(|p| s.find_node_by_path(p).filter(|id| *id != NodeId::ROOT))
                .collect::<Option<Vec<_>>>()
        }) else {
            self.status_toast = Some((
                self.settings
                    .lang
                    .text(
                        "Auswahl hat sich geändert. Bitte erneut prüfen.",
                        "Selection changed. Please review it again.",
                    )
                    .into(),
                true,
            ));
            return;
        };
        if pending.right {
            self.confirm_permanent_delete_right(ids);
            return;
        }
        let started = std::time::Instant::now();
        let mut ok_count = 0usize;
        let mut total_freed = 0u64;
        let mut total_removed = 0u32;
        let mut total_os = Duration::ZERO;
        let mut total_tree = Duration::ZERO;
        let mut last_err = None;

        for id in ids {
            match self.vm.dispatch(Command::DeleteNode {
                id,
                mode: DeleteMode::Permanent,
            }) {
                Ok(CommandOutcome::Deleted {
                    delta,
                    os_elapsed,
                    tree_elapsed,
                    ..
                }) => {
                    ok_count += 1;
                    total_freed = total_freed.saturating_add(delta.freed_allocated);
                    total_removed = total_removed.saturating_add(delta.removed_nodes);
                    total_os += os_elapsed;
                    total_tree += tree_elapsed;
                }
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
        }

        self.multi_selected.clear();
        self.ensure_valid_nav_dir();
        self.mount_refresh.request();
        self.log_dirty = true;
        self.refresh_secondary_if_open();

        if ok_count > 0 && last_err.is_none() {
            self.deletion_celebration = Some((std::time::Instant::now(), ok_count));
        }
        if ok_count > 0 {
            let freed = self.fmt_size(total_freed);
            let prefix = if ok_count > 1 {
                format!("{} ({ok_count}×)", tr.toast_deleted)
            } else {
                tr.toast_deleted.to_string()
            };
            let mut msg = format!(
                "{prefix}: {freed} {} ({total_removed} {}) • OS {:.1} ms, {} {:.1} µs, {} {:.1} ms",
                tr.toast_freed,
                tr.toast_entries,
                total_os.as_secs_f64() * 1000.0,
                tr.toast_tree_delta,
                total_tree.as_secs_f64() * 1_000_000.0,
                tr.drv_total,
                started.elapsed().as_secs_f64() * 1000.0,
            );
            if let Some(e) = last_err {
                msg.push_str(&format!(" • {e}"));
            }
            self.status_toast = Some((msg, false));
        } else if let Some(e) = last_err {
            self.status_toast = Some((e, true));
        }
    }

    pub(super) fn active_move_target(&self) -> Option<&MoveTarget> {
        if self.settings.move_targets.is_empty() {
            return None;
        }
        let idx = self
            .settings
            .active_move_target
            .min(self.settings.move_targets.len() - 1);
        self.settings.move_targets.get(idx)
    }

    pub(super) fn trigger_move(&mut self, id: NodeId, slot_idx: Option<usize>) {
        self.trigger_move_nodes(vec![id], slot_idx);
    }

    pub(super) fn trigger_move_nodes(&mut self, ids: Vec<NodeId>, slot_idx: Option<usize>) {
        if self.block_while_live_scan() {
            return;
        }
        let tr = self.settings.lang.strings();
        let deduped = match self.vm.store() {
            Some(store) => store.dedup_selection(&ids),
            None => Vec::new(),
        };
        if deduped.is_empty() {
            self.status_toast = Some((tr.err_nothing_selected.into(), true));
            return;
        }
        let target = match slot_idx {
            Some(i) => self.settings.move_targets.get(i).cloned(),
            None => self.active_move_target().cloned(),
        };
        let Some(mt) = target else {
            self.status_toast = Some((tr.move_no_target.into(), true));
            return;
        };
        if let Err(error) = platform::require_scan_access(&mt.path) {
            self.status_toast = Some((error, true));
            return;
        }
        if let Some(i) = slot_idx {
            if i < self.settings.move_targets.len() && self.settings.active_move_target != i {
                self.settings.active_move_target = i;
                self.save_settings();
            }
        }

        let mut ok_count = 0usize;
        let mut total_bytes = 0u64;
        let mut total_os = Duration::ZERO;
        let mut total_tree = Duration::ZERO;
        let mut refresh_tid = None;
        let mut last_dest = None;
        let mut last_err = None;

        for id in deduped {
            match self.vm.dispatch(Command::MoveNode {
                id,
                target_dir: mt.path.clone(),
            }) {
                Ok(CommandOutcome::Moved {
                    destination,
                    delta,
                    os_elapsed,
                    tree_elapsed,
                    target_dir_node,
                    ..
                }) => {
                    ok_count += 1;
                    total_bytes = total_bytes.saturating_add(delta.freed_allocated);
                    total_os += os_elapsed;
                    total_tree += tree_elapsed;
                    last_dest = Some(destination);
                    if target_dir_node.is_some() {
                        refresh_tid = target_dir_node;
                    }
                }
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
        }

        self.multi_selected.clear();
        self.ensure_valid_nav_dir();
        self.mount_refresh.request();
        self.log_dirty = true;
        if let Some(tid) = refresh_tid {
            let _ = self
                .vm
                .start_refresh_subtree_async(tid, self.scan_options());
        }

        if ok_count > 0 {
            let sz = self.fmt_size(total_bytes);
            let dst_display = if ok_count == 1 {
                last_dest
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| mt.path.display().to_string())
            } else {
                mt.path.display().to_string()
            };
            let prefix = if ok_count > 1 {
                format!("{} ({ok_count}×)", tr.toast_moved)
            } else {
                tr.toast_moved.to_string()
            };
            let mut msg = format!(
                "{prefix} -> {dst_display} ({sz}) • OS {:.1} ms, {} {:.1} µs",
                total_os.as_secs_f64() * 1000.0,
                tr.toast_tree_delta,
                total_tree.as_secs_f64() * 1_000_000.0,
            );
            if let Some(e) = last_err {
                msg.push_str(&format!(" • {e}"));
            }
            self.status_toast = Some((msg, false));
        } else if let Some(e) = last_err {
            self.status_toast = Some((e, true));
        }
    }

    /// Neueste noch umkehrbare Aktion aus dem Protokoll rückgängig machen (Strg+Z).
    pub(super) fn undo_last_action(&mut self) {
        let entry = ActionLog::read_recent(30)
            .into_iter()
            .find(ActionLogEntry::can_undo);
        match entry {
            Some(e) => self.trigger_undo(e),
            None => {
                self.status_toast = Some((
                    if self.settings.lang == Lang::De {
                        "Nichts zum Rückgängigmachen.".into()
                    } else {
                        "Nothing to undo.".into()
                    },
                    true,
                ))
            }
        }
    }

    pub(super) fn trigger_undo(&mut self, entry: ActionLogEntry) {
        let tr = self.settings.lang.strings();
        match self.vm.dispatch(Command::UndoLogEntry(entry)) {
            Ok(CommandOutcome::Undone {
                restored_path,
                refresh_dirs,
            }) => {
                self.log_dirty = true;
                self.mount_refresh.request();
                let opts = self.scan_options();
                for (i, dir_id) in refresh_dirs.into_iter().enumerate() {
                    if i == 0 {
                        let _ = self.vm.start_refresh_subtree_async(dir_id, opts.clone());
                    } else {
                        let _ = self.vm.dispatch(Command::RefreshSubtree {
                            id: dir_id,
                            options: opts.clone(),
                        });
                    }
                }
                // Wiederhergestellte Datei kann auch im rechten Panel liegen
                self.refresh_secondary_if_open();
                self.status_toast = Some((
                    format!("{}: {}", tr.toast_undone, restored_path.display()),
                    false,
                ));
            }
            Ok(_) => {}
            Err(e) => {
                self.status_toast = Some((e, true));
            }
        }
    }

    pub(super) fn trigger_copy_nodes(&mut self, ids: Vec<NodeId>, slot_idx: Option<usize>) {
        if self.block_while_live_scan() {
            return;
        }
        let tr = self.settings.lang.strings();
        let deduped = match self.vm.store() {
            Some(store) => store.dedup_selection(&ids),
            None => Vec::new(),
        };
        if deduped.is_empty() {
            self.status_toast = Some((tr.err_nothing_selected.into(), true));
            return;
        }
        let target = match slot_idx {
            Some(i) => self.settings.move_targets.get(i).cloned(),
            None => self.active_move_target().cloned(),
        };
        let Some(mt) = target else {
            self.status_toast = Some((tr.move_no_target.into(), true));
            return;
        };
        if let Err(error) = platform::require_scan_access(&mt.path) {
            self.status_toast = Some((error, true));
            return;
        }
        if let Some(i) = slot_idx {
            if i < self.settings.move_targets.len() && self.settings.active_move_target != i {
                self.settings.active_move_target = i;
                self.save_settings();
            }
        }

        let mut ok_count = 0usize;
        let mut total_bytes = 0u64;
        let mut total_os = Duration::ZERO;
        let mut refresh_tid = None;
        let mut last_dest = None;
        let mut last_err = None;

        for id in deduped {
            match self.vm.dispatch(Command::CopyNode {
                id,
                target_dir: mt.path.clone(),
            }) {
                Ok(CommandOutcome::Copied {
                    destination,
                    bytes,
                    os_elapsed,
                    target_dir_node,
                    ..
                }) => {
                    ok_count += 1;
                    total_bytes = total_bytes.saturating_add(bytes);
                    total_os += os_elapsed;
                    last_dest = Some(destination);
                    if target_dir_node.is_some() {
                        refresh_tid = target_dir_node;
                    }
                }
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
        }

        self.mount_refresh.request();
        self.log_dirty = true;
        if let Some(tid) = refresh_tid {
            let _ = self
                .vm
                .start_refresh_subtree_async(tid, self.scan_options());
        }

        if ok_count > 0 {
            let sz = self.fmt_size(total_bytes);
            let dst_display = if ok_count == 1 {
                last_dest
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| mt.path.display().to_string())
            } else {
                mt.path.display().to_string()
            };
            let prefix = if ok_count > 1 {
                format!("{} ({ok_count}×)", tr.toast_copied_files)
            } else {
                tr.toast_copied_files.to_string()
            };
            let mut msg = format!(
                "{prefix} -> {dst_display} ({sz}) • OS {:.1} ms",
                total_os.as_secs_f64() * 1000.0,
            );
            if let Some(e) = last_err {
                msg.push_str(&format!(" • {e}"));
            }
            self.status_toast = Some((msg, false));
        } else if let Some(e) = last_err {
            self.status_toast = Some((e, true));
        }
    }

    pub(super) fn open_preview(&mut self, id: NodeId) {
        let Some((path, parent_dir)) = self.vm.store().map(|s| {
            let parent = s.get(id).map(|n| n.parent).filter(|p| p.is_some());
            (s.full_path(id), parent)
        }) else {
            return;
        };
        match read_file_preview(&path, 64 * 1024) {
            Ok(prev) => {
                self.preview_modal = Some((prev, parent_dir));
            }
            Err(e) => {
                self.status_toast = Some((e, true));
            }
        }
    }

    pub(super) fn open_editor(&mut self, id: NodeId) {
        let Some((path, parent_dir)) = self.vm.store().map(|s| {
            let parent = s.get(id).map(|n| n.parent).filter(|p| p.is_some());
            (s.full_path(id), parent)
        }) else {
            return;
        };
        self.open_editor_path(path, parent_dir);
    }

    pub(super) fn open_editor_path(&mut self, path: PathBuf, parent_dir_id: Option<NodeId>) {
        match EditorDoc::open(&path) {
            Ok(doc) => {
                self.preview_modal = None;
                self.editor_modal = Some(GuiEditorModal {
                    doc,
                    parent_dir_id,
                    find_query: String::new(),
                    show_find: false,
                    confirm_close: false,
                    status_msg: None,
                    internal_clipboard: String::new(),
                    scroll_to_cursor: false,
                    drag_active: false,
                    layout: EditorLayoutCache::default(),
                });
            }
            Err(e) => {
                self.status_toast = Some((e, true));
            }
        }
    }

    /// Ordner an den Schnellzugriff heften bzw. davon lösen (gleiche Liste wie die Lesezeichen).
    pub(super) fn toggle_pin(&mut self, p: PathBuf) {
        let tr = self.settings.lang.strings();
        if let Some(i) = self.settings.bookmarks.iter().position(|b| b.path == p) {
            self.settings.bookmarks.remove(i);
            self.status_toast = Some((tr.toast_unpinned.into(), false));
        } else {
            let lbl = MoveTarget::default_label_for(&p);
            self.settings.bookmarks.push(MoveTarget::new(lbl, p));
            self.status_toast = Some((tr.toast_pinned.into(), false));
        }
        self.save_settings();
    }

    /// Schnellzugriff öffnen: im aktuellen Scan direkt hinspringen, sonst neu scannen.
    pub(super) fn open_quick_access(&mut self, p: PathBuf) {
        if !p.is_dir() {
            let tr = self.settings.lang.strings();
            self.status_toast = Some((format!("{}: {}", tr.qa_missing, p.display()), true));
            return;
        }
        if let Some(id) = self.vm.store().and_then(|s| s.find_node_by_path(&p)) {
            let _ = self.vm.dispatch(Command::RevealNode(id));
            if matches!(self.main_view, MainView::Settings | MainView::Excludes) {
                self.main_view = MainView::Details;
            }
            self.navigate_to_dir(id, true);
        } else {
            self.start_scan(p);
        }
    }

    pub(super) fn pane_setup(&self) -> PaneSetup {
        PaneSetup {
            sort: self.settings.default_sort,
            size_mode: self.settings.percent_mode,
        }
    }

    /// Neue Start-Sortierung sofort auf beide Panels anwenden.
    pub(super) fn apply_default_sort(&mut self) {
        let cmd = self
            .settings
            .default_sort
            .command(self.settings.percent_mode);
        let cmd2 = self
            .settings
            .default_sort
            .command(self.settings.percent_mode);
        let _ = self.vm.dispatch(cmd);
        if let Some(sp) = &mut self.secondary_pane {
            let _ = sp.vm.dispatch(cmd2);
        }
    }

    pub(super) fn toggle_dual_pane(&mut self) {
        if self.dual_pane {
            self.dual_pane = false;
            self.right_active = false;
            return;
        }
        if self.secondary_pane.is_none() && self.vm.is_busy() {
            // Would read the same folders a second time, blocking the window.
            let tr = self.settings.lang.strings();
            self.status_toast = Some((tr.split_after_scan.to_string(), true));
            return;
        }
        if self.secondary_pane.is_none() {
            let start = self
                .active_move_target()
                .map(|m| m.path.clone())
                .filter(|p| p.is_dir())
                .or_else(|| self.vm.store().map(|s| s.full_path(self.nav_dir)))
                .unwrap_or_else(|| PathBuf::from(self.path_input.trim()));
            let opts = self.scan_options();
            // Folder already in the left tree: reuse that scan instead of reading it again
            // (an F9 on `C:\` used to scan the whole drive a second time, blocking the window).
            let reused = (!self.vm.is_busy())
                .then(|| self.vm.store())
                .flatten()
                .and_then(|s| {
                    let id = s
                        .find_node_by_path(&start)
                        .filter(|&id| s.get(id).is_some_and(|n| n.is_dir() && !n.is_deleted()))?;
                    Some((s.clone(), id))
                });
            let opened = match reused {
                Some((store, dir)) => Ok(SecondaryPane::from_store(store, dir, self.pane_setup())),
                None => SecondaryPane::open(start, &opts, self.pane_setup()),
            };
            match opened {
                Ok(sp) => self.secondary_pane = Some(sp),
                Err(e) => {
                    self.status_toast = Some((e, true));
                    return;
                }
            }
        }
        self.dual_pane = true;
        if self.main_view != MainView::Details {
            self.main_view = MainView::Details;
        }
    }

    pub(super) fn active_commander_target_dir(&self) -> Option<PathBuf> {
        if self.dual_pane {
            if let Some(sp) = &self.secondary_pane {
                return Some(sp.current_dir_path());
            }
        }
        self.active_move_target().map(|m| m.path.clone())
    }

    pub(super) fn refresh_secondary_if_open(&mut self) {
        if self.dual_pane {
            let opts = self.scan_options();
            if let Some(sp) = &mut self.secondary_pane {
                sp.refresh_current(&opts);
            }
        }
    }

    pub(super) fn trigger_commander_move(&mut self, ids: Vec<NodeId>) {
        if self.dual_pane {
            if let Some(dir) = self.secondary_pane.as_ref().map(|s| s.current_dir_path()) {
                self.trigger_move_to_dir(ids, dir);
                return;
            }
        }
        self.trigger_move_nodes(ids, None);
    }

    pub(super) fn trigger_commander_copy(&mut self, ids: Vec<NodeId>) {
        if self.dual_pane {
            if let Some(dir) = self.secondary_pane.as_ref().map(|s| s.current_dir_path()) {
                self.trigger_copy_to_dir(ids, dir);
                return;
            }
        }
        self.trigger_copy_nodes(ids, None);
    }

    pub(super) fn trigger_move_to_dir(&mut self, ids: Vec<NodeId>, target_dir: PathBuf) {
        if self.block_while_live_scan() {
            return;
        }
        if let Err(error) = platform::require_scan_access(&target_dir) {
            self.status_toast = Some((error, true));
            return;
        }
        let tr = self.settings.lang.strings();
        let deduped = match self.vm.store() {
            Some(store) => store.dedup_selection(&ids),
            None => Vec::new(),
        };
        if deduped.is_empty() {
            self.status_toast = Some((tr.err_nothing_selected.into(), true));
            return;
        }
        let mut ok_count = 0usize;
        let mut total_bytes = 0u64;
        let mut refresh_tid = None;
        let mut last_err = None;
        for id in deduped {
            match self.vm.dispatch(Command::MoveNode {
                id,
                target_dir: target_dir.clone(),
            }) {
                Ok(CommandOutcome::Moved {
                    delta,
                    target_dir_node,
                    ..
                }) => {
                    ok_count += 1;
                    total_bytes = total_bytes.saturating_add(delta.freed_allocated);
                    if target_dir_node.is_some() {
                        refresh_tid = target_dir_node;
                    }
                }
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
        }
        self.multi_selected.clear();
        self.ensure_valid_nav_dir();
        self.mount_refresh.request();
        self.log_dirty = true;
        if let Some(tid) = refresh_tid {
            let _ = self
                .vm
                .start_refresh_subtree_async(tid, self.scan_options());
        }
        self.refresh_secondary_if_open();
        if ok_count > 0 {
            let sz = self.fmt_size(total_bytes);
            self.status_toast = Some((
                format!(
                    "{} ({ok_count}×) -> {} ({sz})",
                    tr.toast_moved,
                    target_dir.display()
                ),
                false,
            ));
        } else if let Some(e) = last_err {
            self.status_toast = Some((e, true));
        }
    }

    pub(super) fn trigger_copy_to_dir(&mut self, ids: Vec<NodeId>, target_dir: PathBuf) {
        if self.block_while_live_scan() {
            return;
        }
        if let Err(error) = platform::require_scan_access(&target_dir) {
            self.status_toast = Some((error, true));
            return;
        }
        let tr = self.settings.lang.strings();
        let deduped = match self.vm.store() {
            Some(store) => store.dedup_selection(&ids),
            None => Vec::new(),
        };
        if deduped.is_empty() {
            self.status_toast = Some((tr.err_nothing_selected.into(), true));
            return;
        }
        let mut ok_count = 0usize;
        let mut total_bytes = 0u64;
        let mut refresh_tid = None;
        let mut last_err = None;
        for id in deduped {
            match self.vm.dispatch(Command::CopyNode {
                id,
                target_dir: target_dir.clone(),
            }) {
                Ok(CommandOutcome::Copied {
                    bytes,
                    target_dir_node,
                    ..
                }) => {
                    ok_count += 1;
                    total_bytes = total_bytes.saturating_add(bytes);
                    if target_dir_node.is_some() {
                        refresh_tid = target_dir_node;
                    }
                }
                Ok(_) => {}
                Err(e) => last_err = Some(e),
            }
        }
        self.multi_selected.clear();
        self.mount_refresh.request();
        self.log_dirty = true;
        if let Some(tid) = refresh_tid {
            let _ = self
                .vm
                .start_refresh_subtree_async(tid, self.scan_options());
        }
        self.refresh_secondary_if_open();
        if ok_count > 0 {
            let sz = self.fmt_size(total_bytes);
            self.status_toast = Some((
                format!(
                    "{} ({ok_count}×) -> {} ({sz})",
                    tr.toast_copied_files,
                    target_dir.display()
                ),
                false,
            ));
        } else if let Some(e) = last_err {
            self.status_toast = Some((e, true));
        }
    }

    pub(super) fn current_nav_dir_path(&self) -> PathBuf {
        self.vm
            .store()
            .map(|s| s.full_path(self.nav_dir))
            .unwrap_or_else(|| PathBuf::from(self.path_input.trim()))
    }

    pub(super) fn open_mkdir_prompt(&mut self) {
        if self.block_while_live_scan() {
            return;
        }
        let is_de = self.settings.lang == Lang::De;
        let dir = self.current_nav_dir_path();
        self.prompt_modal = Some(GuiPromptModal {
            title: if is_de {
                "Neuer Ordner (F7)".into()
            } else {
                "New Folder (F7)".into()
            },
            label: format!("{}:", dir.display()),
            input: String::new(),
            kind: GuiPromptKind::Mkdir {
                parent_dir: dir,
                parent_id: Some(self.nav_dir),
            },
        });
    }

    pub(super) fn open_rename_prompt(&mut self, id: NodeId) {
        if self.block_while_live_scan() {
            return;
        }
        if id == NodeId::ROOT {
            return;
        }
        let Some((src, cur_name, parent_id)) = self.vm.store().map(|s| {
            let p = s.full_path(id);
            let nm = s.name_lossy(id).into_owned();
            let par = s.get(id).map(|n| n.parent).filter(|x| x.is_some());
            (p, nm, par)
        }) else {
            return;
        };
        let is_de = self.settings.lang == Lang::De;
        self.prompt_modal = Some(GuiPromptModal {
            title: if is_de {
                "Umbenennen (Shift+F6)".into()
            } else {
                "Rename (Shift+F6)".into()
            },
            label: format!("{} ->", cur_name),
            input: cur_name,
            kind: GuiPromptKind::Rename { src, parent_id },
        });
    }

    pub(super) fn open_new_file_prompt(&mut self) {
        let is_de = self.settings.lang == Lang::De;
        let dir = self.current_nav_dir_path();
        self.prompt_modal = Some(GuiPromptModal {
            title: if is_de {
                "Neue Datei im Notepad (Shift+F4)".into()
            } else {
                "New File in Notepad (Shift+F4)".into()
            },
            label: format!("{}:", dir.display()),
            input: String::new(),
            kind: GuiPromptKind::NewFile {
                parent_dir: dir,
                parent_id: Some(self.nav_dir),
            },
        });
    }

    pub(super) fn open_chmod_prompt(&mut self, id: NodeId) {
        let Some(p) = self.vm.store().map(|s| s.full_path(id)) else {
            return;
        };
        let is_de = self.settings.lang == Lang::De;
        let (cur_label, pre) = format_unix_mode(&p)
            .map(|(m, r)| (format!("{m:04o} ({r})"), format!("{m:03o}")))
            .unwrap_or_else(|_| ("-".into(), "+x".into()));
        self.prompt_modal = Some(GuiPromptModal {
            title: if is_de {
                "Dateirechte (chmod)".into()
            } else {
                "Permissions (chmod)".into()
            },
            label: format!("{} [{}] (+x, -x, 755, 644):", p.display(), cur_label),
            input: pre,
            kind: GuiPromptKind::Chmod(p),
        });
    }

    pub(super) fn open_archive_prompt(&mut self, ids: Vec<NodeId>) {
        let is_de = self.settings.lang == Lang::De;
        let single_path = if ids.len() == 1 {
            self.vm.store().map(|s| s.full_path(ids[0]))
        } else {
            None
        };
        if let Some(p) = single_path.filter(|p| p.is_file() && is_supported_archive(p)) {
            let dest = self.active_commander_target_dir().unwrap_or_else(|| {
                let stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("extracted");
                p.parent().unwrap_or(&p).join(stem)
            });
            self.prompt_modal = Some(GuiPromptModal {
                title: if is_de {
                    "Archiv entpacken".into()
                } else {
                    "Extract Archive".into()
                },
                label: format!("{} ->", p.display()),
                input: dest.to_string_lossy().into_owned(),
                kind: GuiPromptKind::ExtractArchive(p),
            });
        } else if !ids.is_empty() {
            let Some(store) = self.vm.store() else { return };
            let first = store.full_path(ids[0]);
            let base_dir = first
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| self.current_nav_dir_path());
            let rel_names: Vec<String> = ids
                .iter()
                .filter_map(|&id| {
                    store
                        .full_path(id)
                        .strip_prefix(&base_dir)
                        .ok()
                        .map(|r| r.to_string_lossy().into_owned())
                })
                .collect();
            if rel_names.len() != ids.len()
                || rel_names
                    .iter()
                    .any(|n| n.contains(std::path::MAIN_SEPARATOR))
            {
                self.status_toast = Some((
                    if is_de {
                        "Archiv: Alle ausgewählten Einträge müssen im selben Ordner liegen.".into()
                    } else {
                        "Archive: all selected items must be in the same folder.".into()
                    },
                    true,
                ));
                return;
            }
            let def = if rel_names.len() == 1 {
                format!("{}.tar.gz", rel_names[0])
            } else {
                "archive.tar.gz".into()
            };
            self.prompt_modal = Some(GuiPromptModal {
                title: if is_de {
                    "Archiv packen".into()
                } else {
                    "Create Archive".into()
                },
                label: format!("{} (.tar.gz / .zip):", base_dir.display()),
                input: def,
                kind: GuiPromptKind::CreateArchive {
                    base_dir,
                    rel_names,
                },
            });
        }
    }

    pub(super) fn trigger_symlink_node(&mut self, id: NodeId) {
        if id == NodeId::ROOT {
            return;
        }
        let Some(src) = self.vm.store().map(|s| s.full_path(id)) else {
            return;
        };
        let Some(dst_dir) = self.active_commander_target_dir() else {
            self.status_toast = Some((self.settings.lang.strings().move_no_target.into(), true));
            return;
        };
        match create_symlink_in_dir(&src, &dst_dir) {
            Ok(link) => {
                if let Some(tid) = self.vm.store().and_then(|s| s.find_node_by_path(&dst_dir)) {
                    let _ = self
                        .vm
                        .start_refresh_subtree_async(tid, self.scan_options());
                }
                self.refresh_secondary_if_open();
                self.status_toast = Some((format!("Symlink -> {}", link.display()), false));
            }
            Err(e) => self.status_toast = Some((e, true)),
        }
    }

    /// Kehrt die Auswahl im aktuellen Ordner um (`*` im Midnight Commander).
    pub(super) fn invert_selection(&mut self) {
        let rows = self.details_rows();
        // Eine Einzel-Selektion ohne Mehrfachauswahl gilt nicht als "markiert"
        if self.multi_selected.len() == 1 && self.vm.selected().is_some() {
            let only = *self.multi_selected.iter().next().unwrap();
            if Some(only) == self.vm.selected() {
                self.multi_selected.clear();
            }
        }
        for r in rows.iter() {
            if r.id == NodeId::ROOT {
                continue;
            }
            if !self.multi_selected.remove(&r.id) {
                self.multi_selected.insert(r.id);
            }
        }
        let n = self.multi_selected.len();
        self.status_toast = Some((
            if self.settings.lang == Lang::De {
                format!("Auswahl invertiert ({n} markiert).")
            } else {
                format!("Selection inverted ({n} selected).")
            },
            false,
        ));
    }

    pub(super) fn compare_with_secondary_pane(&mut self) {
        let is_de = self.settings.lang == Lang::De;
        let Some(sp) = &self.secondary_pane else {
            self.status_toast = Some((
                if is_de {
                    "Ordner-Vergleich benötigt Split-Ansicht (F9).".into()
                } else {
                    "Folder compare requires Split view (F9).".into()
                },
                true,
            ));
            return;
        };
        let mut right_map = std::collections::HashMap::<String, (u64, i64)>::new();
        if let Some(rstore) = sp.vm.store() {
            for cid in rstore.children(sp.nav_dir) {
                if let Some(n) = rstore.get(cid) {
                    if !n.is_deleted() {
                        right_map.insert(
                            rstore.name_lossy(cid).into_owned(),
                            (n.logical_size, n.mtime_secs),
                        );
                    }
                }
            }
        }
        self.multi_selected.clear();
        let mut cnt = 0usize;
        if let Some(lstore) = self.vm.store() {
            for cid in lstore.children(self.nav_dir) {
                if let Some(n) = lstore.get(cid) {
                    if n.is_deleted() || cid == NodeId::ROOT {
                        continue;
                    }
                    let nm = lstore.name_lossy(cid);
                    let differs = match right_map.get(nm.as_ref()) {
                        None => true,
                        Some(&(rsz, rmt)) => {
                            !n.is_dir() && (n.logical_size != rsz || n.mtime_secs > rmt)
                        }
                    };
                    if differs {
                        self.multi_selected.insert(cid);
                        cnt += 1;
                    }
                }
            }
        }
        // Gegenrichtung: rechts fehlende/neuere Einträge im rechten Panel markieren (wie im MC).
        let mut left_map = std::collections::HashMap::<String, (u64, i64)>::new();
        if let Some(lstore) = self.vm.store() {
            for cid in lstore.children(self.nav_dir) {
                if let Some(n) = lstore.get(cid).filter(|n| !n.is_deleted()) {
                    left_map.insert(
                        lstore.name_lossy(cid).into_owned(),
                        (n.logical_size, n.mtime_secs),
                    );
                }
            }
        }
        let mut cnt_r = 0usize;
        if let Some(sp) = self.secondary_pane.as_mut() {
            sp.marked.clear();
            if let Some(rstore) = sp.vm.store() {
                for cid in rstore.children(sp.nav_dir) {
                    let Some(n) = rstore.get(cid).filter(|n| !n.is_deleted()) else {
                        continue;
                    };
                    if cid == NodeId::ROOT {
                        continue;
                    }
                    let differs = match left_map.get(rstore.name_lossy(cid).as_ref()) {
                        None => true,
                        Some(&(lsz, lmt)) => {
                            !n.is_dir() && (n.logical_size != lsz || n.mtime_secs > lmt)
                        }
                    };
                    if differs {
                        sp.marked.insert(cid);
                        cnt_r += 1;
                    }
                }
            }
        }
        self.status_toast = Some((
            if is_de {
                format!("Vergleich: {cnt} links, {cnt_r} rechts fehlende/neuere Einträge markiert.")
            } else {
                format!("Compare: {cnt} left, {cnt_r} right missing/newer items selected.")
            },
            false,
        ));
    }

    /// Aktualisiert im linken Baum die (tiefsten vorhandenen) Ordner zu `paths`
    /// – z. B. nachdem das rechte Panel Dateien nach links kopiert/verschoben hat.
    pub(super) fn refresh_main_for_paths(&mut self, paths: &[PathBuf]) {
        let mut ids: Vec<NodeId> = Vec::new();
        if let Some(store) = self.vm.store() {
            for p in paths {
                let mut cur = p.clone();
                loop {
                    if let Some(id) = store.find_node_by_path(&cur) {
                        if store.get(id).map(|n| n.is_dir()).unwrap_or(false) && !ids.contains(&id)
                        {
                            ids.push(id);
                        }
                        break;
                    }
                    if !cur.pop() {
                        break;
                    }
                }
            }
        }
        // Nur Ordner, deren Vorfahr nicht ohnehin aktualisiert wird
        if let Some(store) = self.vm.store() {
            let snapshot = ids.clone();
            let has_ancestor_in = |id: NodeId| {
                let mut cur = store.get(id).map(|n| n.parent).unwrap_or(NodeId::NONE);
                while cur.is_some() {
                    if snapshot.contains(&cur) {
                        return true;
                    }
                    cur = store.get(cur).map(|n| n.parent).unwrap_or(NodeId::NONE);
                }
                false
            };
            ids.retain(|&id| !has_ancestor_in(id));
        }
        let opts = self.scan_options();
        match ids.len() {
            0 => {}
            1 => {
                let _ = self.vm.start_refresh_subtree_async(ids[0], opts);
            }
            _ => {
                for id in ids {
                    let _ = self.vm.dispatch(Command::RefreshSubtree {
                        id,
                        options: opts.clone(),
                    });
                }
                self.ensure_valid_nav_dir();
            }
        }
    }

    /// Tastatursteuerung des rechten Panels (aktiv per Tab oder Klick): Navigation, Markieren
    /// (Einfg / Shift+Pfeile / Strg+A), F3/F4, F5/F6 nach links, Shift+F6 Umbenennen, F7, F8.
    pub(super) fn handle_secondary_keys(&mut self, k: SecKeys) {
        let opts = self.scan_options();
        let audit_on = self.pane_setup();
        let file_ops = self.settings.mc_features.file_ops;
        let tr = self.settings.lang.strings();
        let is_de = self.settings.lang == Lang::De;
        let mut op: Option<SecondaryOp> = None;
        let mut preview: Option<PathBuf> = None;
        let mut edit: Option<PathBuf> = None;
        let mut mkdir_dir: Option<PathBuf> = None;
        let mut newfile_dir: Option<PathBuf> = None;
        let mut perm_del: Option<Vec<NodeId>> = None;
        let mut toast: Option<(String, bool)> = None;
        {
            let Some(sp) = self.secondary_pane.as_mut() else {
                return;
            };
            let rows = sp.vm.children_rows(sp.nav_dir);
            let ordered: Vec<NodeId> = rows.iter().map(|r| r.id).collect();
            let is_dir = |id: NodeId| rows.iter().any(|r| r.id == id && r.is_dir);
            let cur_idx = sp
                .selected
                .and_then(|s| ordered.iter().position(|&x| x == s));

            if k.esc {
                sp.marked.clear();
            }
            if !ordered.is_empty() {
                let last = ordered.len() - 1;
                let ci = cur_idx.unwrap_or(0);
                let next = if k.up {
                    Some(if cur_idx.is_none() {
                        0
                    } else {
                        ci.saturating_sub(1)
                    })
                } else if k.down {
                    Some(if cur_idx.is_none() {
                        0
                    } else {
                        (ci + 1).min(last)
                    })
                } else if k.pgup {
                    Some(ci.saturating_sub(15))
                } else if k.pgdn {
                    Some((ci + 15).min(last))
                } else if k.home {
                    Some(0)
                } else if k.end {
                    Some(last)
                } else {
                    None
                };
                if let Some(ni) = next {
                    if k.shift {
                        let (a, b) = (ci.min(ni), ci.max(ni));
                        sp.marked.extend(
                            ordered[a..=b]
                                .iter()
                                .copied()
                                .filter(|&id| id != NodeId::ROOT),
                        );
                    }
                    sp.selected = Some(ordered[ni]);
                    sp.scroll_to_sel = true;
                }
                if k.insert {
                    if let Some(i) = cur_idx {
                        let id = ordered[i];
                        if id != NodeId::ROOT && !sp.marked.remove(&id) {
                            sp.marked.insert(id);
                        }
                        sp.selected = Some(ordered[(i + 1).min(last)]);
                    } else {
                        sp.selected = Some(ordered[0]);
                    }
                    sp.scroll_to_sel = true;
                }
                if k.ctrl_a {
                    sp.marked
                        .extend(ordered.iter().copied().filter(|&id| id != NodeId::ROOT));
                }
            }

            let cur = sp.selected.filter(|id| ordered.contains(id));
            if k.right || k.enter {
                if let Some(id) = cur {
                    if is_dir(id) {
                        sp.enter_dir(id, true);
                    } else if k.enter {
                        preview = sp.vm.store().map(|s| s.full_path(id));
                    }
                }
            } else if k.left || k.backsp {
                if let Err(e) = sp.go_up(&opts, audit_on) {
                    toast = Some((e, true));
                }
            } else if k.space || k.f3 {
                if let Some(id) = cur.filter(|&id| !is_dir(id)) {
                    preview = sp.vm.store().map(|s| s.full_path(id));
                }
            } else if k.f4 {
                if let Some(id) = cur.filter(|&id| !is_dir(id)) {
                    edit = sp.vm.store().map(|s| s.full_path(id));
                }
            }

            if k.f5 || k.f6 || k.f8 {
                let ids = sp.keyboard_action_ids();
                if ids.is_empty() {
                    toast = Some((
                        if k.f8 {
                            if is_de {
                                "Nichts ausgewählt.".into()
                            } else {
                                "Nothing selected.".into()
                            }
                        } else {
                            tr.err_nothing_selected.into()
                        },
                        true,
                    ));
                } else if k.f5 {
                    op = Some(SecondaryOp::CopyToLeft(ids));
                } else if k.f6 {
                    op = Some(SecondaryOp::MoveToLeft(ids));
                } else {
                    op = Some(SecondaryOp::Trash(ids));
                }
            } else if k.shift_f6 && file_ops {
                if let Some(id) = cur.filter(|&id| id != NodeId::ROOT) {
                    op = Some(SecondaryOp::Rename(id));
                }
            } else if k.f7 {
                mkdir_dir = Some(sp.current_dir_path());
            } else if k.shift_f4 && file_ops {
                newfile_dir = Some(sp.current_dir_path());
            } else if k.shift_del {
                let ids = sp.keyboard_action_ids();
                if ids.is_empty() {
                    toast = Some((
                        if is_de {
                            "Nichts ausgewählt.".into()
                        } else {
                            "Nothing selected.".into()
                        },
                        true,
                    ));
                } else {
                    perm_del = Some(ids);
                }
            } else if k.ctrl_r {
                sp.refresh_current(&opts);
            }
        }

        if let Some(t) = toast {
            self.status_toast = Some(t);
        }
        if let Some(p) = preview {
            match read_file_preview(&p, 64 * 1024) {
                Ok(prev) => self.preview_modal = Some((prev, None)),
                Err(e) => self.status_toast = Some((e, true)),
            }
        }
        if let Some(p) = edit {
            self.open_editor_path(p, None);
        }
        if let Some(dir) = mkdir_dir {
            let parent_id = self.vm.store().and_then(|s| s.find_node_by_path(&dir));
            self.prompt_modal = Some(GuiPromptModal {
                title: if is_de {
                    "Neuer Ordner (F7)".into()
                } else {
                    "New Folder (F7)".into()
                },
                label: format!("{}:", dir.display()),
                input: String::new(),
                kind: GuiPromptKind::Mkdir {
                    parent_dir: dir,
                    parent_id,
                },
            });
        }
        if let Some(dir) = newfile_dir {
            let parent_id = self.vm.store().and_then(|s| s.find_node_by_path(&dir));
            self.prompt_modal = Some(GuiPromptModal {
                title: if is_de {
                    "Neue Datei (Shift+F4)".into()
                } else {
                    "New File (Shift+F4)".into()
                },
                label: format!("{}:", dir.display()),
                input: String::new(),
                kind: GuiPromptKind::NewFile {
                    parent_dir: dir,
                    parent_id,
                },
            });
        }
        if let Some(ids) = perm_del {
            self.ask_permanent_delete_right(ids);
        }
        if let Some(op) = op {
            self.run_secondary_op(op);
        }
    }

    /// Kehrt die Markierung im rechten Panel um.
    pub(super) fn invert_selection_right(&mut self) {
        let Some(sp) = self.secondary_pane.as_mut() else {
            return;
        };
        for r in sp.vm.children_rows(sp.nav_dir).iter() {
            if r.id != NodeId::ROOT && !sp.marked.remove(&r.id) {
                sp.marked.insert(r.id);
            }
        }
        let n = sp.marked.len();
        self.status_toast = Some((
            if self.settings.lang == Lang::De {
                format!("{n} markiert (rechts).")
            } else {
                format!("{n} selected (right pane).")
            },
            false,
        ));
    }

    /// Führt eine im rechten Panel angestoßene Aktion aus (rechts → links).
    pub(super) fn run_secondary_op(&mut self, op: SecondaryOp) {
        let lang = self.settings.lang;
        let is_de = lang == Lang::De;
        let tr = lang.strings();
        let left_dir = self.current_nav_dir_path();
        let opts = self.scan_options();
        let unit_style = self.settings.size_unit_style;
        let Some(sp) = self.secondary_pane.as_mut() else {
            return;
        };
        let src_dir = sp.current_dir_path();
        let prev_cursor = sp.cursor_anchor();

        match op {
            SecondaryOp::Rename(id) => {
                let Some((src, cur_name)) = sp
                    .vm
                    .store()
                    .map(|s| (s.full_path(id), s.name_lossy(id).into_owned()))
                else {
                    return;
                };
                let parent_id = src
                    .parent()
                    .and_then(|par| self.vm.store().and_then(|s| s.find_node_by_path(par)));
                self.prompt_modal = Some(GuiPromptModal {
                    title: if is_de {
                        "Umbenennen".into()
                    } else {
                        "Rename".into()
                    },
                    label: format!("{cur_name} ->"),
                    input: cur_name,
                    kind: GuiPromptKind::Rename { src, parent_id },
                });
            }
            SecondaryOp::Trash(ids) => {
                let ids: Vec<NodeId> = sp
                    .vm
                    .store()
                    .map(|s| s.dedup_selection(&ids))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|&id| id != NodeId::ROOT)
                    .collect();
                if ids.is_empty() {
                    self.status_toast = Some((tr.err_root_delete.into(), true));
                    return;
                }
                let (mut ok, mut freed, mut last_err) = (0usize, 0u64, None);
                for id in ids {
                    match sp.vm.dispatch(Command::DeleteNode {
                        id,
                        mode: DeleteMode::Trash,
                    }) {
                        Ok(CommandOutcome::Deleted { delta, .. }) => {
                            ok += 1;
                            freed = freed.saturating_add(delta.freed_allocated);
                        }
                        Ok(_) => {}
                        Err(e) => last_err = Some(e),
                    }
                }
                sp.marked.clear();
                sp.refresh_current(&opts);
                sp.restore_cursor(prev_cursor);
                self.refresh_main_for_paths(&[src_dir]);
                self.mount_refresh.request();
                self.log_dirty = true;
                self.status_toast = Some(if ok > 0 {
                    (
                        format!(
                            "{} ({ok}×): {}{}",
                            tr.toast_trashed,
                            format_size_locale(freed, unit_style, lang),
                            if platform::MAC_APP_STORE {
                                String::new()
                            } else {
                                format!(" {}", tr.toast_freed)
                            }
                        ),
                        false,
                    )
                } else {
                    (last_err.unwrap_or_default(), true)
                });
            }
            SecondaryOp::CopyToLeft(ids) | SecondaryOp::MoveToLeft(ids) if src_dir == left_dir => {
                let _ = ids;
                self.status_toast = Some((
                    if is_de {
                        "Quelle und Ziel sind derselbe Ordner.".into()
                    } else {
                        "Source and target are the same folder.".into()
                    },
                    true,
                ));
            }
            op @ (SecondaryOp::CopyToLeft(_) | SecondaryOp::MoveToLeft(_)) => {
                let (is_move, ids) = match op {
                    SecondaryOp::MoveToLeft(v) => (true, v),
                    SecondaryOp::CopyToLeft(v) => (false, v),
                    _ => unreachable!(),
                };
                let ids: Vec<NodeId> = sp
                    .vm
                    .store()
                    .map(|s| s.dedup_selection(&ids))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|&id| id != NodeId::ROOT)
                    .collect();
                if ids.is_empty() {
                    return;
                }
                let (mut ok, mut bytes, mut last_err) = (0usize, 0u64, None);
                for id in ids {
                    let cmd = if is_move {
                        Command::MoveNode {
                            id,
                            target_dir: left_dir.clone(),
                        }
                    } else {
                        Command::CopyNode {
                            id,
                            target_dir: left_dir.clone(),
                        }
                    };
                    match sp.vm.dispatch(cmd) {
                        Ok(CommandOutcome::Moved { delta, .. }) => {
                            ok += 1;
                            bytes = bytes.saturating_add(delta.freed_allocated);
                        }
                        Ok(CommandOutcome::Copied { bytes: b, .. }) => {
                            ok += 1;
                            bytes = bytes.saturating_add(b);
                        }
                        Ok(_) => {}
                        Err(e) => last_err = Some(e),
                    }
                }
                sp.marked.clear();
                sp.refresh_current(&opts);
                sp.restore_cursor(prev_cursor);
                let mut affected = vec![left_dir.clone()];
                if is_move {
                    affected.push(src_dir);
                }
                self.refresh_main_for_paths(&affected);
                self.mount_refresh.request();
                self.log_dirty = true;
                let verb = if is_move {
                    tr.toast_moved
                } else {
                    tr.toast_copied_files
                };
                let mut msg = format!(
                    "{verb} ({ok}×) -> {} ({})",
                    left_dir.display(),
                    format_size_locale(bytes, unit_style, lang)
                );
                if let Some(e) = &last_err {
                    msg.push_str(&format!(" • {e}"));
                }
                self.status_toast = Some((msg, ok == 0));
            }
        }
    }

    /// Tauscht linkes und rechtes Panel (wie `Strg+U` im Midnight Commander) –
    /// die Scans bleiben erhalten, es wird nichts neu eingelesen.
    pub(super) fn swap_panes(&mut self) {
        let is_de = self.settings.lang == Lang::De;
        if self.vm.is_busy() {
            self.status_toast = Some((
                if is_de {
                    "Bitte warten, bis der laufende Scan fertig ist.".into()
                } else {
                    "Please wait until the running scan has finished.".into()
                },
                true,
            ));
            return;
        }
        let Some(sp) = self.secondary_pane.as_mut() else {
            return;
        };
        let left_root = self
            .vm
            .store()
            .map(|s| s.full_path(NodeId::ROOT))
            .unwrap_or_else(|| PathBuf::from(self.path_input.trim()));
        let left_nav = self.nav_dir;

        std::mem::swap(&mut self.vm, &mut sp.vm);
        let right_root = std::mem::replace(&mut sp.root_path, left_root.clone());
        let right_nav = std::mem::replace(&mut sp.nav_dir, left_nav);
        sp.selected = None;
        sp.marked.clear();
        sp.path_input = sp.current_dir_path().to_string_lossy().into_owned();

        let _ = self
            .vm
            .dispatch(Command::SetSizeMode(self.settings.percent_mode));
        self.path_input = right_root.to_string_lossy().into_owned();
        std::mem::swap(&mut self.history, &mut sp.history);
        self.multi_selected.clear();
        self.selection_anchor = None;
        self.lists_cache = ListsCache::default();
        self.nav_dir = NodeId::ROOT;
        self.nav_dir_path = None;
        self.navigate_to_dir(right_nav, false);
        self.status_toast = Some((
            if is_de {
                "Panels getauscht.".into()
            } else {
                "Panes swapped.".into()
            },
            false,
        ));
    }

    pub(super) fn open_terminal_in_dir(&mut self, dir: &std::path::Path) {
        #[cfg(target_os = "macos")]
        {
            if std::process::Command::new("open")
                .args(["-a", "Terminal"])
                .arg(dir)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                self.status_toast = Some((format!("Terminal: {}", dir.display()), false));
                return;
            }
            self.status_toast = Some(("macOS Terminal konnte nicht geöffnet werden.".into(), true));
        }

        #[cfg(target_os = "windows")]
        {
            if std::process::Command::new("wt")
                .arg("-d")
                .arg(dir)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                self.status_toast = Some((format!("Terminal: {}", dir.display()), false));
                return;
            }
            // Kein `cmd /C start … <Pfad>`: cmd würde Zeichen wie `&` im Ordnernamen als
            // Befehlstrenner auswerten. Stattdessen cmd.exe direkt in einer neuen Konsole starten.
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
            if std::process::Command::new("cmd.exe")
                .current_dir(dir)
                .creation_flags(CREATE_NEW_CONSOLE)
                .spawn()
                .is_ok()
            {
                self.status_toast = Some((format!("Terminal: {}", dir.display()), false));
                return;
            }
            self.status_toast = Some((
                "Windows-Terminal / cmd konnte nicht gestartet werden.".into(),
                true,
            ));
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let candidates: &[(&str, &[&str])] = &[
                ("x-terminal-emulator", &[]),
                ("gnome-terminal", &[]),
                ("konsole", &[]),
                ("xfce4-terminal", &[]),
                ("alacritty", &[]),
                ("kitty", &[]),
                ("xterm", &[]),
            ];
            for (prog, args) in candidates {
                if std::process::Command::new(prog)
                    .args(*args)
                    .current_dir(dir)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .is_ok()
                {
                    self.status_toast = Some((format!("Terminal: {}", dir.display()), false));
                    return;
                }
            }
            self.status_toast = Some(("Kein Terminal-Emulator gefunden.".into(), true));
        }
    }
}

/// Ansicht, die sich der Verlauf merkt; Seiten wie Einstellungen zählen als Details.
fn from_view(v: MainView) -> MainView {
    match v {
        MainView::TopFiles | MainView::Extensions | MainView::Analysis => v,
        _ => MainView::Details,
    }
}

/// Zurück zu einer Liste: der gemerkte Eintrag, falls es ihn noch gibt, sonst der, der jetzt
/// in derselben Zeile steht (der Blick bleibt an derselben Stelle).
pub(super) fn restore_pick(
    list: &[NodeId],
    selected: Option<NodeId>,
    had_selection: bool,
    row: usize,
) -> Option<NodeId> {
    if let Some(id) = selected.filter(|id| list.contains(id)) {
        return Some(id);
    }
    if !had_selection || list.is_empty() {
        return None;
    }
    Some(list[row.min(list.len() - 1)])
}

/// Liegt `ancestor` über `from`: der direkte Unterordner von `ancestor` auf dem Weg zu `from`.
fn child_on_path(
    store: &dirsize_core::TreeStore,
    ancestor: NodeId,
    from: NodeId,
) -> Option<NodeId> {
    if ancestor == from {
        return None;
    }
    let chain = store.ancestors(from);
    let pos = chain.iter().position(|&id| id == ancestor)?;
    chain
        .get(pos + 1)
        .copied()
        .filter(|&c| store.get(c).is_some_and(|n| !n.is_deleted()))
}

#[cfg(test)]
mod came_from_tests {
    use super::*;
    use std::fs;

    #[test]
    fn going_up_picks_the_folder_one_came_from() {
        let base = std::env::temp_dir().join(format!("k-dirsize-came-from-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a").join("deep").join("deeper")).unwrap();
        fs::create_dir_all(base.join("b")).unwrap();

        let mut vm = ViewModel::default();
        vm.set_audit_log_enabled(false);
        vm.dispatch(Command::ScanSync {
            path: base.clone(),
            options: dirsize_scanner::ScanOptions::default(),
        })
        .unwrap();
        let s = vm.store().unwrap();
        let id = |p: &str| s.find_node_by_path(&base.join(p)).unwrap();
        let (a, deep, deeper) = (id("a"), id("a/deep"), id("a/deep/deeper"));

        assert_eq!(child_on_path(s, a, deep), Some(deep));
        // Several levels up at once (path bar): the child on the way down.
        assert_eq!(child_on_path(s, NodeId::ROOT, deeper), Some(a));
        // Not an ancestor, same folder, going down: nothing to pick.
        assert_eq!(child_on_path(s, id("b"), deep), None);
        assert_eq!(child_on_path(s, a, a), None);
        assert_eq!(child_on_path(s, deep, a), None);
        let _ = fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    #[test]
    fn deleted_selection_falls_back_to_the_same_row() {
        let ids: Vec<NodeId> = (1..=5).map(NodeId).collect();
        // Still there (even if it moved): that one.
        assert_eq!(restore_pick(&ids, Some(ids[3]), true, 1), Some(ids[3]));
        // Gone from the middle: whatever is in its row now (the next one moved up).
        let after: Vec<NodeId> = ids.iter().copied().filter(|&x| x != ids[2]).collect();
        assert_eq!(restore_pick(&after, None, true, 2), Some(ids[3]));
        // The last one gone: the one above it.
        assert_eq!(restore_pick(&ids[..4], None, true, 4), Some(ids[3]));
        // Nothing was selected, or the list is empty: no selection.
        assert_eq!(restore_pick(&ids, None, false, 2), None);
        assert_eq!(restore_pick(&[], None, true, 0), None);
    }
}
