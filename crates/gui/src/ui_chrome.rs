use super::*;

impl DirectorySizeApp {
    pub(super) fn show_top_bar(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let tr = self.settings.lang.strings();
        let mut settings_changed = false;

        egui::Panel::top("top_bar")
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg_panel)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (logo_rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    paint_icon(ui.painter(), logo_rect, Icon::FolderOpen, pal.accent);
                    ui.label(
                        RichText::new("k-dirsize")
                            .strong()
                            .size(15.0)
                            .color(pal.text_primary),
                    );
                    if self.expert
                        && ui
                            .button(self.settings.lang.text("Einfache Ansicht", "Simple view"))
                            .clicked()
                    {
                        self.enter_guide();
                    }
                    ui.add_space(6.0);

                    // Reserve the controls first and give the path field the remaining width.
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let lang = self.settings.lang;
                        ui.menu_button("•••", |ui| {
                            for (view, icon, label, tip) in [
                                (
                                    MainView::Settings,
                                    Icon::Settings,
                                    lang.text("Einstellungen…", "Settings…"),
                                    tr.settings_tip,
                                ),
                                (
                                    MainView::Log,
                                    Icon::History,
                                    lang.text("Aktionsprotokoll", "Action log"),
                                    tr.log_tip,
                                ),
                            ] {
                                if icon_text_button(
                                    ui,
                                    icon,
                                    label,
                                    pal.text_secondary,
                                    pal.text_primary,
                                    pal.bg_panel,
                                    pal.bg_panel,
                                    Some(tip),
                                )
                                .clicked()
                                {
                                    self.toggle_side_view(view);
                                    ui.close();
                                }
                            }
                            if ui
                                .selectable_label(self.dual_pane, "Commander  (F9)")
                                .clicked()
                            {
                                self.toggle_dual_pane();
                                ui.close();
                            }
                            if ui
                                .checkbox(
                                    &mut self.settings.one_file_system,
                                    lang.text("Nur dieses Dateisystem", "Stay on this filesystem"),
                                )
                                .on_hover_text(tr.one_fs_tip)
                                .changed()
                            {
                                settings_changed = true;
                            }
                            ui.menu_button(lang.text("Darstellung", "Appearance"), |ui| {
                                ui.horizontal(|ui| {
                                    if icon_only_button(
                                        ui,
                                        if self.settings.dark_mode {
                                            Icon::Sun
                                        } else {
                                            Icon::Moon
                                        },
                                        pal.text_primary,
                                        pal,
                                        true,
                                        tr.theme_tip,
                                    )
                                    .clicked()
                                    {
                                        self.settings.dark_mode = !self.settings.dark_mode;
                                        settings_changed = true;
                                    }
                                    if icon_text_button(
                                        ui,
                                        Icon::Globe,
                                        lang.code(),
                                        pal.text_secondary,
                                        pal.text_primary,
                                        pal.bg_panel,
                                        pal.border,
                                        Some(tr.lang_tip),
                                    )
                                    .clicked()
                                    {
                                        self.settings.lang = lang.toggle();
                                        settings_changed = true;
                                    }
                                });
                                let z = self.settings.ui_zoom;
                                ui.horizontal(|ui| {
                                    let out = icon_only_button(
                                        ui,
                                        Icon::Minus,
                                        pal.text_primary,
                                        pal,
                                        z > zoom::MIN,
                                        tr.zoom_out_tip,
                                    )
                                    .clicked();
                                    let reset = ui
                                        .button(format!("{z} %"))
                                        .on_hover_text(tr.zoom_reset)
                                        .clicked();
                                    let enlarge = icon_only_button(
                                        ui,
                                        Icon::Plus,
                                        pal.text_primary,
                                        pal,
                                        z < zoom::MAX,
                                        tr.zoom_in_tip,
                                    )
                                    .clicked();
                                    if out || reset || enlarge {
                                        self.set_ui_zoom(
                                            ui.ctx(),
                                            if reset {
                                                zoom::DEFAULT
                                            } else {
                                                zoom::step(z, enlarge)
                                            },
                                        );
                                    }
                                });
                            });
                            if !platform::MAC_APP_STORE {
                                ui.separator();
                                if ui
                                    .button(
                                        lang.text("Auf Ko-fi unterstützen ↗", "Support on Ko-fi ↗"),
                                    )
                                    .clicked()
                                {
                                    if let Err(e) = platform::open_url(dirsize_core::KO_FI_URL) {
                                        self.status_toast = Some((e, true));
                                    }
                                    ui.close();
                                }
                            }
                        })
                        .response
                        .on_hover_text(lang.text("Menü", "Menu"));
                        if self.size_tree_active() {
                            self.show_places_menu(ui);
                        }
                        if self.vm.is_busy() {
                            let paused = self.vm.scan_paused();
                            if icon_text_button(
                                ui,
                                Icon::Stop,
                                tr.stop,
                                Color32::WHITE,
                                Color32::WHITE,
                                pal.danger,
                                pal.danger,
                                None,
                            )
                            .clicked()
                            {
                                self.vm.cancel_active_job();
                            }
                            if icon_text_button(
                                ui,
                                if paused { Icon::Play } else { Icon::Pause },
                                if paused { tr.resume } else { tr.pause },
                                pal.text_primary,
                                pal.text_primary,
                                pal.bar_track,
                                pal.bar_track,
                                None,
                            )
                            .clicked()
                            {
                                self.vm.set_scan_paused(!paused);
                            }
                        } else if icon_text_button(
                            ui,
                            Icon::Scan,
                            tr.scan,
                            pal.on_accent,
                            pal.on_accent,
                            pal.accent,
                            pal.accent,
                            None,
                        )
                        .clicked()
                        {
                            let p = PathBuf::from(self.path_input.trim());
                            self.start_scan(p);
                        }

                        if icon_text_button(
                            ui,
                            Icon::Folder,
                            tr.browse_folder,
                            pal.folder_tint,
                            pal.text_primary,
                            pal.bg_elevated,
                            pal.border,
                            None,
                        )
                        .clicked()
                        {
                            let cur = PathBuf::from(self.path_input.trim());
                            if let Some(picked) = pick_folder_dialog(Some(&cur)) {
                                self.start_scan(picked);
                            }
                        }

                        let path_id = path_field_id();
                        let path_hint = if platform::MAC_APP_STORE {
                            tr.browse_folder
                        } else {
                            tr.path_hint
                        };
                        let path_resp = ui.add(
                            TextEdit::singleline(&mut self.path_input)
                                .id(path_id)
                                .desired_width(ui.available_width().max(140.0))
                                .hint_text(path_hint),
                        );
                        path_resp.clone().on_hover_text(tr.path_tip);
                        if path_resp.changed() {
                            self.path_suggestions.clear();
                        }
                        if std::mem::take(&mut self.pending_path_complete) && path_resp.has_focus()
                        {
                            let c = path_complete::complete(&self.path_input);
                            self.path_input = c.text;
                            self.path_suggestions = c.candidates;
                            self.focus_path = Some(false);
                        }
                        if let Some(select_all) = self.focus_path.take() {
                            path_resp.request_focus();
                            let len = self.path_input.chars().count();
                            let mut st =
                                TextEdit::load_state(ui.ctx(), path_id).unwrap_or_default();
                            st.cursor.set_char_range(Some(
                                egui::text_selection::CCursorRange::two(
                                    egui::text::CCursor::new(if select_all { 0 } else { len }),
                                    egui::text::CCursor::new(len),
                                ),
                            ));
                            st.store(ui.ctx(), path_id);
                        }
                        if path_resp.has_focus() && !self.path_suggestions.is_empty() {
                            let mut picked: Option<String> = None;
                            egui::Area::new(egui::Id::unique("path_suggestions"))
                                .order(egui::Order::Foreground)
                                .fixed_pos(path_resp.rect.left_bottom() + Vec2::new(0.0, 2.0))
                                .show(ui.ctx(), |ui| {
                                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                                        ui.set_min_width(path_resp.rect.width());
                                        for name in self.path_suggestions.iter().take(14) {
                                            let resp = ui.add(
                                                egui::Button::new(name.as_str())
                                                    .frame(false)
                                                    .min_size(Vec2::new(
                                                        path_resp.rect.width() - 12.0,
                                                        0.0,
                                                    )),
                                            );
                                            // Vor dem Klick fokussiert lassen, sonst verliert das Feld den Fokus.
                                            if resp.is_pointer_button_down_on() || resp.clicked() {
                                                picked = Some(name.clone());
                                            }
                                        }
                                        if self.path_suggestions.len() > 14 {
                                            ui.label(
                                                RichText::new(format!(
                                                    "… +{}",
                                                    self.path_suggestions.len() - 14
                                                ))
                                                .color(pal.text_muted),
                                            );
                                        }
                                    });
                                });
                            if let Some(name) = picked {
                                self.path_input = path_complete::pick(&self.path_input, &name);
                                self.path_suggestions.clear();
                                self.focus_path = Some(false);
                            }
                        }
                        if path_resp.lost_focus() {
                            self.path_suggestions.clear();
                            if ui.input(|i| i.key_pressed(Key::Escape)) {
                                // Esc verwirft die Eingabe (wie in der Explorer-Adressleiste).
                                if let Some(root) =
                                    self.vm.store().map(|s| s.root_path().to_path_buf())
                                {
                                    self.path_input = root.to_string_lossy().into_owned();
                                }
                            }
                        }
                        if path_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            self.open_typed_path();
                        }
                    });
                });

                #[cfg(windows)]
                if !self.running_as_admin {
                    self.show_admin_scan_option(ui);
                }

                // Live-Scan-Fortschrittsbalken mit % (erscheint nur während aktivem Scan/Refresh)
                if let Some((prog, elapsed)) = self.vm.active_scan_progress() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let ratio = prog.progress_ratio();
                        let pct = (ratio * 100.0).round() as u32;
                        let files = prog.files.load(Ordering::Relaxed);
                        let dirs = prog.dirs.load(Ordering::Relaxed);
                        let alloc = prog.allocated_bytes.load(Ordering::Relaxed);

                        let bar_size = Vec2::new(180.0, 16.0);
                        let (bar_rect, _) = ui.allocate_exact_size(bar_size, Sense::hover());
                        let p = ui.painter();
                        p.rect_filled(bar_rect, CornerRadius::ZERO, pal.bar_track);
                        let fill_w = (bar_rect.width() * ratio.clamp(0.0, 1.0)).max(3.0);
                        p.rect_filled(
                            Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_rect.height())),
                            CornerRadius::ZERO,
                            pal.accent,
                        );
                        p.rect_stroke(
                            bar_rect,
                            CornerRadius::ZERO,
                            Stroke::new(1.0, pal.border),
                            egui::StrokeKind::Inside,
                        );
                        p.text(
                            bar_rect.center(),
                            Align2::CENTER_CENTER,
                            format!("{pct}%"),
                            FontId::proportional(11.0),
                            if ratio > 0.45 {
                                pal.on_accent
                            } else {
                                pal.text_primary
                            },
                        );

                        let paused = prog.is_paused();
                        let resp = ui.label(
                            RichText::new(format!(
                                "{}… {} {}, {} {}, {} ({})",
                                if paused {
                                    tr.scan_paused
                                } else {
                                    tr.scanning_label
                                },
                                format_int_locale(files, self.settings.lang),
                                tr.files_unit,
                                format_int_locale(dirs, self.settings.lang),
                                tr.dirs_unit,
                                self.fmt_size(alloc),
                                if elapsed.as_secs() >= 10 {
                                    format!("{:.0} s", elapsed.as_secs_f64())
                                } else {
                                    format!("{:.0} ms", elapsed.as_secs_f64() * 1000.0)
                                }
                            ))
                            .size(12.0)
                            .color(pal.text_secondary),
                        );
                        if self.vm.is_live_partial() {
                            resp.on_hover_text(tr.live_partial_hint);
                        }
                    });
                }
            });

        if settings_changed {
            self.save_settings();
        }
    }

    #[cfg(windows)]
    fn show_admin_scan_option(&mut self, ui: &mut egui::Ui) {
        let (label, tip, hint, cancelled, failed) = match self.settings.lang {
            Lang::De => (
                "Als Administrator öffnen",
                "Den Pfad in einem neuen Fenster mit Adminrechten scannen.",
                "Mit Adminrechten kann der automatische Scan ganze lokale NTFS-Laufwerke deutlich schneller einlesen.",
                "Adminstart abgebrochen.",
                "Adminstart fehlgeschlagen.",
            ),
            Lang::En => (
                "Open as administrator",
                "Scan this path in a new window with administrator privileges.",
                "With administrator privileges, automatic scans of entire local NTFS drives can be much faster.",
                "Administrator launch cancelled.",
                "Could not open administrator window.",
            ),
        };
        ui.horizontal_wrapped(|ui| {
            let input = self.path_input.trim();
            if ui
                .add_enabled(!input.is_empty(), egui::Button::new(label))
                .on_hover_text(tip)
                .clicked()
            {
                let path = path_complete::expand_home(input);
                match windows_admin::open_scan(&path) {
                    Ok(true) => {}
                    Ok(false) => self.status_toast = Some((cancelled.into(), false)),
                    Err(error) => self.status_toast = Some((format!("{failed} {error}"), true)),
                }
            }
            ui.label(RichText::new(hint).color(self.palette.text_secondary));
        });
    }

    pub(super) fn show_scan_navigation(&mut self, ui: &mut egui::Ui) {
        if self.vm.store().is_none() {
            return;
        }
        let lang = self.settings.lang;
        let tr = lang.strings();
        let details = if self.settings.size_tree && !self.dual_pane {
            lang.text("Größenbaum", "Size tree")
        } else {
            tr.tab_details
        };
        egui::Panel::top("scan_navigation")
            .frame(
                egui::Frame::NONE
                    .fill(self.palette.bg_panel)
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(lang.text("Ansicht", "View")).color(self.palette.text_muted),
                    );
                    for (view, label) in [
                        (MainView::Details, details),
                        (MainView::Ring, "Ring"),
                        (MainView::TopFiles, tr.tab_top_files),
                        (MainView::Extensions, tr.tab_extensions),
                    ] {
                        if ui
                            .selectable_value(&mut self.main_view, view, label)
                            .changed()
                            && matches!(view, MainView::Ring | MainView::Details)
                            && matches!(
                                self.settings.start_view,
                                StartView::Ring | StartView::Folders
                            )
                        {
                            self.settings.start_view = if view == MainView::Ring {
                                StartView::Ring
                            } else {
                                StartView::Folders
                            };
                            self.save_settings();
                        }
                    }
                    ui.separator();
                    ui.label(
                        RichText::new(lang.text("Werkzeuge", "Tools"))
                            .color(self.palette.text_muted),
                    );
                    ui.selectable_value(&mut self.main_view, MainView::Cleanup, tr.tab_cleanup);
                    ui.selectable_value(
                        &mut self.main_view,
                        MainView::Analysis,
                        lang.text("Duplikate & Berichte", "Duplicates & reports"),
                    );
                    if ui
                        .add_enabled(
                            !self.vm.is_busy(),
                            egui::Button::selectable(
                                false,
                                lang.text("Fotoanalyse", "Photo analysis"),
                            ),
                        )
                        .clicked()
                    {
                        self.open_photo_comparison(ui.ctx());
                    }
                    ui.selectable_value(&mut self.main_view, MainView::Hardlinks, "Hardlinks");
                });
            });
    }

    /// Linke Navigation der klassischen Ansicht:
    /// Oben = Verzeichnisbaum mit Größenbalken (steuert den rechten Bereich),
    /// Unten = Laufwerke-Tabelle (Name | Gesamt | Frei | % Frei).
    pub(super) fn show_left_navbar(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let unit_style = self.settings.size_unit_style;
        let percent_mode = self.settings.percent_mode;
        let settings_snap = self.settings.clone();

        enum NavAction {
            SelectDir(NodeId),
            ToggleDir(NodeId),
            Refresh(NodeId),
            ToggleMultiSelect(NodeId),
            Trash(NodeId),
            Permanent(NodeId),
            Open(NodeId),
            CopyPath(NodeId),
            ScanMount(PathBuf),
            TogglePin(PathBuf),
            QuickOpen(PathBuf),
            QuickOpenRight(PathBuf),
            QuickMove(usize, usize),
        }
        let mut action: Option<NavAction> = None;
        let pinned: Vec<PathBuf> = self
            .settings
            .bookmarks
            .iter()
            .map(|b| b.path.clone())
            .collect();
        let show_qa = self.settings.show_quick_access;

        egui::Panel::left("nav_sidebar")
            .resizable(true)
            .default_size(325.0)
            .min_size(230.0)
            .max_size(560.0)
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg_panel)
                    .inner_margin(egui::Margin::same(8))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                let total_h = ui.available_height();
                let drives_h = ((self.mounts.len() as f32 * 23.0) + 52.0).clamp(115.0, 210.0);
                let qa_h = if show_qa {
                    ((pinned.len().max(1) as f32 * 23.0) + 34.0).clamp(58.0, 190.0)
                } else {
                    0.0
                };
                let tree_h = (total_h - drives_h - qa_h - 14.0).max(120.0);

                // --- OBERER TEIL: Verzeichnisbaum-Navbar ---
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr.nav_tree_title)
                            .strong()
                            .size(12.5)
                            .color(pal.text_secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("3").on_hover_text(tr.depth_3_tip).clicked() {
                            let _ = self.vm.dispatch(Command::ExpandToDepth(3));
                        }
                        if ui.small_button("2").on_hover_text(tr.depth_2_tip).clicked() {
                            let _ = self.vm.dispatch(Command::ExpandToDepth(2));
                        }
                        if ui.small_button("1").on_hover_text(tr.depth_1_tip).clicked() {
                            let _ = self.vm.dispatch(Command::ExpandToDepth(1));
                        }
                    });
                });
                ui.add_space(4.0);

                let nav_rows = self.vm.large_nav_dir_rows(self.min_size(), self.nav_dir);
                let cur_nav = self.nav_dir;

                ui.allocate_ui(Vec2::new(ui.available_width(), tree_h), |ui| {
                    if nav_rows.is_empty() {
                        ui.label(RichText::new("—").size(12.0).color(pal.text_muted));
                        return;
                    }

                    ScrollArea::vertical()
                        .id_salt("nav_dir_tree_scroll")
                        .auto_shrink([false, false])
                        .show_rows(ui, NAV_ROW_HEIGHT, nav_rows.len(), |ui, range| {
                            let store = self.vm.store().unwrap();
                            for row in &nav_rows[range] {
                                let is_active = row.id == cur_nav;
                                let is_marked = self.multi_selected.contains(&row.id);
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), NAV_ROW_HEIGHT),
                                    Sense::click_and_drag(),
                                );

                                if row.id != NodeId::ROOT
                                    && resp.drag_started_by(egui::PointerButton::Primary)
                                {
                                    resp.dnd_set_drag_payload(ui_basket::CollectDrag(vec![
                                        store.full_path(row.id)
                                    ]));
                                }
                                let collected = !self.basket.is_empty()
                                    && self.basket.mark(&store.full_path(row.id))
                                        != basket::BasketMark::None;
                                let painter = ui.painter_at(rect);
                                if is_active || is_marked {
                                    painter.rect_filled(
                                        rect,
                                        CornerRadius::ZERO,
                                        pal.bg_row_selected,
                                    );
                                    if is_marked && self.multi_selected.len() > 1 {
                                        painter.rect_stroke(
                                            rect,
                                            CornerRadius::ZERO,
                                            Stroke::new(1.0, pal.accent),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                } else if resp.hovered() {
                                    painter.rect_filled(rect, CornerRadius::ZERO, pal.bg_row_hover);
                                }

                                let indent = (row.depth as f32 * 13.0).min(120.0);
                                let chev_x = rect.left() + 3.0 + indent;
                                let chev_rect = Rect::from_min_size(
                                    Pos2::new(chev_x, rect.top()),
                                    Vec2::new(14.0, NAV_ROW_HEIGHT),
                                );

                                if row.has_children {
                                    paint_icon(
                                        &painter,
                                        Rect::from_center_size(
                                            chev_rect.center(),
                                            Vec2::splat(11.5),
                                        ),
                                        if row.is_expanded {
                                            Icon::ChevronDown
                                        } else {
                                            Icon::ChevronRight
                                        },
                                        pal.text_secondary,
                                    );
                                }

                                let icon_rect = Rect::from_center_size(
                                    Pos2::new(chev_x + 20.0, rect.center().y),
                                    Vec2::splat(13.5),
                                );
                                paint_icon(
                                    &painter,
                                    icon_rect,
                                    if row.is_expanded {
                                        Icon::FolderOpen
                                    } else {
                                        Icon::Folder
                                    },
                                    pal.folder_tint,
                                );

                                // Größenbalken in der linken Navigation:
                                // Dezenter Heatmap-Balken direkt hinter [Größe] + Ordnername!
                                let content_x = chev_x + 30.0;
                                let content_max = (rect.right() - 4.0).max(content_x + 20.0);
                                let ratio = row.percent_of_parent.clamp(0.0, 1.0);
                                if row.depth > 0 && ratio > 0.002 {
                                    let bar_w = ((content_max - content_x) * ratio).max(3.0);
                                    let (fill_c, line_c) = inline_bar_colors(ratio, &settings_snap);
                                    painter.rect_filled(
                                        Rect::from_min_max(
                                            Pos2::new(content_x - 2.0, rect.top() + 2.0),
                                            Pos2::new(
                                                (content_x - 2.0 + bar_w).min(content_max),
                                                rect.bottom() - 2.0,
                                            ),
                                        ),
                                        CornerRadius::ZERO,
                                        fill_c,
                                    );
                                    painter.rect_filled(
                                        Rect::from_min_max(
                                            Pos2::new(content_x - 2.0, rect.bottom() - 3.0),
                                            Pos2::new(
                                                (content_x - 2.0 + bar_w).min(content_max),
                                                rect.bottom() - 1.5,
                                            ),
                                        ),
                                        CornerRadius::same(1),
                                        line_c,
                                    );
                                }

                                let sz = match percent_mode {
                                    SizeMode::Allocated => row.allocated_size,
                                    SizeMode::Logical => row.logical_size,
                                };
                                let sz_str = format_size_locale(sz, unit_style, lang);
                                let sz_col_w = 64.0f32;
                                let clip = Rect::from_min_max(
                                    Pos2::new(content_x, rect.top()),
                                    Pos2::new(content_max, rect.bottom()),
                                );
                                let cp = painter.with_clip_rect(clip);
                                cp.text(
                                    Pos2::new(content_x + sz_col_w - 4.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    sz_str,
                                    FontId::proportional(11.5),
                                    if collected {
                                        pal.text_muted
                                    } else if is_active {
                                        pal.accent
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                let excluded = store.is_excluded(row.id);
                                let tree_name = if collected {
                                    format!("✓ {}", store.name_lossy(row.id))
                                } else if excluded {
                                    format!("{} · {}", store.name_lossy(row.id), tr.excluded_tag)
                                } else {
                                    store.name_lossy(row.id).into_owned()
                                };
                                cp.text(
                                    Pos2::new(content_x + sz_col_w + 3.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    tree_name,
                                    FontId::proportional(12.5),
                                    if excluded || collected {
                                        pal.text_muted
                                    } else if is_active {
                                        pal.text_primary
                                    } else {
                                        pal.text_secondary
                                    },
                                );

                                if resp.double_clicked() && row.has_children {
                                    action = Some(NavAction::ToggleDir(row.id));
                                } else if resp.clicked() {
                                    let ctrl =
                                        ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                                    let hit_chev = resp
                                        .interact_pointer_pos()
                                        .map(|p| chev_rect.expand(4.0).contains(p))
                                        .unwrap_or(false);
                                    if ctrl && row.id != NodeId::ROOT {
                                        action = Some(NavAction::ToggleMultiSelect(row.id));
                                    } else if hit_chev && row.has_children {
                                        action = Some(NavAction::ToggleDir(row.id));
                                    } else {
                                        action = Some(NavAction::SelectDir(row.id));
                                    }
                                }

                                resp.context_menu(|ui| {
                                    let nm = store.name_lossy(row.id);
                                    ui.label(RichText::new(nm.as_ref()).strong());
                                    ui.separator();
                                    if ui.button(tr.ctx_refresh).clicked() {
                                        action = Some(NavAction::Refresh(row.id));
                                        ui.close();
                                    }
                                    if row.has_children
                                        && ui
                                            .button(if row.is_expanded {
                                                tr.ctx_collapse
                                            } else {
                                                tr.ctx_expand
                                            })
                                            .clicked()
                                    {
                                        action = Some(NavAction::ToggleDir(row.id));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui.button(tr.ctx_open).clicked() {
                                        action = Some(NavAction::Open(row.id));
                                        ui.close();
                                    }
                                    if ui.button(tr.ctx_copy).clicked() {
                                        action = Some(NavAction::CopyPath(row.id));
                                        ui.close();
                                    }
                                    let fp = store.full_path(row.id);
                                    let pin_lbl = if pinned.contains(&fp) {
                                        tr.ctx_unpin
                                    } else {
                                        tr.ctx_pin
                                    };
                                    if ui.button(pin_lbl).clicked() {
                                        action = Some(NavAction::TogglePin(fp));
                                        ui.close();
                                    }
                                    if row.id != NodeId::ROOT {
                                        ui.separator();
                                        if ui.button(tr.ctx_trash).clicked() {
                                            action = Some(NavAction::Trash(row.id));
                                            ui.close();
                                        }
                                        if ui
                                            .button(
                                                RichText::new(tr.ctx_permanent).color(pal.danger),
                                            )
                                            .clicked()
                                        {
                                            action = Some(NavAction::Permanent(row.id));
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        });
                });

                ui.separator();

                // --- MITTE: Schnellzugriff (angeheftete Ordner, per Drag sortierbar) ---
                if show_qa {
                    ui.label(
                        RichText::new(tr.qa_title)
                            .strong()
                            .size(12.0)
                            .color(pal.text_secondary),
                    );
                    ui.add_space(2.0);
                    if pinned.is_empty() {
                        ui.label(
                            RichText::new(tr.qa_empty_hint)
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                    } else {
                        let cur_path = self.vm.store().map(|s| s.full_path(self.nav_dir));
                        let labels: Vec<String> = self
                            .settings
                            .bookmarks
                            .iter()
                            .map(|b| b.label.clone())
                            .collect();
                        let dual = self.dual_pane;
                        let mut drag = self.qa_drag;
                        ScrollArea::vertical()
                            .id_salt("quick_access_scroll")
                            .max_height(qa_h - 26.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                let mut rects: Vec<Rect> = Vec::with_capacity(pinned.len());
                                let n = pinned.len();
                                for (i, path) in pinned.iter().enumerate() {
                                    let (r, resp) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), 22.0),
                                        Sense::click_and_drag(),
                                    );
                                    rects.push(r);
                                    let p = ui.painter_at(r);
                                    let is_cur = cur_path.as_deref() == Some(path.as_path());
                                    let exists = path.is_dir();
                                    if is_cur {
                                        p.rect_filled(r, CornerRadius::ZERO, pal.bg_row_selected);
                                    } else if resp.hovered() || drag == Some(i) {
                                        p.rect_filled(r, CornerRadius::ZERO, pal.bg_row_hover);
                                    }
                                    paint_icon(
                                        &p,
                                        Rect::from_center_size(
                                            Pos2::new(r.left() + 9.0, r.center().y),
                                            Vec2::splat(13.0),
                                        ),
                                        Icon::Folder,
                                        if is_cur {
                                            pal.accent
                                        } else {
                                            pal.text_secondary
                                        },
                                    );
                                    p.with_clip_rect(r.shrink2(Vec2::new(4.0, 0.0))).text(
                                        Pos2::new(r.left() + 19.0, r.center().y),
                                        Align2::LEFT_CENTER,
                                        &labels[i],
                                        FontId::proportional(11.5),
                                        if exists {
                                            pal.text_primary
                                        } else {
                                            pal.text_muted
                                        },
                                    );
                                    if resp.drag_started() {
                                        drag = Some(i);
                                    }
                                    let resp = resp.on_hover_text(path.to_string_lossy().as_ref());
                                    if resp.clicked() {
                                        action = Some(NavAction::QuickOpen(path.clone()));
                                    }
                                    resp.context_menu(|ui| {
                                        ui.label(RichText::new(&labels[i]).strong());
                                        ui.separator();
                                        if ui.button(tr.qa_open).clicked() {
                                            action = Some(NavAction::QuickOpen(path.clone()));
                                            ui.close();
                                        }
                                        if dual && ui.button(tr.qa_open_right).clicked() {
                                            action = Some(NavAction::QuickOpenRight(path.clone()));
                                            ui.close();
                                        }
                                        ui.separator();
                                        if i > 0 && ui.button(tr.qa_move_up).clicked() {
                                            action = Some(NavAction::QuickMove(i, i - 1));
                                            ui.close();
                                        }
                                        if i + 1 < n && ui.button(tr.qa_move_down).clicked() {
                                            action = Some(NavAction::QuickMove(i, i + 2));
                                            ui.close();
                                        }
                                        if ui
                                            .button(RichText::new(tr.ctx_unpin).color(pal.danger))
                                            .clicked()
                                        {
                                            action = Some(NavAction::TogglePin(path.clone()));
                                            ui.close();
                                        }
                                    });
                                }
                                // Drag & Drop: Einfügelinie zeigen, beim Loslassen umsortieren.
                                if let Some(from) = drag {
                                    if let Some(pos) = ui.ctx().pointer_interact_pos() {
                                        let to = rects
                                            .iter()
                                            .position(|r| pos.y < r.center().y)
                                            .unwrap_or(rects.len());
                                        if to != from && to != from + 1 {
                                            let y = rects
                                                .get(to)
                                                .map(|r| r.top())
                                                .or_else(|| rects.last().map(|r| r.bottom()))
                                                .unwrap_or(0.0);
                                            let x0 = rects.first().map(|r| r.left()).unwrap_or(0.0);
                                            let x1 =
                                                rects.first().map(|r| r.right()).unwrap_or(0.0);
                                            ui.painter().line_segment(
                                                [Pos2::new(x0, y), Pos2::new(x1, y)],
                                                Stroke::new(2.0, pal.accent),
                                            );
                                        }
                                        if ui.input(|i| i.pointer.any_released()) {
                                            if to != from && to != from + 1 {
                                                action = Some(NavAction::QuickMove(from, to));
                                            }
                                            drag = None;
                                        }
                                    } else {
                                        drag = None;
                                    }
                                }
                            });
                        self.qa_drag = drag;
                    }
                    ui.separator();
                }

                // --- UNTERER TEIL: Laufwerke-Tabelle (Name | Gesamt | Frei | % Frei) ---
                ui.label(
                    RichText::new(tr.nav_drives_title)
                        .strong()
                        .size(12.0)
                        .color(pal.text_secondary),
                );
                ui.add_space(3.0);

                let avail_w = ui.available_width();
                let w_pct_free = 64.0f32;
                let w_free = 64.0f32;
                let w_tot = 64.0f32;
                let w_drv = (avail_w - w_pct_free - w_free - w_tot - 4.0).max(58.0);

                let (dh_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 18.0), Sense::hover());
                let dp = ui.painter_at(dh_rect);
                dp.text(
                    Pos2::new(dh_rect.left() + 2.0, dh_rect.center().y),
                    Align2::LEFT_CENTER,
                    tr.col_name,
                    FontId::proportional(11.0),
                    pal.text_muted,
                );
                dp.text(
                    Pos2::new(dh_rect.left() + w_drv + w_tot - 4.0, dh_rect.center().y),
                    Align2::RIGHT_CENTER,
                    tr.drv_total,
                    FontId::proportional(11.0),
                    pal.text_muted,
                );
                dp.text(
                    Pos2::new(
                        dh_rect.left() + w_drv + w_tot + w_free - 4.0,
                        dh_rect.center().y,
                    ),
                    Align2::RIGHT_CENTER,
                    tr.drv_free,
                    FontId::proportional(11.0),
                    pal.text_muted,
                );
                dp.text(
                    Pos2::new(dh_rect.right() - 2.0, dh_rect.center().y),
                    Align2::RIGHT_CENTER,
                    tr.drv_pct_free,
                    FontId::proportional(11.0),
                    pal.text_muted,
                );

                let mounts = self.mounts.clone();
                ScrollArea::vertical()
                    .id_salt("nav_drives_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for m in &mounts {
                            let is_cur = self.path_input == m.path.to_string_lossy();
                            let (r, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 22.0),
                                Sense::click(),
                            );
                            let p = ui.painter_at(r);
                            if is_cur {
                                p.rect_filled(r, CornerRadius::ZERO, pal.bg_row_selected);
                            } else if resp.hovered() {
                                p.rect_filled(r, CornerRadius::ZERO, pal.bg_row_hover);
                            }

                            paint_icon(
                                &p,
                                Rect::from_center_size(
                                    Pos2::new(r.left() + 9.0, r.center().y),
                                    Vec2::splat(13.0),
                                ),
                                if m.label == "Home" {
                                    Icon::Folder
                                } else {
                                    Icon::Drive
                                },
                                if is_cur {
                                    pal.accent
                                } else {
                                    pal.text_secondary
                                },
                            );

                            let name_clip = Rect::from_min_max(
                                Pos2::new(r.left() + 19.0, r.top()),
                                Pos2::new(r.left() + w_drv, r.bottom()),
                            );
                            p.with_clip_rect(name_clip).text(
                                Pos2::new(r.left() + 19.0, r.center().y),
                                Align2::LEFT_CENTER,
                                &m.label,
                                FontId::proportional(11.5),
                                pal.text_primary,
                            );

                            if let Some(sp) = m.space {
                                p.text(
                                    Pos2::new(r.left() + w_drv + w_tot - 4.0, r.center().y),
                                    Align2::RIGHT_CENTER,
                                    format_size_locale(sp.total_bytes, unit_style, lang),
                                    FontId::proportional(10.5),
                                    pal.text_secondary,
                                );
                                p.text(
                                    Pos2::new(
                                        r.left() + w_drv + w_tot + w_free - 4.0,
                                        r.center().y,
                                    ),
                                    Align2::RIGHT_CENTER,
                                    format_size_locale(sp.free_bytes, unit_style, lang),
                                    FontId::proportional(10.5),
                                    pal.text_secondary,
                                );

                                // % Frei Balken (Grün >20 %, Gelb 10–20 %, Rot <10 %)
                                let free_r = sp.free_ratio();
                                let bar_r = Rect::from_min_size(
                                    Pos2::new(
                                        r.left() + w_drv + w_tot + w_free + 3.0,
                                        r.center().y - 7.0,
                                    ),
                                    Vec2::new((w_pct_free - 6.0).max(32.0), 14.0),
                                );
                                p.rect_filled(bar_r, CornerRadius::ZERO, pal.bar_track);
                                let bar_col = if free_r > 0.20 {
                                    Color32::from_rgb(34, 197, 94)
                                } else if free_r > 0.10 {
                                    Color32::from_rgb(250, 204, 21)
                                } else {
                                    Color32::from_rgb(239, 68, 68)
                                };
                                let fw = (bar_r.width() * free_r).max(2.0);
                                p.rect_filled(
                                    Rect::from_min_size(bar_r.min, Vec2::new(fw, bar_r.height())),
                                    CornerRadius::ZERO,
                                    Color32::from_rgba_unmultiplied(
                                        bar_col.r(),
                                        bar_col.g(),
                                        bar_col.b(),
                                        155,
                                    ),
                                );
                                p.rect_stroke(
                                    bar_r,
                                    CornerRadius::ZERO,
                                    Stroke::new(1.0, pal.border),
                                    egui::StrokeKind::Inside,
                                );
                                p.text(
                                    bar_r.center(),
                                    Align2::CENTER_CENTER,
                                    format!("{:.0} %", free_r * 100.0),
                                    FontId::proportional(10.5),
                                    pal.text_primary,
                                );
                            }

                            if resp
                                .on_hover_text(m.path.to_string_lossy().as_ref())
                                .clicked()
                            {
                                action = Some(NavAction::ScanMount(m.path.clone()));
                            }
                        }
                    });
            });

        if let Some(act) = action {
            match act {
                NavAction::SelectDir(id) => self.navigate_to_dir(id, true),
                NavAction::ToggleDir(id) => {
                    let _ = self.vm.dispatch(Command::ToggleExpand(id));
                    self.navigate_to_dir(id, true);
                }
                NavAction::Refresh(id) => self.trigger_subtree_refresh(id),
                NavAction::ToggleMultiSelect(id) => self.toggle_multi_select(id),
                NavAction::Trash(id) => self.trigger_trash(id),
                NavAction::Permanent(id) => self.ask_permanent_delete(id),
                NavAction::Open(id) => {
                    if let Some(path) = self.vm.store().map(|s| s.full_path(id)) {
                        if let Err(e) = open_in_file_manager(&path) {
                            self.status_toast = Some((e, true));
                        }
                    }
                }
                NavAction::CopyPath(id) => {
                    if let Some(path) = self.vm.store().map(|s| s.full_path(id)) {
                        ui.ctx().copy_text(path.to_string_lossy().into_owned());
                        self.status_toast =
                            Some((self.settings.lang.strings().toast_copied.into(), false));
                    }
                }
                NavAction::ScanMount(p) => self.start_scan(p),
                NavAction::TogglePin(p) => self.toggle_pin(p),
                NavAction::QuickOpen(p) => self.open_quick_access(p),
                NavAction::QuickOpenRight(p) => {
                    let opts = self.scan_options();
                    match SecondaryPane::open(p, &opts, self.pane_setup()) {
                        Ok(sp) => self.secondary_pane = Some(sp),
                        Err(e) => self.status_toast = Some((e, true)),
                    }
                }
                NavAction::QuickMove(from, to) => {
                    // `to` ist eine Einfügeposition 0..=len in der alten Liste.
                    let len = self.settings.bookmarks.len();
                    if from < len && to <= len && to != from && to != from + 1 {
                        let item = self.settings.bookmarks.remove(from);
                        let at = if to > from { to - 1 } else { to };
                        self.settings.bookmarks.insert(at, item);
                        self.save_settings();
                    }
                }
            }
        }
    }

    pub(super) fn show_status_bar(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let tr = self.settings.lang.strings();
        egui::Panel::bottom("status_bar")
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg_panel)
                    .inner_margin(egui::Margin::symmetric(12, 5))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some((msg, is_err)) = &self.status_toast {
                        ui.label(RichText::new(msg).size(12.0).color(if *is_err {
                            pal.danger
                        } else {
                            pal.success
                        }));
                    } else if self.expert && self.vm.store().is_some() {
                        ui.label(
                            RichText::new(tr.status_shortcuts)
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Immer ganz rechts: welche Version läuft.
                        ui.label(
                            RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                .size(11.5)
                                .color(pal.text_muted),
                        )
                        .on_hover_text(concat!("k-dirsize ", env!("CARGO_PKG_VERSION")));
                        self.update_status_widget(ui);
                        if let Some(scan) = &self.last_scan {
                            if scan.errors > 0
                                && ui
                                    .button(format!("{} {}", scan.errors, tr.errors_label))
                                    .clicked()
                            {
                                self.show_errors_modal = true;
                            }
                        }
                    });
                });
            });
    }

    pub(super) fn show_right_main_panel(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg_base)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                if self.main_view == MainView::Settings {
                    self.show_settings_page(ui);
                    return;
                }
                if self.main_view == MainView::Excludes {
                    self.show_excludes_page(ui);
                    return;
                }
                if self.vm.store().is_none() {
                    if self.main_view == MainView::Log {
                        self.show_action_log_page(ui);
                    } else {
                        self.show_welcome(ui);
                    }
                    return;
                }

                self.ensure_valid_nav_dir();
                self.show_tab_bar(ui);
                if self.main_view == MainView::Ring {
                    self.show_tree_heading(ui);
                } else if self.main_view == MainView::Details && !self.search_panel_active() {
                    self.show_right_header(ui);
                } else if matches!(
                    self.main_view,
                    MainView::TopFiles | MainView::Extensions | MainView::Analysis
                ) {
                    self.show_folder_navigation(ui, false, true);
                }
                if matches!(self.main_view, MainView::Details | MainView::Ring)
                    && self.nav_dir == NodeId::ROOT
                    && !self.vm.is_busy()
                {
                    self.show_space_check(ui);
                }
                ui.add_space(4.0);

                match self.main_view {
                    MainView::Details => {
                        if self.dual_pane && self.secondary_pane.is_some() {
                            // Beide Panels liegen fest nebeneinander (bzw. übereinander) in derselben
                            // Ebene: jedes bekommt ein eigenes, hart geclipptes Rechteck. Was nicht
                            // passt, scrollt innerhalb des eigenen Panels – nichts wird überdeckt.
                            let full = ui.available_rect_before_wrap();
                            let gap = 8.0;
                            let side_by_side = full.width() >= 900.0;
                            let (first, second) = if side_by_side {
                                let mid = full.left() + (full.width() - gap) * 0.5;
                                (
                                    Rect::from_min_max(full.min, Pos2::new(mid, full.bottom())),
                                    Rect::from_min_max(Pos2::new(mid + gap, full.top()), full.max),
                                )
                            } else {
                                let mid = full.top() + (full.height() - gap) * 0.5;
                                (
                                    Rect::from_min_max(full.min, Pos2::new(full.right(), mid)),
                                    Rect::from_min_max(Pos2::new(full.left(), mid + gap), full.max),
                                )
                            };
                            let mut left_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt("split_primary")
                                    .max_rect(first)
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            left_ui.set_clip_rect(first.intersect(ui.clip_rect()));
                            ui_secondary::pane_frame(self.palette).show(&mut left_ui, |ui| {
                                if self.pane_tab_bar(ui, false) {
                                    return;
                                }
                                if !self.panels[0].open {
                                    self.show_commander_toolbar(ui, false);
                                }
                                if !self.show_search_panel(ui, false) {
                                    self.show_details_table(ui);
                                }
                            });

                            let mut right_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt("split_secondary")
                                    .max_rect(second)
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            right_ui.set_clip_rect(second.intersect(ui.clip_rect()));
                            self.show_secondary_pane(&mut right_ui);

                            // Klick (links/rechts) in ein Panel macht es zum aktiven Panel.
                            if let Some(p) = ui.input(|i| {
                                if i.pointer.primary_pressed() || i.pointer.secondary_pressed() {
                                    i.pointer.interact_pos()
                                } else {
                                    None
                                }
                            }) {
                                // Klicks auf Dialoge/Popups über den Panels zählen nicht.
                                let on_panels = ui.ctx().layer_id_at(p) == Some(ui.layer_id());
                                if on_panels
                                    && (second.contains(p) || first.contains(p))
                                    && self.right_active != second.contains(p)
                                {
                                    self.selection_anchor = None;
                                    if let Some(sp) = self.secondary_pane.as_mut() {
                                        sp.anchor = None;
                                    }
                                }
                                if on_panels && second.contains(p) {
                                    self.right_active = true;
                                } else if on_panels && first.contains(p) {
                                    self.right_active = false;
                                }
                            }
                            self.drag_between(ui, first, second);
                            let active_rect = if self.right_active { second } else { first };
                            ui.painter().rect_stroke(
                                active_rect,
                                CornerRadius::ZERO,
                                Stroke::new(2.0, self.palette.accent),
                                egui::StrokeKind::Inside,
                            );

                            let sep_col = self.palette.border;
                            if side_by_side {
                                let x = first.right() + gap * 0.5;
                                ui.painter()
                                    .vline(x, full.y_range(), Stroke::new(1.0, sep_col));
                            } else {
                                let y = first.bottom() + gap * 0.5;
                                ui.painter()
                                    .hline(full.x_range(), y, Stroke::new(1.0, sep_col));
                            }
                            ui.allocate_rect(full, Sense::hover());
                        } else {
                            if self.size_tree_active() && !self.basket_open {
                                self.show_tree_inspector(ui);
                            }
                            self.show_details_table(ui);
                        }
                    }
                    MainView::Ring => {
                        let lang = self.settings.lang;
                        if !self.show_more(ui, lang) {
                            ScrollArea::vertical()
                                .id_salt("ring-page")
                                .show(ui, |ui| self.show_rings(ui, lang));
                        }
                    }
                    MainView::Hardlinks => self.show_hardlinks(ui),
                    MainView::Analysis => {
                        ScrollArea::vertical()
                            .id_salt("analysis-page")
                            .show(ui, |ui| self.show_analysis(ui));
                    }
                    MainView::TopFiles => self.show_top_files_table(ui),
                    MainView::Extensions => self.show_extensions_table(ui),
                    MainView::Cleanup => self.show_cleanup_view(ui),
                    MainView::Log => self.show_action_log_page(ui),
                    MainView::Settings => self.show_settings_page(ui),
                    MainView::Excludes => self.show_excludes_page(ui),
                }
            });
    }

    pub(super) fn show_folder_navigation(
        &mut self,
        ui: &mut egui::Ui,
        right: bool,
        include_up: bool,
    ) {
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let (vm, nav_dir, history) = if right {
            let Some(sp) = self.secondary_pane.as_ref() else {
                return;
            };
            (&sp.vm, sp.nav_dir, &sp.history)
        } else {
            (&self.vm, self.nav_dir, &self.history)
        };
        let Some(store) = vm.store() else {
            return;
        };
        let breadcrumbs: Vec<(NodeId, String)> = store
            .ancestors(nav_dir)
            .into_iter()
            .map(|id| (id, store.name_lossy(id).into_owned()))
            .collect();
        let (back_tip, forward_tip) = (
            history_tip(history, lang, false),
            history_tip(history, lang, true),
        );
        let (can_back, can_fwd, can_up) = (
            history.can_back() || self.panels[usize::from(right)].returning,
            history.can_forward(),
            nav_dir != NodeId::ROOT,
        );
        let mut nav_target = None;
        ui.horizontal(|ui| {
            let back = if !right && self.returning_to_top_files() {
                ui.add(egui::Button::new("← Top 100").min_size(Vec2::new(0., 24.)))
                    .on_hover_text(back_tip.as_str())
            } else {
                icon_only_button(
                    ui,
                    Icon::ArrowLeft,
                    pal.text_primary,
                    pal,
                    can_back,
                    &back_tip,
                )
            };
            if back.clicked() {
                self.history_step_in(right, false);
            }
            if icon_only_button(
                ui,
                Icon::ArrowRight,
                pal.text_primary,
                pal,
                can_fwd,
                &forward_tip,
            )
            .clicked()
            {
                self.history_step_in(right, true);
            }
            if include_up
                && icon_only_button(
                    ui,
                    Icon::ArrowUp,
                    pal.text_primary,
                    pal,
                    can_up,
                    tr.nav_up_tip,
                )
                .clicked()
            {
                self.navigate_up();
            }
            ui.add_space(4.0);

            ScrollArea::horizontal()
                .id_salt("breadcrumb-trail")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (idx, (id, name)) in breadcrumbs.iter().enumerate() {
                            if idx > 0 {
                                ui.label(RichText::new("/").color(pal.text_muted));
                            }
                            let is_last = idx + 1 == breadcrumbs.len();
                            let txt = RichText::new(name).size(12.5).color(if is_last {
                                pal.text_primary
                            } else {
                                pal.text_secondary
                            });
                            if ui.add(egui::Button::new(txt).frame(false)).clicked() {
                                nav_target = Some(*id);
                            }
                        }
                    })
                });
        });

        if let Some(id) = nav_target {
            if right {
                if let Some(sp) = self.secondary_pane.as_mut() {
                    sp.enter_dir(id, false);
                }
            } else {
                self.navigate_to_dir(id, true);
            }
        }
    }

    /// Navigation, Ordnersummen und Aktionen für die aktuelle Auswahl.
    pub(super) fn show_right_header(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let unit_style = self.settings.size_unit_style;
        let nav_dir = self.nav_dir;
        let right = self.dual_pane
            && self.right_active
            && self.main_view == MainView::Details
            && self.secondary_pane.is_some();
        let action_node = if right {
            let sp = self.secondary_pane.as_ref().unwrap();
            sp.selected.unwrap_or(sp.nav_dir)
        } else {
            self.active_action_node()
        };

        let (nav_summary, action_path, can_preview) = {
            let store = self.vm.store().unwrap();
            let n = store.get(nav_dir).unwrap();
            let summary = format!(
                "{}: {}  •  {}: {}  •  {}: {}  •  {}: {}  •  {}: {}",
                tr.col_size,
                format_size_locale(n.logical_size, unit_style, lang),
                tr.col_allocated,
                format_size_locale(n.allocated_size, unit_style, lang),
                tr.col_files,
                format_int_locale(n.file_count as u64, lang),
                tr.col_dirs,
                format_int_locale(n.dir_count as u64, lang),
                tr.col_mtime,
                format_date_locale(n.mtime_secs, lang),
            );
            let store = if right {
                self.secondary_pane.as_ref().unwrap().vm.store().unwrap()
            } else {
                store
            };
            let full = store.full_path(action_node);
            let is_file = store.get(action_node).map(|x| !x.is_dir()).unwrap_or(false);
            (summary, full, is_file)
        };

        let tree = self.size_tree_active();
        if tree {
            self.show_tree_heading(ui);
        } else {
            if !(self.dual_pane
                && self.main_view == MainView::Details
                && self.secondary_pane.is_some())
            {
                self.show_folder_navigation(ui, false, true);
            }
            ui.label(
                RichText::new(nav_summary)
                    .size(11.5)
                    .color(pal.text_secondary),
            );
            ui.add_space(4.0);
        }

        // Aktionen und Filter für den aktuellen Ordner.
        if self.main_view == MainView::Analysis {
            return;
        }
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (vm, filter) = if let Some(sp) = self.secondary_pane.as_mut().filter(|_| right)
                {
                    (&mut sp.vm, &mut sp.filter_input)
                } else {
                    (&mut self.vm, &mut self.filter_input)
                };
                let filter_resp = ui.add(
                    TextEdit::singleline(filter)
                        .id_salt(("pane-filter", right))
                        .desired_width(135.)
                        .hint_text(tr.filter_hint),
                );
                if std::mem::take(&mut self.focus_filter) {
                    filter_resp.request_focus();
                }
                if filter_resp.changed() {
                    let _ = vm.dispatch(Command::SetFilter(filter.clone()));
                    if right {
                        let sp = self.secondary_pane.as_mut().unwrap();
                        sp.marked.clear();
                        sp.anchor = None;
                        sp.selected = None;
                    } else {
                        self.multi_selected.clear();
                        self.selection_anchor = None;
                        let _ = self.vm.dispatch(Command::Select(None));
                    }
                }
                let (fl_rect, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                paint_icon(ui.painter(), fl_rect, Icon::Filter, pal.text_muted);

                ui.separator();
                if !self.dual_pane {
                    // Drawn from right to left: the arrow ends up after the switch.
                    let limit = self.limit();
                    let menu = limit.menu(ui, pal);
                    if let Some(limit) = limit.switch(ui).or(menu) {
                        self.set_limit(limit);
                    }
                }

                if tree {
                    return;
                }
                ui.separator();
                if icon_only_button(ui, Icon::Copy, pal.text_primary, pal, true, tr.copy_tip)
                    .clicked()
                {
                    ui.ctx()
                        .copy_text(action_path.to_string_lossy().into_owned());
                    self.status_toast = Some((tr.toast_copied.into(), false));
                }

                if icon_only_button(
                    ui,
                    Icon::OpenExternal,
                    pal.text_primary,
                    pal,
                    true,
                    tr.open_tip,
                )
                .clicked()
                {
                    if let Err(e) = open_in_file_manager(&action_path) {
                        self.status_toast = Some((e, true));
                    }
                }

                let batch_targets = if right {
                    self.secondary_pane.as_ref().unwrap().keyboard_action_ids()
                } else {
                    self.selected_action_nodes()
                };
                let can_act = !batch_targets.is_empty() && !self.vm.is_busy();

                if icon_only_button(
                    ui,
                    Icon::DeleteForever,
                    pal.danger,
                    pal,
                    can_act,
                    tr.permanent_tip,
                )
                .clicked()
                {
                    self.prepare_permanent_delete(batch_targets.clone(), right);
                }

                if icon_only_button(
                    ui,
                    Icon::Trash,
                    pal.text_primary,
                    pal,
                    can_act,
                    tr.trash_tip,
                )
                .clicked()
                {
                    self.queue_delete_nodes(&batch_targets, DeleteMode::Trash, right);
                }

                let has_move_target = !self.settings.move_targets.is_empty();
                if icon_only_button(
                    ui,
                    Icon::MoveTo,
                    pal.success,
                    pal,
                    can_act && has_move_target && !right,
                    tr.move_tip,
                )
                .clicked()
                {
                    let targets = self.selected_action_nodes();
                    self.trigger_move_nodes(targets, None);
                }

                if icon_only_button(
                    ui,
                    Icon::Preview,
                    pal.text_primary,
                    pal,
                    can_preview,
                    tr.preview_tip,
                )
                .clicked()
                {
                    if right {
                        self.handle_secondary_keys(SecKeys {
                            f3: true,
                            ..Default::default()
                        });
                    } else {
                        self.open_preview(action_node);
                    }
                }

                if icon_only_button(ui, Icon::Refresh, pal.accent, pal, true, tr.refresh_tip)
                    .clicked()
                {
                    if right {
                        self.refresh_secondary_if_open();
                    } else {
                        self.trigger_subtree_refresh(action_node);
                    }
                }
            });
        });

        if tree {
            ui.separator();
            return;
        }
        // Zeile 3 (Adaptiv): Mehrfachauswahl-Badge (falls >1) + Zielverzeichnis-Leiste
        let mut target_settings_changed = false;
        let sel_summary: Option<(usize, u64)> = if self.multi_selected.len() > 1 {
            self.vm.store().map(|store| {
                let dedup = self.selected_action_nodes();
                let total_b: u64 = dedup
                    .iter()
                    .filter_map(|&id| store.get(id).map(|n| n.allocated_size))
                    .sum();
                (dedup.len(), total_b)
            })
        } else {
            None
        };
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            if let Some((sel_cnt, sel_bytes)) = sel_summary {
                if sel_cnt > 1 {
                    let lbl = if lang == Lang::De {
                        format!(
                            "{sel_cnt} ausgewählt ({})",
                            format_size_locale(sel_bytes, unit_style, lang)
                        )
                    } else {
                        format!(
                            "{sel_cnt} selected ({})",
                            format_size_locale(sel_bytes, unit_style, lang)
                        )
                    };
                    ui.label(
                        RichText::new(lbl)
                            .size(11.5)
                            .strong()
                            .color(Color32::from_rgb(250, 204, 21)),
                    );
                    if ui
                        .small_button(RichText::new("×").size(11.0).color(pal.text_secondary))
                        .on_hover_text(if lang == Lang::De {
                            "Mehrfachauswahl leeren (Esc)"
                        } else {
                            "Clear selection (Esc)"
                        })
                        .clicked()
                    {
                        self.multi_selected.clear();
                    }
                    ui.separator();
                }
            }
            let count = self.settings.move_targets.len();
            if count == 0 {
                if ui
                    .small_button(
                        RichText::new(tr.move_set_target)
                            .size(11.5)
                            .color(pal.text_secondary),
                    )
                    .clicked()
                {
                    if let Some(p) = pick_folder_dialog(None) {
                        let lbl = MoveTarget::default_label_for(&p);
                        self.settings.move_targets.push(MoveTarget::new(lbl, p));
                        self.settings.active_move_target = 0;
                        target_settings_changed = true;
                    }
                }
            } else if count == 1 {
                let target_path_str = self.settings.move_targets[0].path.display().to_string();
                let target_label = self.settings.move_targets[0].label.clone();
                ui.label(
                    RichText::new(tr.move_target_label)
                        .size(11.5)
                        .strong()
                        .color(pal.success),
                );
                ui.label(
                    RichText::new(format!("{target_label} ({target_path_str})"))
                        .monospace()
                        .size(11.5)
                        .color(pal.text_primary),
                );
                if ui.small_button(tr.move_change).clicked() {
                    if let Some(p) = pick_folder_dialog(None) {
                        let lbl = MoveTarget::default_label_for(&p);
                        self.settings.move_targets[0] = MoveTarget::new(lbl, p);
                        target_settings_changed = true;
                    }
                }
                if ui.small_button(tr.move_add_slot).clicked() {
                    if let Some(p) = pick_folder_dialog(None) {
                        let lbl = MoveTarget::default_label_for(&p);
                        self.settings.move_targets.push(MoveTarget::new(lbl, p));
                        self.settings.active_move_target = self.settings.move_targets.len() - 1;
                        target_settings_changed = true;
                    }
                }
            } else {
                ui.label(
                    RichText::new(tr.move_target_label)
                        .size(11.5)
                        .strong()
                        .color(pal.success),
                );
                let active_idx = self
                    .settings
                    .active_move_target
                    .min(self.settings.move_targets.len() - 1);
                let targets_snap = self.settings.move_targets.clone();
                for (idx, mt) in targets_snap.iter().enumerate() {
                    let is_active = idx == active_idx;
                    let text = format!("{}: {}", idx + 1, mt.label);
                    if ui
                        .selectable_label(is_active, RichText::new(text).size(11.5))
                        .on_hover_text(mt.path.to_string_lossy().as_ref())
                        .clicked()
                    {
                        self.settings.active_move_target = idx;
                        target_settings_changed = true;
                    }
                }
                if ui.small_button(tr.move_add_slot).clicked() {
                    if let Some(p) = pick_folder_dialog(None) {
                        let lbl = MoveTarget::default_label_for(&p);
                        self.settings.move_targets.push(MoveTarget::new(lbl, p));
                        self.settings.active_move_target = self.settings.move_targets.len() - 1;
                        target_settings_changed = true;
                    }
                }
            }
        });
        if target_settings_changed {
            self.save_settings();
        }
        ui.separator();
    }

    /// Optionale Commander-Funktionsleiste (nur sichtbar bei Split oder aktivierten MC-Modulen).
    pub(super) fn show_mc_bar(&mut self, ui: &mut egui::Ui) {
        let mc = self.settings.mc_features;
        if !self.dual_pane
            || self.main_view != MainView::Details
            || self.vm.store().is_none()
            || self.search_panel_active()
        {
            return;
        }
        let pal = self.palette;
        let is_de = self.settings.lang == Lang::De;

        egui::Panel::bottom("mc_action_bar")
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg_elevated)
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .stroke(Stroke::new(1.0, pal.border)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 26.0;
                ui.horizontal_wrapped(|ui| {
                    let act = self.active_action_node();
                    let is_file = self
                        .vm
                        .store()
                        .and_then(|s| s.get(act))
                        .map(|n| !n.is_dir())
                        .unwrap_or(false);
                    let targets = self.selected_action_nodes();
                    // Rechtes Panel aktiv (Tab/Klick): Leisten-Aktionen wirken rechts -> links.
                    let rk = self.dual_pane && self.right_active && self.secondary_pane.is_some();
                    let (sec_has, sec_is_file) = self
                        .secondary_pane
                        .as_ref()
                        .map(|sp| {
                            let ids = sp.keyboard_action_ids();
                            let f = sp
                                .selected
                                .and_then(|id| sp.vm.store().and_then(|s| s.get(id)))
                                .map(|n| !n.is_dir())
                                .unwrap_or(false);
                            (!ids.is_empty(), f)
                        })
                        .unwrap_or((false, false));
                    let has_targets = if rk { sec_has } else { !targets.is_empty() };
                    let is_file = if rk { sec_is_file } else { is_file };

                    if ui
                        .add_enabled(
                            is_file,
                            egui::Button::new(if is_de { "F3 Ansicht" } else { "F3 View" }),
                        )
                        .clicked()
                    {
                        if rk {
                            self.handle_secondary_keys(SecKeys {
                                f3: true,
                                ..Default::default()
                            });
                        } else {
                            self.open_preview(act);
                        }
                    }
                    if ui
                        .add_enabled(is_file, egui::Button::new("F4 Edit"))
                        .clicked()
                    {
                        if rk {
                            self.handle_secondary_keys(SecKeys {
                                f4: true,
                                ..Default::default()
                            });
                        } else {
                            self.open_editor(act);
                        }
                    }
                    if ui
                        .add_enabled(
                            has_targets,
                            egui::Button::new(match (self.dual_pane, rk, is_de) {
                                (true, true, true) => "F5 <- Kopieren",
                                (true, true, false) => "F5 <- Copy",
                                (true, false, true) => "F5 Kopieren ->",
                                (true, false, false) => "F5 Copy ->",
                                (false, _, true) => "Kopieren (C)",
                                (false, _, false) => "Copy (C)",
                            }),
                        )
                        .clicked()
                    {
                        if rk {
                            self.handle_secondary_keys(SecKeys {
                                f5: true,
                                ..Default::default()
                            });
                        } else {
                            self.trigger_commander_copy(targets.clone());
                        }
                    }
                    if ui
                        .add_enabled(
                            has_targets,
                            egui::Button::new(match (self.dual_pane, rk, is_de) {
                                (true, true, true) => "F6 <- Verschieben",
                                (true, true, false) => "F6 <- Move",
                                (true, false, true) => "F6 Verschieben ->",
                                (true, false, false) => "F6 Move ->",
                                (false, _, true) => "F6 Verschieben",
                                (false, _, false) => "F6 Move",
                            }),
                        )
                        .clicked()
                    {
                        if rk {
                            self.handle_secondary_keys(SecKeys {
                                f6: true,
                                ..Default::default()
                            });
                        } else {
                            self.trigger_commander_move(targets.clone());
                        }
                    }
                    if ui
                        .button(if is_de { "F7 Neuer Ordner" } else { "F7 Mkdir" })
                        .clicked()
                    {
                        if rk {
                            self.handle_secondary_keys(SecKeys {
                                f7: true,
                                ..Default::default()
                            });
                        } else {
                            self.open_mkdir_prompt();
                        }
                    }
                    if ui
                        .add_enabled(
                            has_targets,
                            egui::Button::new(
                                RichText::new(if is_de { "F8 Papierkorb" } else { "F8 Trash" })
                                    .color(pal.danger),
                            ),
                        )
                        .clicked()
                    {
                        if rk {
                            self.handle_secondary_keys(SecKeys {
                                f8: true,
                                ..Default::default()
                            });
                        } else {
                            self.trigger_trash_nodes(targets.clone());
                        }
                    }

                    ui.separator();

                    if mc.file_ops {
                        if ui
                            .add_enabled(
                                if rk { sec_has } else { act != NodeId::ROOT },
                                egui::Button::new(if is_de { "Umbenennen" } else { "Rename" }),
                            )
                            .clicked()
                        {
                            if rk {
                                self.handle_secondary_keys(SecKeys {
                                    shift_f6: true,
                                    ..Default::default()
                                });
                            } else {
                                self.open_rename_prompt(act);
                            }
                        }
                        if ui
                            .button(if is_de { "Neue Datei" } else { "New File" })
                            .clicked()
                        {
                            if rk {
                                self.handle_secondary_keys(SecKeys {
                                    shift_f4: true,
                                    ..Default::default()
                                });
                            } else {
                                self.open_new_file_prompt();
                            }
                        }
                    }
                    if mc.search_filter {
                        if ui
                            .button(if is_de {
                                "Suche (Strg+F)"
                            } else {
                                "Find (Ctrl+F)"
                            })
                            .clicked()
                        {
                            self.search_modal = Some(GuiSearchModal {
                                right: self.dual_pane && self.right_active,
                                query: String::new(),
                                results: Vec::new(),
                            });
                        }
                        let hid = self.vm.show_hidden();
                        if ui
                            .add(egui::Button::new(".dotfiles").selected(hid))
                            .clicked()
                        {
                            let next = !hid;
                            let _ = self.vm.dispatch(Command::SetShowHidden(next));
                            if let Some(sp) = &mut self.secondary_pane {
                                let _ = sp.vm.dispatch(Command::SetShowHidden(next));
                            }
                        }
                    }
                    if mc.batch_select {
                        if ui
                            .button(if is_de { "Muster +" } else { "Pattern +" })
                            .clicked()
                        {
                            self.prompt_modal = Some(GuiPromptModal {
                                title: if is_de {
                                    "Muster markieren".into()
                                } else {
                                    "Select Pattern".into()
                                },
                                label: if is_de {
                                    "Wildcard-Muster (z. B. *.log, *.gguf):".into()
                                } else {
                                    "Wildcard pattern (e.g. *.log, *.gguf):".into()
                                },
                                input: "*".into(),
                                kind: GuiPromptKind::PatternSelect(true, rk),
                            });
                        }
                        if ui
                            .button(if is_de { "Muster -" } else { "Pattern -" })
                            .clicked()
                        {
                            self.prompt_modal = Some(GuiPromptModal {
                                title: if is_de {
                                    "Muster abwählen".into()
                                } else {
                                    "Deselect Pattern".into()
                                },
                                label: if is_de {
                                    "Wildcard-Muster (z. B. *.log):".into()
                                } else {
                                    "Wildcard pattern (e.g. *.log):".into()
                                },
                                input: "*".into(),
                                kind: GuiPromptKind::PatternSelect(false, rk),
                            });
                        }
                        if ui
                            .button(if is_de { "Invertieren *" } else { "Invert *" })
                            .clicked()
                        {
                            if rk {
                                self.invert_selection_right();
                            } else {
                                self.invert_selection();
                            }
                        }
                        if self.dual_pane
                            && ui
                                .button(if is_de { "Vergleichen =" } else { "Compare =" })
                                .clicked()
                        {
                            self.compare_with_secondary_pane();
                        }
                    }
                    if !platform::MAC_APP_STORE
                        && mc.shell_tools
                        && ui
                            .button(if is_de {
                                "Terminal hier"
                            } else {
                                "Terminal here"
                            })
                            .clicked()
                    {
                        let dir = match self.secondary_pane.as_ref() {
                            Some(sp) if rk => sp.current_dir_path(),
                            _ => self.current_nav_dir_path(),
                        };
                        self.open_terminal_in_dir(&dir);
                    }
                    if mc.pro_extras
                        && ui
                            .button(if is_de { "Lesezeichen" } else { "Bookmarks" })
                            .clicked()
                    {
                        self.show_bookmarks_modal = true;
                    }
                });
            });
    }
}
