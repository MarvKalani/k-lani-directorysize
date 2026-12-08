use super::*;

pub(super) struct SecondaryPane {
    pub(super) vm: ViewModel,
    pub(super) root_path: PathBuf,
    pub(super) path_input: String,
    pub(super) nav_dir: NodeId,
    pub(super) selected: Option<NodeId>,
    /// Mehrfachauswahl im Ziel-Panel (Strg/Cmd+Klick) für Kopieren/Verschieben/Papierkorb nach links.
    pub(super) marked: HashSet<NodeId>,
    /// Nach Tastaturnavigation die Auswahl in den sichtbaren Bereich scrollen.
    pub(super) scroll_to_sel: bool,
    /// Scroll-Offset & Höhe des sichtbaren Bereichs aus dem letzten Frame.
    pub(super) scroll_y: f32,
    pub(super) view_h: f32,
    /// Zurück/Vor über Pfade (überlebt das Neu-Öffnen des Panels oberhalb der Scan-Wurzel).
    pub(super) history: NavHistory<NavPoint>,
}

/// Tastenzustand für das aktive rechte Panel (Tab wechselt den Fokus wie im MC).
#[derive(Default, Clone, Copy)]
pub(super) struct SecKeys {
    pub(super) up: bool,
    pub(super) down: bool,
    pub(super) pgup: bool,
    pub(super) pgdn: bool,
    pub(super) home: bool,
    pub(super) end: bool,
    pub(super) shift: bool,
    pub(super) enter: bool,
    pub(super) right: bool,
    pub(super) left: bool,
    pub(super) backsp: bool,
    pub(super) space: bool,
    pub(super) insert: bool,
    pub(super) ctrl_a: bool,
    pub(super) esc: bool,
    pub(super) f3: bool,
    pub(super) f4: bool,
    pub(super) f5: bool,
    pub(super) f6: bool,
    pub(super) shift_f6: bool,
    pub(super) f7: bool,
    pub(super) f8: bool,
    pub(super) ctrl_r: bool,
    pub(super) shift_f4: bool,
    pub(super) shift_del: bool,
}

/// Neuer vertikaler Scroll-Offset, damit Zeile `idx` sichtbar ist (None = bereits sichtbar).
pub(super) fn scroll_offset_for_row(idx: usize, pitch: f32, cur: f32, view_h: f32) -> Option<f32> {
    let top = idx as f32 * pitch;
    let bottom = top + pitch;
    if view_h <= 0.0 {
        return None;
    }
    if top < cur {
        Some(top)
    } else if bottom > cur + view_h {
        Some((bottom - view_h).max(0.0))
    } else {
        None
    }
}

/// Aktion, die im rechten Panel ausgelöst und nach dem Zeichnen ausgeführt wird.
pub(super) enum SecondaryOp {
    CopyToLeft(Vec<NodeId>),
    MoveToLeft(Vec<NodeId>),
    Trash(Vec<NodeId>),
    Rename(NodeId),
}

/// Was ein neu geöffnetes rechtes Panel aus den Einstellungen übernimmt.
#[derive(Copy, Clone)]
pub(super) struct PaneSetup {
    pub(super) sort: DefaultSort,
    pub(super) size_mode: SizeMode,
}

impl SecondaryPane {
    pub(super) fn open(
        path: PathBuf,
        opts: &ScanOptions,
        setup: PaneSetup,
    ) -> Result<Self, String> {
        platform::require_scan_access(&path)?;
        let mut vm = ViewModel::default();
        let _ = vm.dispatch(Command::SetSizeMode(setup.size_mode));
        let _ = vm.dispatch(setup.sort.command(setup.size_mode));
        vm.dispatch(Command::ScanSync {
            path: path.clone(),
            options: opts.clone(),
        })?;
        Ok(Self {
            vm,
            path_input: path.to_string_lossy().into_owned(),
            root_path: path,
            nav_dir: NodeId::ROOT,
            selected: None,
            marked: HashSet::new(),
            scroll_to_sel: false,
            scroll_y: 0.0,
            view_h: 0.0,
            history: NavHistory::default(),
        })
    }

    /// Opens the panel on a copy of an existing scan (no disk access), showing folder `dir`.
    pub(super) fn from_store(
        store: dirsize_core::TreeStore,
        dir: NodeId,
        setup: PaneSetup,
    ) -> Self {
        let mut vm = ViewModel::default();
        let _ = vm.dispatch(Command::SetSizeMode(setup.size_mode));
        let _ = vm.dispatch(setup.sort.command(setup.size_mode));
        let root_path = store.root_path().to_path_buf();
        vm.load_store(store);
        let mut sp = Self {
            vm,
            path_input: String::new(),
            root_path,
            nav_dir: dir,
            selected: None,
            marked: HashSet::new(),
            scroll_to_sel: false,
            scroll_y: 0.0,
            view_h: 0.0,
            history: NavHistory::default(),
        };
        sp.path_input = sp.current_dir_path().to_string_lossy().into_owned();
        sp
    }

    pub(super) fn location(&self) -> NavPoint {
        NavPoint::at(&self.root_path, self.current_dir_path())
    }

    /// Merkt den Wechsel zum Ort `to` für Zurück/Vor.
    pub(super) fn record_visit(&mut self, to: NavPoint) {
        let from = self.location();
        self.history.visit(from, &to);
    }

    /// Betritt einen Unterordner des aktuellen Scans (Enter/Doppelklick).
    pub(super) fn enter_dir(&mut self, id: NodeId, select_first: bool) {
        if let Some(to) = self.vm.store().map(|s| s.full_path(id)) {
            self.record_visit(NavPoint::at(&self.root_path.clone(), to));
        }
        self.nav_dir = id;
        self.selected = if select_first {
            self.vm.children_rows(id).first().map(|r| r.id)
        } else {
            None
        };
        self.marked.clear();
        self.scroll_to_sel = select_first;
        self.path_input = self.current_dir_path().to_string_lossy().into_owned();
    }

    /// Ersetzt das Panel durch einen neuen Scan, ohne den Verlauf zu verlieren.
    pub(super) fn replace_with(&mut self, mut new_sp: SecondaryPane, record: bool) {
        if record {
            let to = new_sp.location();
            self.record_visit(to);
        }
        new_sp.history = std::mem::take(&mut self.history);
        *self = new_sp;
    }

    /// Zurück (`forward = false`) bzw. Vor; außerhalb des Scans wird der Ordner neu eingelesen.
    pub(super) fn history_step(
        &mut self,
        forward: bool,
        opts: &ScanOptions,
        setup: PaneSetup,
    ) -> Result<(), String> {
        let cur = self.current_dir_path();
        let here = self.location();
        let target = if forward {
            self.history.forward(here, NavPoint::still_there)
        } else {
            self.history.back(here, NavPoint::still_there)
        };
        let Some(target) = target else {
            return Ok(());
        };
        if self
            .vm
            .store()
            .and_then(|s| s.find_node_by_path(&target.dir))
            .is_none()
        {
            // Außerhalb des aktuellen Scans: frühere Wurzel neu einlesen, dann hinein navigieren.
            let new_sp = SecondaryPane::open(target.scan_root(), opts, setup)?;
            self.replace_with(new_sp, false);
        }
        let in_tree = self.vm.store().and_then(|s| {
            s.find_node_by_path(&target.dir)
                .filter(|&id| s.get(id).is_some_and(|n| n.is_dir() && !n.is_deleted()))
        });
        match in_tree {
            Some(id) => {
                // Den Ordner auswählen, aus dem man kam (wie im Explorer), sonst den ersten Eintrag.
                let came_from = self.vm.store().and_then(|s| {
                    s.find_node_by_path(&cur)
                        .filter(|&c| s.get(c).is_some_and(|n| n.parent == id))
                });
                self.nav_dir = id;
                self.selected =
                    came_from.or_else(|| self.vm.children_rows(id).first().map(|r| r.id));
                self.marked.clear();
                self.scroll_to_sel = true;
                self.path_input = self.current_dir_path().to_string_lossy().into_owned();
            }
            None => {}
        }
        Ok(())
    }

    /// Eine Ebene nach oben; über die Scan-Wurzel hinaus wird der Elternordner neu eingelesen.
    /// Der Ordner, aus dem man kam, bleibt ausgewählt (wie im MC).
    pub(super) fn go_up(&mut self, opts: &ScanOptions, audit_on: PaneSetup) -> Result<(), String> {
        let came_from = self.current_dir_path();
        if self.nav_dir != NodeId::ROOT {
            if let Some(par) = self
                .vm
                .store()
                .and_then(|s| s.get(self.nav_dir))
                .map(|n| n.parent)
                .filter(|p| p.is_some())
            {
                let child = self.nav_dir;
                if let Some(to) = self.vm.store().map(|s| s.full_path(par)) {
                    self.record_visit(NavPoint::at(&self.root_path.clone(), to));
                }
                self.nav_dir = par;
                self.marked.clear();
                self.selected = Some(child);
                self.scroll_to_sel = true;
                self.path_input = self.current_dir_path().to_string_lossy().into_owned();
            }
            return Ok(());
        }
        let Some(par_path) = self.root_path.parent().map(|p| p.to_path_buf()) else {
            return Ok(());
        };
        if par_path == self.root_path {
            return Ok(());
        }
        let mut new_sp = SecondaryPane::open(par_path, opts, audit_on)?;
        new_sp.selected = new_sp
            .vm
            .store()
            .and_then(|s| s.find_node_by_path(&came_from));
        new_sp.scroll_to_sel = new_sp.selected.is_some();
        self.replace_with(new_sp, true);
        Ok(())
    }

    /// Cursor-Anker vor einer Aktion: Zeilenindex + Pfade ab dem Cursor (für den nächsten
    /// verbleibenden Eintrag, falls der Cursor-Eintrag selbst verschoben/gelöscht wird).
    pub(super) fn cursor_anchor(&self) -> Option<(usize, Vec<PathBuf>)> {
        let id = self.selected?;
        let rows = self.vm.children_rows(self.nav_dir);
        let idx = rows.iter().position(|r| r.id == id)?;
        let store = self.vm.store()?;
        let paths = rows[idx..]
            .iter()
            .take(512)
            .map(|r| store.full_path(r.id))
            .collect();
        Some((idx, paths))
    }

    /// Nach Verschieben/Löschen: Cursor auf den nächsten noch vorhandenen Eintrag setzen.
    pub(super) fn restore_cursor(&mut self, anchor: Option<(usize, Vec<PathBuf>)>) {
        let Some((idx, paths)) = anchor else { return };
        if let Some(store) = self.vm.store() {
            let alive = |id: NodeId| store.get(id).map(|n| !n.is_deleted()).unwrap_or(false);
            if self.selected.is_some_and(alive) {
                return; // Cursor-Eintrag existiert noch
            }
            self.selected = paths
                .iter()
                .find_map(|p| store.find_node_by_path(p).filter(|&id| alive(id)));
        }
        if self.selected.is_none() {
            let rows = self.vm.children_rows(self.nav_dir);
            self.selected = rows
                .get(idx.min(rows.len().saturating_sub(1)))
                .map(|r| r.id);
        }
        self.scroll_to_sel = self.selected.is_some();
    }

    /// Markierte Einträge, sonst der Cursor-Eintrag (ohne Wurzel).
    pub(super) fn keyboard_action_ids(&self) -> Vec<NodeId> {
        let mut v: Vec<NodeId> = if self.marked.is_empty() {
            self.selected.into_iter().collect()
        } else {
            self.marked.iter().copied().collect()
        };
        v.retain(|&id| id != NodeId::ROOT);
        v.sort();
        v
    }

    pub(super) fn current_dir_path(&self) -> PathBuf {
        self.vm
            .store()
            .map(|s| s.full_path(self.nav_dir))
            .unwrap_or_else(|| self.root_path.clone())
    }

    pub(super) fn refresh_current(&mut self, opts: &ScanOptions) {
        let cur_path = self.current_dir_path();
        // Ein Refresh vergibt neue NodeIds → Cursor über Pfade wiederfinden.
        let anchor = self.cursor_anchor();
        if let Some(tid) = self.vm.store().and_then(|s| s.find_node_by_path(&cur_path)) {
            let _ = self.vm.dispatch(Command::RefreshSubtree {
                id: tid,
                options: opts.clone(),
            });
            if let Some(new_id) = self.vm.store().and_then(|s| s.find_node_by_path(&cur_path)) {
                self.nav_dir = new_id;
            }
        }
        // NodeIds können nach einem Refresh ungültig/gelöscht sein → Auswahl bereinigen
        if let Some(store) = self.vm.store() {
            self.marked
                .retain(|id| store.get(*id).map(|n| !n.is_deleted()).unwrap_or(false));
            if self
                .selected
                .and_then(|id| store.get(id))
                .map(|n| n.is_deleted())
                .unwrap_or(true)
            {
                self.selected = None;
            }
        }
        self.restore_cursor(anchor);
    }

    /// Auswahl für Aktionen: markierte Einträge, sonst der angeklickte/selektierte Eintrag.
    pub(super) fn action_ids(&self, clicked: NodeId) -> Vec<NodeId> {
        if !self.marked.is_empty() && self.marked.contains(&clicked) {
            let mut v: Vec<NodeId> = self.marked.iter().copied().collect();
            v.sort();
            v
        } else {
            vec![clicked]
        }
    }
}

impl DirectorySizeApp {
    /// Rechtes / unteres Commander-Split-Panel (`F9`), synchron nutzbar als direktes F5/F6-Ziel!
    pub(super) fn show_secondary_pane(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let lang = self.settings.lang;
        let is_de = lang == Lang::De;
        let unit_style = self.settings.size_unit_style;
        let opts = self.scan_options();
        let audit_on = self.pane_setup();

        let mut open_preview_path: Option<PathBuf> = None;
        let mut pin_toggle_path: Option<PathBuf> = None;
        let pinned_right: Vec<PathBuf> = self
            .settings
            .bookmarks
            .iter()
            .map(|b| b.path.clone())
            .collect();
        let tr_pin = self.settings.lang.strings();
        let mut open_edit_path: Option<PathBuf> = None;
        let mut toast: Option<(String, bool)> = None;
        let mut open_ext_path: Option<PathBuf> = None;
        let mut reveal_path: Option<PathBuf> = None;
        let mut sec_op: Option<SecondaryOp> = None;
        let mut swap_panes = false;
        self.sec_pane_rect = Some(ui.available_rect_before_wrap());

        egui::Frame::NONE
            .fill(pal.bg_panel)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                let Some(sp) = self.secondary_pane.as_mut() else {
                    return;
                };
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if is_de { "Rechtes Panel" } else { "Right pane" })
                            .strong()
                            .size(12.0)
                            .color(pal.accent),
                    )
                    .on_hover_text(if is_de {
                        "Tab: Fokus wechseln, F5/F6: nach links kopieren/verschieben"
                    } else {
                        "Tab: switch focus, F5/F6: copy/move to the left"
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button("<->")
                            .on_hover_text(if is_de {
                                "Panels tauschen (Strg+U)"
                            } else {
                                "Swap panes (Ctrl+U)"
                            })
                            .clicked()
                        {
                            swap_panes = true;
                        }
                        if ui
                            .small_button(if is_de { "Aktual." } else { "Refresh" })
                            .clicked()
                        {
                            sp.refresh_current(&opts);
                        }
                        if ui
                            .small_button(if is_de { "Ordner..." } else { "Browse..." })
                            .clicked()
                        {
                            if let Some(p) = pick_folder_dialog(Some(&sp.current_dir_path())) {
                                match SecondaryPane::open(p, &opts, audit_on) {
                                    Ok(new_sp) => sp.replace_with(new_sp, true),
                                    Err(e) => toast = Some((e, true)),
                                }
                            }
                        }
                        // Rechts-nach-links-Layout: zuerst eingefügt = ganz rechts → sichtbar "< > Hoch".
                        if ui.small_button(if is_de { "Hoch" } else { "Up" }).clicked() {
                            if let Err(e) = sp.go_up(&opts, audit_on) {
                                toast = Some((e, true));
                            }
                        }
                        let tr_nav = lang.strings();
                        for (fwd, label, tip, enabled) in [
                            (true, ">", tr_nav.nav_fwd_tip, sp.history.can_forward()),
                            (false, "<", tr_nav.nav_back_tip, sp.history.can_back()),
                        ] {
                            if ui
                                .add_enabled(enabled, egui::Button::new(label).small())
                                .on_hover_text(tip)
                                .clicked()
                            {
                                if let Err(e) = sp.history_step(fwd, &opts, audit_on) {
                                    toast = Some((e, true));
                                }
                            }
                        }
                    });
                });

                ui.horizontal(|ui| {
                    let resp = ui.add(
                        TextEdit::singleline(&mut sp.path_input)
                            .desired_width((ui.available_width() - 56.0).max(120.0)),
                    );
                    if (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                        || ui.small_button("Go").clicked()
                    {
                        let p = PathBuf::from(sp.path_input.trim());
                        if p.is_dir() {
                            match SecondaryPane::open(p, &opts, audit_on) {
                                Ok(new_sp) => sp.replace_with(new_sp, true),
                                Err(e) => toast = Some((e, true)),
                            }
                        } else {
                            toast = Some((
                                if is_de {
                                    format!("Kein Ordner: {}", p.display())
                                } else {
                                    format!("Not a folder: {}", p.display())
                                },
                                true,
                            ));
                        }
                    }
                });
                ui.separator();

                let rows = sp.vm.children_rows(sp.nav_dir);
                let mut enter_dir: Option<NodeId> = None;
                let mut select_id: Option<NodeId> = None;

                let mut sec_scroll = ScrollArea::vertical()
                    .id_salt("secondary_pane_scroll")
                    .auto_shrink([false, false]);
                if std::mem::take(&mut sp.scroll_to_sel) {
                    let pitch = ROW_HEIGHT + ui.spacing().item_spacing.y;
                    if let Some(off) = sp
                        .selected
                        .and_then(|s| rows.iter().position(|r| r.id == s))
                        .and_then(|i| scroll_offset_for_row(i, pitch, sp.scroll_y, sp.view_h))
                    {
                        sec_scroll = sec_scroll.vertical_scroll_offset(off);
                    }
                }
                let sec_out = sec_scroll.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                    let Some(store) = sp.vm.store() else { return };
                    for (off, row) in rows[range.clone()].iter().enumerate() {
                        let idx = range.start + off;
                        let is_marked = sp.marked.contains(&row.id);
                        let is_sel = sp.selected == Some(row.id) || is_marked;
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), ROW_HEIGHT),
                            Sense::click(),
                        );
                        let painter = ui.painter_at(rect);
                        let bg = if is_sel {
                            pal.bg_row_selected
                        } else if resp.hovered() {
                            pal.bg_row_hover
                        } else if idx % 2 == 1 {
                            pal.bg_row_alt
                        } else {
                            Color32::TRANSPARENT
                        };
                        if bg != Color32::TRANSPARENT {
                            painter.rect_filled(rect, CornerRadius::same(3), bg);
                        }
                        if is_marked {
                            painter.rect_filled(
                                Rect::from_min_size(rect.min, Vec2::new(3.0, ROW_HEIGHT)),
                                CornerRadius::same(1),
                                Color32::from_rgb(250, 204, 21),
                            );
                        }

                        let ic_rect = Rect::from_center_size(
                            Pos2::new(rect.left() + 10.0, rect.center().y),
                            Vec2::splat(13.0),
                        );
                        let (ic, ic_col) = if row.is_dir {
                            (Icon::Folder, pal.folder_tint)
                        } else if row.is_symlink {
                            (Icon::Symlink, pal.accent)
                        } else {
                            (Icon::File, pal.text_muted)
                        };
                        paint_icon(&painter, ic_rect, ic, ic_col);

                        let sz_w = 82.0;
                        let name_x = rect.left() + 22.0;
                        let name_max = (rect.right() - sz_w - 6.0).max(name_x + 40.0);
                        let clip = Rect::from_min_max(
                            Pos2::new(name_x, rect.top()),
                            Pos2::new(name_max, rect.bottom()),
                        );
                        let nm = store.name_lossy(row.id);
                        let nm_font = FontId::proportional(12.5);
                        let (shown_nm, nm_truncated) = elide_middle_keep_ext(
                            &painter,
                            nm.as_ref(),
                            &nm_font,
                            name_max - name_x,
                        );
                        let resp = if nm_truncated {
                            resp.on_hover_text(nm.as_ref())
                        } else {
                            resp
                        };
                        painter.with_clip_rect(clip).text(
                            Pos2::new(name_x, rect.center().y),
                            Align2::LEFT_CENTER,
                            shown_nm,
                            nm_font,
                            if row.is_dir {
                                pal.text_primary
                            } else {
                                pal.text_secondary
                            },
                        );
                        painter.text(
                            Pos2::new(rect.right() - 6.0, rect.center().y),
                            Align2::RIGHT_CENTER,
                            format_size_locale(row.allocated_size, unit_style, lang),
                            FontId::monospace(11.5),
                            pal.text_secondary,
                        );

                        if resp.double_clicked() {
                            if row.is_dir {
                                enter_dir = Some(row.id);
                            } else {
                                open_preview_path = Some(store.full_path(row.id));
                            }
                        } else if resp.clicked() {
                            let multi = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                            if multi {
                                if !sp.marked.remove(&row.id) {
                                    sp.marked.insert(row.id);
                                }
                            } else {
                                sp.marked.clear();
                            }
                            select_id = Some(row.id);
                        }

                        let act_ids = sp.action_ids(row.id);
                        let n_act = act_ids.len();
                        resp.context_menu(|ui| {
                            let cnt_pfx = if n_act > 1 {
                                format!("{n_act}× ")
                            } else {
                                String::new()
                            };
                            if ui
                                .button(
                                    RichText::new(format!(
                                        "{cnt_pfx}{}",
                                        if is_de {
                                            "<- Nach links kopieren"
                                        } else {
                                            "<- Copy to left pane"
                                        }
                                    ))
                                    .color(pal.accent),
                                )
                                .clicked()
                            {
                                sec_op = Some(SecondaryOp::CopyToLeft(act_ids.clone()));
                                ui.close();
                            }
                            if ui
                                .button(
                                    RichText::new(format!(
                                        "{cnt_pfx}{}",
                                        if is_de {
                                            "<- Nach links verschieben"
                                        } else {
                                            "<- Move to left pane"
                                        }
                                    ))
                                    .color(pal.success),
                                )
                                .clicked()
                            {
                                sec_op = Some(SecondaryOp::MoveToLeft(act_ids.clone()));
                                ui.close();
                            }
                            ui.separator();
                            if !row.is_dir {
                                if ui
                                    .button(if is_de { "Vorschau" } else { "Preview" })
                                    .clicked()
                                {
                                    open_preview_path = Some(store.full_path(row.id));
                                    ui.close();
                                }
                                if ui
                                    .button(if is_de {
                                        "Bearbeiten im Notepad"
                                    } else {
                                        "Edit in Notepad"
                                    })
                                    .clicked()
                                {
                                    open_edit_path = Some(store.full_path(row.id));
                                    ui.close();
                                }
                                if ui
                                    .button(if is_de {
                                        "Mit Standardprogramm öffnen"
                                    } else {
                                        "Open with default app"
                                    })
                                    .clicked()
                                {
                                    open_ext_path = Some(store.full_path(row.id));
                                    ui.close();
                                }
                            }
                            if ui
                                .button(if is_de {
                                    "Im Dateimanager zeigen"
                                } else {
                                    "Show in file manager"
                                })
                                .clicked()
                            {
                                reveal_path = Some(store.full_path(row.id));
                                ui.close();
                            }
                            if row.is_dir && n_act == 1 {
                                let fp = store.full_path(row.id);
                                let lbl = if pinned_right.contains(&fp) {
                                    tr_pin.ctx_unpin
                                } else {
                                    tr_pin.ctx_pin
                                };
                                if ui.button(lbl).clicked() {
                                    pin_toggle_path = Some(fp);
                                    ui.close();
                                }
                            }
                            if n_act == 1
                                && row.id != NodeId::ROOT
                                && ui
                                    .button(if is_de { "Umbenennen" } else { "Rename" })
                                    .clicked()
                            {
                                sec_op = Some(SecondaryOp::Rename(row.id));
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(
                                    RichText::new(format!(
                                        "{cnt_pfx}{}",
                                        if is_de {
                                            "In den Papierkorb"
                                        } else {
                                            "Move to trash"
                                        }
                                    ))
                                    .color(pal.danger),
                                )
                                .clicked()
                            {
                                sec_op = Some(SecondaryOp::Trash(act_ids.clone()));
                                ui.close();
                            }
                        });
                    }
                });

                sp.scroll_y = sec_out.state.clamped_offset().y;
                sp.view_h = sec_out.inner_rect.height();
                if let Some(id) = select_id {
                    sp.selected = Some(id);
                }
                if let Some(dir_id) = enter_dir {
                    sp.enter_dir(dir_id, false);
                }
            });

        if let Some(t) = toast {
            self.status_toast = Some(t);
        }
        if let Some(p) = pin_toggle_path {
            self.toggle_pin(p);
        }
        if let Some(p) = open_preview_path {
            match read_file_preview(&p, 64 * 1024) {
                Ok(prev) => self.preview_modal = Some((prev, None)),
                Err(e) => self.status_toast = Some((e, true)),
            }
        }
        if let Some(p) = open_edit_path {
            self.open_editor_path(p, None);
        }
        if let Some(p) = open_ext_path {
            if let Err(e) = open_path_externally(&p) {
                self.status_toast = Some((e, true));
            }
        }
        if let Some(p) = reveal_path {
            if let Err(e) = open_in_file_manager(&p) {
                self.status_toast = Some((e, true));
            }
        }
        if let Some(op) = sec_op {
            self.run_secondary_op(op);
        }
        if swap_panes {
            self.swap_panes();
        }
    }
}
