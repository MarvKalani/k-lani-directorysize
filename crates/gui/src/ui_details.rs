use super::*;
use basket::BasketMark;

impl DirectorySizeApp {
    /// Rechte 7-Spalten-Detailansicht für alle direkten Einträge des links gewählten Ordners `nav_dir`.
    pub(super) fn show_details_table(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let unit_style = self.settings.size_unit_style;
        let cur_sort = self.vm.sort_key();
        let cur_desc = self.vm.sort_desc();
        let percent_mode = self.settings.percent_mode;
        let mut new_sort: Option<(SortKey, bool)> = None;

        let w_logical = if self.settings.show_col_logical {
            92.0
        } else {
            0.0
        };
        let w_alloc = if self.settings.show_col_allocated {
            92.0
        } else {
            0.0
        };
        let w_files = if self.settings.show_col_files {
            82.0
        } else {
            0.0
        };
        let w_dirs = if self.settings.show_col_dirs {
            90.0
        } else {
            0.0
        };
        let w_pct = if self.settings.show_col_percent {
            126.0
        } else {
            0.0
        };
        let w_mtime = if self.settings.show_col_mtime {
            102.0
        } else {
            0.0
        };

        let avail_w = ui.available_width();
        let fixed_sum = w_logical + w_alloc + w_files + w_dirs + w_pct + w_mtime;
        // Name-Spalte: automatisch (füllt Restbreite) oder vom Nutzer per Ziehen festgelegt.
        let auto_name_w = (avail_w - fixed_sum - 12.0).max(160.0);
        let w_name = self
            .settings
            .name_col_width
            .map(|w| w.clamp(NAME_COL_MIN_W, NAME_COL_MAX_W))
            .unwrap_or(auto_name_w);
        let total_w = w_name + fixed_sum;

        // Horizontaler Scroll-Offset der Tabelle (aus dem letzten Frame), damit die Kopfzeile
        // synchron mit den Zeilen scrollt, wenn die Spalten breiter als das Panel sind.
        let h_off_id = ui.make_persistent_id("details_table_hoff");
        let h_off: f32 = ui.ctx().data(|d| d.get_temp(h_off_id)).unwrap_or(0.0);

        let (hdr_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 22.0), Sense::hover());
        let hdr_content = Rect::from_min_size(
            Pos2::new(hdr_rect.left() - h_off, hdr_rect.top()),
            Vec2::new(total_w.max(avail_w), hdr_rect.height()),
        );
        let mut hdr_ui = ui.new_child(egui::UiBuilder::new().max_rect(hdr_content));
        hdr_ui.set_clip_rect(hdr_rect.intersect(ui.clip_rect()));
        hdr_ui.spacing_mut().item_spacing.x = 0.0;
        hdr_ui.horizontal(|ui| {
            let header_btn =
                |ui: &mut egui::Ui, width: f32, label: &str, sort_dir: Option<bool>| -> bool {
                    let active = sort_dir.is_some();
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::click());
                    let col = if active {
                        pal.accent
                    } else if resp.hovered() {
                        pal.text_primary
                    } else {
                        pal.text_secondary
                    };
                    let p = ui.painter_at(rect);
                    let galley =
                        p.layout_no_wrap(label.to_string(), FontId::proportional(11.8), col);
                    let arrow_gap = if active { 11.0 } else { 0.0 };
                    let total_w = galley.size().x + arrow_gap;
                    let start_x = (rect.center().x - total_w * 0.5).max(rect.left() + 4.0);
                    let text_pos = Pos2::new(start_x, rect.center().y - galley.size().y * 0.5);
                    let text_right = start_x + galley.size().x;
                    p.galley(text_pos, galley, col);

                    if let Some(desc) = sort_dir {
                        // Gestochen scharfes Vektor-Sortierdreieck (kein fehlendes Font-Glyph!)
                        let cx = (text_right + 6.5).min(rect.right() - 5.0);
                        let cy = rect.center().y + 0.5;
                        let tri = if desc {
                            vec![
                                Pos2::new(cx - 3.6, cy - 2.2),
                                Pos2::new(cx + 3.6, cy - 2.2),
                                Pos2::new(cx, cy + 2.8),
                            ]
                        } else {
                            vec![
                                Pos2::new(cx - 3.6, cy + 2.4),
                                Pos2::new(cx + 3.6, cy + 2.4),
                                Pos2::new(cx, cy - 2.6),
                            ]
                        };
                        p.add(egui::Shape::convex_polygon(tri, col, Stroke::NONE));
                    }
                    resp.clicked()
                };

            let dir_for = |key: SortKey| -> Option<bool> {
                if cur_sort == key {
                    Some(cur_desc)
                } else {
                    None
                }
            };

            if header_btn(ui, w_name, tr.col_name, dir_for(SortKey::Name)) {
                new_sort = Some((
                    SortKey::Name,
                    if cur_sort == SortKey::Name {
                        !cur_desc
                    } else {
                        false
                    },
                ));
            }
            if w_logical > 0.0 && header_btn(ui, w_logical, tr.col_size, dir_for(SortKey::Logical))
            {
                new_sort = Some((
                    SortKey::Logical,
                    if cur_sort == SortKey::Logical {
                        !cur_desc
                    } else {
                        true
                    },
                ));
            }
            if w_alloc > 0.0
                && header_btn(ui, w_alloc, tr.col_allocated, dir_for(SortKey::Allocated))
            {
                new_sort = Some((
                    SortKey::Allocated,
                    if cur_sort == SortKey::Allocated {
                        !cur_desc
                    } else {
                        true
                    },
                ));
            }
            if w_files > 0.0 && header_btn(ui, w_files, tr.col_files, dir_for(SortKey::Files)) {
                new_sort = Some((
                    SortKey::Files,
                    if cur_sort == SortKey::Files {
                        !cur_desc
                    } else {
                        true
                    },
                ));
            }
            if w_dirs > 0.0 && header_btn(ui, w_dirs, tr.col_dirs, dir_for(SortKey::Dirs)) {
                new_sort = Some((
                    SortKey::Dirs,
                    if cur_sort == SortKey::Dirs {
                        !cur_desc
                    } else {
                        true
                    },
                ));
            }
            if w_pct > 0.0 {
                let pct_title = match percent_mode {
                    SizeMode::Allocated => tr.col_percent_alloc,
                    SizeMode::Logical => tr.col_percent_logical,
                };
                let pct_key = match percent_mode {
                    SizeMode::Allocated => SortKey::Allocated,
                    SizeMode::Logical => SortKey::Logical,
                };
                if header_btn(ui, w_pct, pct_title, None) {
                    new_sort = Some((pct_key, if cur_sort == pct_key { !cur_desc } else { true }));
                }
            }
            if w_mtime > 0.0 && header_btn(ui, w_mtime, tr.col_mtime, dir_for(SortKey::Modified)) {
                new_sort = Some((
                    SortKey::Modified,
                    if cur_sort == SortKey::Modified {
                        !cur_desc
                    } else {
                        true
                    },
                ));
            }
        });

        // Ziehbarer Spaltenrand rechts der Name-Spalte (Doppelklick = automatische Breite).
        {
            let handle_x = hdr_content.left() + w_name;
            let handle_rect = Rect::from_center_size(
                Pos2::new(handle_x, hdr_rect.center().y),
                Vec2::new(8.0, hdr_rect.height()),
            );
            if hdr_rect
                .expand2(Vec2::new(4.0, 0.0))
                .contains(handle_rect.center())
            {
                let resp = ui
                    .interact(
                        handle_rect,
                        h_off_id.with("name_col_resize"),
                        Sense::click_and_drag(),
                    )
                    .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
                    .on_hover_text(if lang == Lang::De {
                        "Ziehen: Spaltenbreite ändern • Doppelklick: automatisch"
                    } else {
                        "Drag to resize • Double-click: auto width"
                    });
                let active = resp.hovered() || resp.dragged();
                ui.painter().with_clip_rect(hdr_rect).vline(
                    handle_x,
                    (hdr_rect.top() + 3.0)..=(hdr_rect.bottom() - 3.0),
                    Stroke::new(
                        if active { 2.0 } else { 1.0 },
                        if active { pal.accent } else { pal.border },
                    ),
                );
                if resp.double_clicked() {
                    self.settings.name_col_width = None;
                    self.save_settings();
                } else if resp.dragged() {
                    let nw = (w_name + resp.drag_delta().x).clamp(NAME_COL_MIN_W, NAME_COL_MAX_W);
                    self.settings.name_col_width = Some(nw);
                }
                if resp.drag_stopped() {
                    self.save_settings();
                }
            }
        }
        ui.separator();

        if let Some((key, desc)) = new_sort {
            let _ = self.vm.dispatch(Command::SetSort {
                key,
                descending: desc,
            });
        }

        let rows = self.vm.children_rows(self.nav_dir);
        let selected = self.vm.selected();
        let show_inline_name_bar = self.settings.show_name_inline_bar;
        let dark_mode = self.settings.dark_mode;
        let settings_snap = self.settings.clone();

        enum RowAction {
            Select(NodeId),
            ToggleMultiSelect(NodeId),
            SelectRange { target: NodeId, keep_existing: bool },
            EnterDir(NodeId),
            Preview(NodeId),
            Edit(NodeId),
            Rename(NodeId),
            Chmod(NodeId),
            Symlink(NodeId),
            Archive(Vec<NodeId>),
            MoveTo(Vec<NodeId>, usize),
            CopyTo(Vec<NodeId>, usize),
            Refresh(NodeId),
            Trash(Vec<NodeId>),
            Permanent(Vec<NodeId>),
            Open(NodeId),
            OpenWith(PathBuf, Option<open_with::App>),
            NewTab(PathBuf),
            OpenDefault(NodeId),
            CopyPath(NodeId),
            TogglePin(PathBuf),
            ToggleBasket(Vec<NodeId>),
        }
        let mut action: Option<RowAction> = None;
        let pinned_snap: Vec<PathBuf> = self
            .settings
            .bookmarks
            .iter()
            .map(|b| b.path.clone())
            .collect();
        let ordered_ids: Vec<NodeId> = rows.iter().map(|r| r.id).collect();
        let multi_snap = self.multi_selected.clone();

        let mut table_scroll = ScrollArea::both()
            .id_salt("details_table_scroll")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.kbd_scroll) {
            let pitch = ROW_HEIGHT + ui.spacing().item_spacing.y;
            let (cur, view_h) = self.details_scroll;
            if let Some(off) = selected
                .and_then(|s| ordered_ids.iter().position(|&id| id == s))
                .and_then(|i| scroll_offset_for_row(i, pitch, cur, view_h))
            {
                table_scroll = table_scroll.vertical_scroll_offset(off);
            }
        }
        let table_out = table_scroll.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, row_range| {
            let store = self.vm.store().unwrap();
            let row_w = total_w.max(ui.available_width());

            for (offset, row) in rows[row_range.clone()].iter().enumerate() {
                let row_idx = row_range.start + offset;
                let is_selected = multi_snap.contains(&row.id) || selected == Some(row.id);

                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(row_w, ROW_HEIGHT), Sense::click());

                let hovered = resp.hovered();
                let bg = if is_selected {
                    pal.bg_row_selected
                } else if hovered {
                    pal.bg_row_hover
                } else if row_idx % 2 == 1 {
                    pal.bg_row_alt
                } else {
                    Color32::TRANSPARENT
                };

                let painter = ui.painter_at(rect);
                if bg != Color32::TRANSPARENT {
                    painter.rect_filled(rect, CornerRadius::same(3), bg);
                }
                let basket_mark = if self.basket.is_empty() {
                    BasketMark::None
                } else {
                    self.basket.mark(&store.full_path(row.id))
                };
                match basket_mark {
                    BasketMark::Exact => {
                        painter.rect_filled(
                            rect,
                            CornerRadius::same(3),
                            pal.danger.gamma_multiply(0.16),
                        );
                    }
                    BasketMark::Covered => {
                        painter.rect_filled(
                            rect,
                            CornerRadius::same(3),
                            pal.danger.gamma_multiply(0.07),
                        );
                    }
                    BasketMark::None => {}
                }
                if multi_snap.len() > 1 && multi_snap.contains(&row.id) {
                    painter.rect_filled(
                        Rect::from_min_size(rect.min, Vec2::new(3.0, ROW_HEIGHT)),
                        CornerRadius::same(1),
                        Color32::from_rgb(250, 204, 21),
                    );
                }

                let x_name = rect.left();
                let x_logical = x_name + w_name;
                let x_alloc = x_logical + w_logical;
                let x_files = x_alloc + w_alloc;
                let x_dirs = x_files + w_files;
                let x_pct = x_dirs + w_dirs;
                let x_mtime = x_pct + w_pct;

                if !is_selected && !hovered {
                    let active_band = match cur_sort {
                        SortKey::Logical if w_logical > 0.0 => Some((x_logical, w_logical)),
                        SortKey::Allocated if w_alloc > 0.0 => Some((x_alloc, w_alloc)),
                        SortKey::Files if w_files > 0.0 => Some((x_files, w_files)),
                        SortKey::Dirs if w_dirs > 0.0 => Some((x_dirs, w_dirs)),
                        SortKey::Modified if w_mtime > 0.0 => Some((x_mtime, w_mtime)),
                        _ => None,
                    };
                    if let Some((bx, bw)) = active_band {
                        let tint = if dark_mode {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 7)
                        } else {
                            Color32::from_rgba_unmultiplied(15, 23, 42, 9)
                        };
                        painter.rect_filled(
                            Rect::from_min_size(
                                Pos2::new(bx, rect.top()),
                                Vec2::new(bw, ROW_HEIGHT),
                            ),
                            CornerRadius::ZERO,
                            tint,
                        );
                    }
                }

                let ratio = row.percent_of_parent.clamp(0.0, 1.0);
                let is_major = ratio >= 0.40;

                // 1. Name + Icon
                let type_icon_rect = Rect::from_center_size(
                    Pos2::new(x_name + 12.0, rect.center().y),
                    Vec2::splat(14.0),
                );
                let (type_icon, icon_col) = if row.is_dir {
                    (Icon::Folder, pal.folder_tint)
                } else if row.is_symlink {
                    (Icon::Symlink, pal.accent)
                } else {
                    (Icon::File, pal.text_muted)
                };
                paint_icon(&painter, type_icon_rect, type_icon, icon_col);

                let name_x = x_name + 24.0;
                // Rechts in der Namensspalte sitzt das Korb-Symbol (Klick = vormerken).
                let mark_rect = Rect::from_center_size(
                    Pos2::new(x_logical - 14.0, rect.center().y),
                    Vec2::splat(15.0),
                );
                // Klickfläche großzügiger als das Symbol: volle Zeilenhöhe, 28 px breit.
                let mark_hit = Rect::from_min_max(
                    Pos2::new(x_logical - 28.0, rect.top()),
                    Pos2::new(x_logical, rect.bottom()),
                );
                let over_mark = resp.hover_pos().is_some_and(|p| mark_hit.contains(p));
                let name_max_x = (x_logical - 26.0).max(name_x + 20.0);
                if show_inline_name_bar && ratio > 0.002 {
                    let area_w = (name_max_x - name_x).max(0.0);
                    let bar_w = (area_w * ratio).max(3.0);
                    let (fill_col, line_col) = inline_bar_colors(ratio, &settings_snap);
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(name_x - 2.0, rect.top() + 2.0),
                            Pos2::new((name_x - 2.0 + bar_w).min(name_max_x), rect.bottom() - 2.0),
                        ),
                        CornerRadius::same(3),
                        fill_col,
                    );
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(name_x - 2.0, rect.bottom() - 3.5),
                            Pos2::new((name_x - 2.0 + bar_w).min(name_max_x), rect.bottom() - 1.5),
                        ),
                        CornerRadius::same(1),
                        line_col,
                    );
                }

                let name_clip = Rect::from_min_max(
                    Pos2::new(name_x, rect.top()),
                    Pos2::new(name_max_x, rect.bottom()),
                );
                let name_str = store.name_lossy(row.id);
                let display_name = if row.is_hardlink_deduped {
                    format!("{name_str} [HL]")
                } else {
                    name_str.into_owned()
                };
                let text_col = if is_major {
                    pal.accent
                } else if row.is_dir {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };
                let name_font = FontId::proportional(13.0);
                let (shown_name, truncated) =
                    elide_middle_keep_ext(&painter, &display_name, &name_font, name_max_x - name_x);
                painter.with_clip_rect(name_clip).text(
                    Pos2::new(name_x, rect.center().y),
                    Align2::LEFT_CENTER,
                    shown_name,
                    name_font,
                    text_col,
                );
                let mark_col = match basket_mark {
                    BasketMark::Exact => Some(pal.danger),
                    BasketMark::Covered => Some(pal.danger.gamma_multiply(0.45)),
                    BasketMark::None if over_mark => Some(pal.text_primary),
                    BasketMark::None if hovered => Some(pal.text_muted.gamma_multiply(0.7)),
                    BasketMark::None => None,
                };
                if let Some(col) = mark_col {
                    paint_icon(&painter, mark_rect, Icon::Trash, col);
                }
                let resp = if over_mark && row.id != NodeId::ROOT {
                    resp.on_hover_text(tr.basket_mark_tip)
                } else if truncated {
                    resp.on_hover_text(display_name)
                } else {
                    resp
                };

                if w_logical > 0.0 {
                    painter.text(
                        Pos2::new(x_logical + w_logical - 8.0, rect.center().y),
                        Align2::RIGHT_CENTER,
                        format_size_locale(row.logical_size, unit_style, lang),
                        FontId::monospace(12.0),
                        text_col,
                    );
                }

                if w_alloc > 0.0 {
                    painter.text(
                        Pos2::new(x_alloc + w_alloc - 8.0, rect.center().y),
                        Align2::RIGHT_CENTER,
                        format_size_locale(row.allocated_size, unit_style, lang),
                        FontId::monospace(12.0),
                        text_col,
                    );
                }

                if w_files > 0.0 {
                    let f_count = if row.is_dir { row.file_count as u64 } else { 1 };
                    painter.text(
                        Pos2::new(x_files + w_files - 8.0, rect.center().y),
                        Align2::RIGHT_CENTER,
                        format_int_locale(f_count, lang),
                        FontId::monospace(12.0),
                        pal.text_secondary,
                    );
                }

                if w_dirs > 0.0 {
                    let d_count = if row.is_dir { row.dir_count as u64 } else { 0 };
                    painter.text(
                        Pos2::new(x_dirs + w_dirs - 8.0, rect.center().y),
                        Align2::RIGHT_CENTER,
                        format_int_locale(d_count, lang),
                        FontId::monospace(12.0),
                        pal.text_secondary,
                    );
                }

                if w_pct > 0.0 {
                    let bar_rect = Rect::from_min_size(
                        Pos2::new(x_pct + 6.0, rect.center().y - 8.0),
                        Vec2::new(w_pct - 12.0, 16.0),
                    );
                    let pct_lbl = format_percent_locale(ratio, lang);
                    paint_percent_bar(
                        &painter,
                        bar_rect,
                        ratio,
                        ratio,
                        &pct_lbl,
                        &settings_snap,
                        pal,
                    );
                }

                if w_mtime > 0.0 {
                    painter.text(
                        Pos2::new(x_mtime + w_mtime - 6.0, rect.center().y),
                        Align2::RIGHT_CENTER,
                        format_date_locale(row.mtime_secs, lang),
                        FontId::monospace(11.5),
                        pal.text_secondary,
                    );
                }

                if resp.clicked() && over_mark {
                    action = Some(RowAction::ToggleBasket(vec![row.id]));
                } else if resp.middle_clicked() && row.is_dir {
                    action = Some(RowAction::NewTab(store.full_path(row.id)));
                } else if resp.double_clicked() {
                    if row.is_dir {
                        action = Some(RowAction::EnterDir(row.id));
                    } else {
                        action = Some(RowAction::Preview(row.id));
                    }
                } else if resp.clicked() {
                    let (ctrl, shift) =
                        ui.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
                    if shift {
                        action = Some(RowAction::SelectRange {
                            target: row.id,
                            keep_existing: ctrl,
                        });
                    } else if ctrl {
                        action = Some(RowAction::ToggleMultiSelect(row.id));
                    } else {
                        action = Some(RowAction::Select(row.id));
                    }
                }

                resp.context_menu(|ui| {
                    let use_multi = multi_snap.len() > 1 && multi_snap.contains(&row.id);
                    let ctx_targets: Vec<NodeId> = if use_multi {
                        let raw: Vec<NodeId> = multi_snap.iter().copied().collect();
                        store.dedup_selection(&raw)
                    } else if row.id != NodeId::ROOT {
                        vec![row.id]
                    } else {
                        Vec::new()
                    };
                    let ctx_cnt = ctx_targets.len();

                    if ctx_cnt > 1 {
                        ui.label(
                            RichText::new(format!("{ctx_cnt} {}", tr.toast_entries))
                                .strong()
                                .color(Color32::from_rgb(250, 204, 21)),
                        );
                    } else {
                        let nm = store.name_lossy(row.id);
                        ui.label(RichText::new(nm.as_ref()).strong());
                    }
                    ui.separator();

                    if ctx_cnt <= 1 {
                        if row.is_dir {
                            if ui.button(tr.ctx_refresh).clicked() {
                                action = Some(RowAction::Refresh(row.id));
                                ui.close();
                            }
                            ui.separator();
                        } else {
                            if ui.button(tr.ctx_preview).clicked() {
                                action = Some(RowAction::Preview(row.id));
                                ui.close();
                            }
                            if ui.button(tr.ctx_edit).clicked() {
                                action = Some(RowAction::Edit(row.id));
                                ui.close();
                            }
                        }
                    }

                    if !ctx_targets.is_empty() && !settings_snap.move_targets.is_empty() {
                        for (slot_idx, mt) in settings_snap.move_targets.iter().enumerate() {
                            let count_pfx = if ctx_cnt > 1 {
                                format!("{ctx_cnt}× ")
                            } else {
                                String::new()
                            };
                            let label = if settings_snap.move_targets.len() == 1 {
                                format!("{count_pfx}{} „{}“ (M)", tr.ctx_move_to, mt.label)
                            } else {
                                format!(
                                    "{count_pfx}{} {}: „{}“",
                                    tr.ctx_move_to,
                                    slot_idx + 1,
                                    mt.label
                                )
                            };
                            if ui
                                .button(RichText::new(label).color(pal.success))
                                .on_hover_text(mt.path.to_string_lossy().as_ref())
                                .clicked()
                            {
                                action = Some(RowAction::MoveTo(ctx_targets.clone(), slot_idx));
                                ui.close();
                            }
                            let copy_label = if settings_snap.move_targets.len() == 1 {
                                format!("{count_pfx}{} „{}“ (C)", tr.ctx_copy_to, mt.label)
                            } else {
                                format!(
                                    "{count_pfx}{} {}: „{}“",
                                    tr.ctx_copy_to,
                                    slot_idx + 1,
                                    mt.label
                                )
                            };
                            if ui
                                .button(RichText::new(copy_label).color(pal.accent))
                                .on_hover_text(mt.path.to_string_lossy().as_ref())
                                .clicked()
                            {
                                action = Some(RowAction::CopyTo(ctx_targets.clone(), slot_idx));
                                ui.close();
                            }
                        }
                        ui.separator();
                    }

                    if ctx_cnt <= 1 {
                        if !row.is_dir && ui.button(tr.ctx_open_default).clicked() {
                            action = Some(RowAction::OpenDefault(row.id));
                            ui.close();
                        }
                        if !row.is_dir && open_with::supported() {
                            let fp = store.full_path(row.id);
                            if open_with::HAS_SYSTEM_DIALOG {
                                if ui.button(tr.ctx_open_with).clicked() {
                                    action = Some(RowAction::OpenWith(fp, None));
                                    ui.close();
                                }
                            } else {
                                ui.menu_button(tr.ctx_open_with, |ui| {
                                    let apps = open_with::apps_for(&fp);
                                    if apps.is_empty() {
                                        ui.label(
                                            RichText::new(tr.open_with_none).color(pal.text_muted),
                                        );
                                    }
                                    for app in apps {
                                        let label = if app.is_default {
                                            format!("{} ({})", app.name, tr.open_with_default)
                                        } else {
                                            app.name.clone()
                                        };
                                        if ui.button(label).clicked() {
                                            action =
                                                Some(RowAction::OpenWith(fp.clone(), Some(app)));
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        }
                        if ui.button(tr.ctx_open).clicked() {
                            action = Some(RowAction::Open(row.id));
                            ui.close();
                        }
                        if row.is_dir && ui.button(tr.ctx_new_tab).clicked() {
                            action = Some(RowAction::NewTab(store.full_path(row.id)));
                            ui.close();
                        }
                        if row.is_dir {
                            let fp = store.full_path(row.id);
                            let lbl = if pinned_snap.contains(&fp) {
                                tr.ctx_unpin
                            } else {
                                tr.ctx_pin
                            };
                            if ui.button(lbl).clicked() {
                                action = Some(RowAction::TogglePin(fp));
                                ui.close();
                            }
                        }
                        if ui.button(tr.ctx_copy).clicked() {
                            action = Some(RowAction::CopyPath(row.id));
                            ui.close();
                        }
                        if settings_snap.mc_features.file_ops && row.id != NodeId::ROOT {
                            let ren_lbl = if lang == Lang::De {
                                "Umbenennen (Shift+F6)"
                            } else {
                                "Rename (Shift+F6)"
                            };
                            if ui.button(ren_lbl).clicked() {
                                action = Some(RowAction::Rename(row.id));
                                ui.close();
                            }
                        }
                        if settings_snap.mc_features.pro_extras {
                            let chmod_lbl = if lang == Lang::De {
                                "Rechte / chmod..."
                            } else {
                                "Permissions / chmod..."
                            };
                            if ui.button(chmod_lbl).clicked() {
                                action = Some(RowAction::Chmod(row.id));
                                ui.close();
                            }
                            if row.id != NodeId::ROOT {
                                let sym_lbl = if lang == Lang::De {
                                    "Symlink in Ziel/Split anlegen"
                                } else {
                                    "Create symlink in target/split"
                                };
                                if ui.button(sym_lbl).clicked() {
                                    action = Some(RowAction::Symlink(row.id));
                                    ui.close();
                                }
                            }
                        }
                    }
                    if settings_snap.mc_features.pro_extras && !ctx_targets.is_empty() {
                        let arc_lbl =
                            if ctx_cnt == 1 && is_supported_archive(&store.full_path(row.id)) {
                                if lang == Lang::De {
                                    "Archiv entpacken..."
                                } else {
                                    "Extract archive..."
                                }
                            } else if lang == Lang::De {
                                "Als Archiv packen..."
                            } else {
                                "Pack as archive..."
                            };
                        if ui.button(arc_lbl).clicked() {
                            action = Some(RowAction::Archive(ctx_targets.clone()));
                            ui.close();
                        }
                    }

                    if !ctx_targets.is_empty() {
                        if ctx_cnt <= 1 {
                            ui.separator();
                        }
                        let all_marked = ctx_targets
                            .iter()
                            .all(|&id| self.basket.mark(&store.full_path(id)) == BasketMark::Exact);
                        let basket_lbl = if all_marked {
                            tr.ctx_basket_remove
                        } else {
                            tr.ctx_basket_add
                        };
                        if ui.button(basket_lbl).clicked() {
                            action = Some(RowAction::ToggleBasket(ctx_targets.clone()));
                            ui.close();
                        }
                        let trash_lbl = if ctx_cnt > 1 {
                            format!("{ctx_cnt}× {}", tr.ctx_trash)
                        } else {
                            tr.ctx_trash.to_string()
                        };
                        if ui.button(trash_lbl).clicked() {
                            action = Some(RowAction::Trash(ctx_targets.clone()));
                            ui.close();
                        }
                        let perm_lbl = if ctx_cnt > 1 {
                            format!("{ctx_cnt}× {}", tr.ctx_permanent)
                        } else {
                            tr.ctx_permanent.to_string()
                        };
                        if ui
                            .button(RichText::new(perm_lbl).color(pal.danger))
                            .clicked()
                        {
                            action = Some(RowAction::Permanent(ctx_targets.clone()));
                            ui.close();
                        }
                    }
                });
            }
        });
        self.details_scroll = (
            table_out.state.clamped_offset().y,
            table_out.inner_rect.height(),
        );
        let new_h_off = table_out.state.clamped_offset().x;
        if (new_h_off - h_off).abs() > 0.5 {
            ui.ctx().data_mut(|d| d.insert_temp(h_off_id, new_h_off));
            ui.ctx().request_repaint();
        }

        if let Some(act) = action {
            match act {
                RowAction::Select(id) => self.select_single(id),
                RowAction::ToggleMultiSelect(id) => self.toggle_multi_select(id),
                RowAction::SelectRange {
                    target,
                    keep_existing,
                } => self.select_range_in_list(&ordered_ids, target, keep_existing),
                RowAction::EnterDir(id) => {
                    self.multi_selected.clear();
                    self.navigate_to_dir(id, true);
                }
                RowAction::Preview(id) => self.open_preview(id),
                RowAction::Edit(id) => self.open_editor(id),
                RowAction::Rename(id) => self.open_rename_prompt(id),
                RowAction::Chmod(id) => self.open_chmod_prompt(id),
                RowAction::Symlink(id) => self.trigger_symlink_node(id),
                RowAction::Archive(ids) => self.open_archive_prompt(ids),
                RowAction::MoveTo(ids, slot_idx) => self.trigger_move_nodes(ids, Some(slot_idx)),
                RowAction::CopyTo(ids, slot_idx) => self.trigger_copy_nodes(ids, Some(slot_idx)),
                RowAction::Refresh(id) => self.trigger_subtree_refresh(id),
                RowAction::Trash(ids) => self.trigger_trash_nodes(ids),
                RowAction::Permanent(ids) => self.ask_permanent_delete_nodes(ids),
                RowAction::Open(id) => {
                    if let Some(path) = self.vm.store().map(|s| s.full_path(id)) {
                        if let Err(e) = open_in_file_manager(&path) {
                            self.status_toast = Some((e, true));
                        }
                    }
                }
                RowAction::OpenDefault(id) => {
                    if let Some(path) = self.vm.store().map(|s| s.full_path(id)) {
                        if let Err(e) = open_path_externally(&path) {
                            self.status_toast = Some((e, true));
                        }
                    }
                }
                RowAction::NewTab(path) => self.new_tab(path),
                RowAction::OpenWith(path, app) => {
                    let res = match app {
                        Some(app) => open_with::launch(&app, &path),
                        None => open_with::system_dialog(&path),
                    };
                    if let Err(e) = res {
                        self.status_toast = Some((e, true));
                    }
                }
                RowAction::TogglePin(p) => self.toggle_pin(p),
                RowAction::ToggleBasket(ids) => self.toggle_basket_nodes(&ids),
                RowAction::CopyPath(id) => {
                    if let Some(path) = self.vm.store().map(|s| s.full_path(id)) {
                        ui.ctx().copy_text(path.to_string_lossy().into_owned());
                        self.status_toast = Some((tr.toast_copied.into(), false));
                    }
                }
            }
        }
    }

    pub(super) fn show_top_files_table(&mut self, ui: &mut egui::Ui) {
        self.ensure_lists_cache();
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let unit_style = self.settings.size_unit_style;
        let focus_dir = self.nav_dir;
        let size_mode = self.vm.size_mode();

        let mut reveal_file: Option<NodeId> = None;
        let mut trash_file: Option<NodeId> = None;
        let mut move_file: Option<NodeId> = None;
        let mut preview_file: Option<NodeId> = None;
        let mut basket_toggle: Option<NodeId> = None;
        let has_move_target = !self.settings.move_targets.is_empty();

        let store = self.vm.store().unwrap();
        let focus_total = store
            .get(focus_dir)
            .map(|n| match size_mode {
                SizeMode::Allocated => n.allocated_size,
                SizeMode::Logical => n.logical_size,
            })
            .unwrap_or(1)
            .max(1);

        let max_file_size = self
            .lists_cache
            .top_files
            .first()
            .and_then(|&id| store.get(id))
            .map(|n| match size_mode {
                SizeMode::Allocated => n.allocated_size,
                SizeMode::Logical => n.logical_size,
            })
            .unwrap_or(1)
            .max(1);

        ui.label(
            RichText::new(format!(
                "{} {}",
                tr.top_files_header,
                store.full_path(focus_dir).display()
            ))
            .size(12.5)
            .color(pal.text_secondary),
        );
        ui.separator();

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.lists_cache.top_files.is_empty() {
                    ui.label(RichText::new(tr.top_files_empty).color(pal.text_muted));
                    return;
                }
                for (rank, &fid) in self.lists_cache.top_files.iter().enumerate() {
                    let Some(n) = store.get(fid) else { continue };
                    if n.is_deleted() {
                        continue;
                    }
                    let sz = match size_mode {
                        SizeMode::Allocated => n.allocated_size,
                        SizeMode::Logical => n.logical_size,
                    };
                    let share_dir = (sz as f64 / focus_total as f64) as f32;
                    let rel_to_top = (sz as f64 / max_file_size as f64) as f32;
                    let full = store.full_path(fid);
                    let mark = if self.basket.is_empty() {
                        BasketMark::None
                    } else {
                        self.basket.mark(&full)
                    };

                    ui.horizontal(|ui| {
                        let mut checked = mark != BasketMark::None;
                        if ui
                            .add_enabled(
                                mark != BasketMark::Covered,
                                egui::Checkbox::without_text(&mut checked),
                            )
                            .on_hover_text(tr.basket_mark_tip)
                            .changed()
                        {
                            basket_toggle = Some(fid);
                        }
                        ui.label(
                            RichText::new(format!("{:>3}.", rank + 1))
                                .monospace()
                                .size(12.0)
                                .color(pal.text_muted),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{:>10}",
                                format_size_locale(sz, unit_style, lang)
                            ))
                            .monospace()
                            .size(12.5)
                            .color(pal.text_primary),
                        );
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(112.0, 17.0), Sense::hover());
                        let pct_lbl = format_percent_locale(share_dir, lang);
                        paint_percent_bar(
                            ui.painter(),
                            bar_rect,
                            rel_to_top,
                            rel_to_top,
                            &pct_lbl,
                            &self.settings,
                            pal,
                        );
                        ui.label(
                            RichText::new(format_date_locale(n.mtime_secs, lang))
                                .monospace()
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(full.to_string_lossy().as_ref())
                                        .size(12.5)
                                        .color(pal.text_primary),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            reveal_file = Some(fid);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_only_button(
                                ui,
                                Icon::Trash,
                                pal.text_primary,
                                pal,
                                true,
                                tr.trash_tip,
                            )
                            .clicked()
                            {
                                trash_file = Some(fid);
                            }
                            if icon_only_button(
                                ui,
                                Icon::MoveTo,
                                pal.success,
                                pal,
                                has_move_target,
                                tr.move_tip,
                            )
                            .clicked()
                            {
                                move_file = Some(fid);
                            }
                            if icon_only_button(
                                ui,
                                Icon::Preview,
                                pal.text_primary,
                                pal,
                                true,
                                tr.preview_tip,
                            )
                            .clicked()
                            {
                                preview_file = Some(fid);
                            }
                        });
                    });
                }
            });

        if let Some(fid) = reveal_file {
            if let Some(parent) = self
                .vm
                .store()
                .and_then(|s| s.get(fid))
                .map(|n| n.parent)
                .filter(|p| p.is_some())
            {
                self.navigate_to_dir(parent, true);
            }
            let _ = self.vm.dispatch(Command::Select(Some(fid)));
            self.main_view = MainView::Details;
        }
        if let Some(id) = preview_file {
            self.open_preview(id);
        }
        if let Some(id) = move_file {
            self.trigger_move(id, None);
        }
        if let Some(id) = trash_file {
            self.trigger_trash(id);
        }
        if let Some(id) = basket_toggle {
            self.toggle_basket_nodes(&[id]);
        }
    }

    pub(super) fn show_extensions_table(&mut self, ui: &mut egui::Ui) {
        self.ensure_lists_cache();
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let unit_style = self.settings.size_unit_style;
        let focus_dir = self.nav_dir;
        let size_mode = self.vm.size_mode();

        let store = self.vm.store().unwrap();
        let total_ext: u64 = self
            .lists_cache
            .extensions
            .iter()
            .map(|(_, st)| match size_mode {
                SizeMode::Allocated => st.allocated_size,
                SizeMode::Logical => st.logical_size,
            })
            .sum::<u64>()
            .max(1);

        ui.label(
            RichText::new(format!(
                "{} {}",
                tr.extensions_header,
                store.full_path(focus_dir).display()
            ))
            .size(12.5)
            .color(pal.text_secondary),
        );
        ui.separator();

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (ext, st) in &self.lists_cache.extensions {
                    let sz = match size_mode {
                        SizeMode::Allocated => st.allocated_size,
                        SizeMode::Logical => st.logical_size,
                    };
                    let ratio = (sz as f64 / total_ext as f64) as f32;
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{:<17}",
                                dirsize_core::ext_display(ext, self.settings.lang == Lang::De)
                            ))
                            .monospace()
                            .strong()
                            .size(12.5),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{:>11}",
                                format_size_locale(sz, unit_style, lang)
                            ))
                            .monospace()
                            .size(12.5)
                            .color(pal.text_primary),
                        );
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(118.0, 17.0), Sense::hover());
                        let pct_lbl = format_percent_locale(ratio, lang);
                        paint_percent_bar(
                            ui.painter(),
                            bar_rect,
                            ratio,
                            ratio,
                            &pct_lbl,
                            &self.settings,
                            pal,
                        );
                        ui.label(
                            RichText::new(format!(
                                "{:>11} {}",
                                format_int_locale(st.file_count, lang),
                                tr.files_unit
                            ))
                            .monospace()
                            .size(12.0)
                            .color(pal.text_secondary),
                        );
                    });
                }
            });
    }

    pub(super) fn show_welcome(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let tr = self.settings.lang.strings();
        ui.vertical_centered(|ui| {
            ui.add_space(64.0);
            ui.label(
                RichText::new("K-LANI DirectorySize (k-dirsize)")
                    .size(26.0)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(tr.welcome_sub)
                    .size(14.0)
                    .color(pal.text_secondary),
            );
            ui.add_space(24.0);

            let mounts = self.mounts.clone();
            ui.horizontal_wrapped(|ui| {
                ui.add_space(16.0);
                for m in mounts {
                    let label = format!("{} {}", m.label, tr.scan_drive_suffix);
                    if icon_text_button(
                        ui,
                        if m.label == "Home" {
                            Icon::Folder
                        } else {
                            Icon::Drive
                        },
                        &label,
                        pal.accent,
                        pal.text_primary,
                        pal.bg_elevated,
                        pal.border,
                        Some(m.path.to_string_lossy().as_ref()),
                    )
                    .clicked()
                    {
                        self.start_scan(m.path);
                    }
                }
            });
        });
    }
}
