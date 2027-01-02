use super::*;
use basket::BasketMark;

impl DirectorySizeApp {
    pub(super) fn show_file_header(&mut self, ui: &mut egui::Ui, right: bool) -> FileColumns {
        let tree = !right && self.size_tree_active();
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let unit_style = self.settings.size_unit_style;
        let vm = if right {
            &self.secondary_pane.as_ref().unwrap().vm
        } else {
            &self.vm
        };
        let cur_sort = vm.sort_key();
        let cur_desc = vm.sort_desc();
        let percent_mode = self.settings.percent_mode;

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
            if tree {
                (ui.available_width() * 0.26).clamp(180.0, 340.0)
            } else {
                126.0
            }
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
        let menu_ctx = HdrMenuCtx {
            tr,
            cur_sort,
            cur_desc,
            unit_style,
            percent_mode,
            filter_active: !vm.filter().is_empty(),
            search_ok: self.settings.mc_features.search_filter && vm.store().is_some(),
            name_w_custom: self.settings.name_col_width.is_some(),
            visible: HdrCol::ALL.map(|c| col_visible(&self.settings, c)),
        };
        let mut hdr_action: Option<HdrAction> = None;
        hdr_ui.horizontal(|ui| {
            let header_btn = |ui: &mut egui::Ui,
                              width: f32,
                              label: &str,
                              sort_dir: Option<bool>|
             -> egui::Response {
                let active = sort_dir.is_some();
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::click());
                let col = if active {
                    pal.accent
                } else if resp.hovered() {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };
                let p = ui.painter_at(rect);
                let galley = p.layout_no_wrap(label.to_string(), FontId::proportional(11.8), col);
                let arrow_gap = if active { 11.0 } else { 0.0 };
                let total_w = galley.size().x + arrow_gap;
                let start_x = if tree && label == tr.col_name {
                    rect.left() + 10.0
                } else {
                    (rect.center().x - total_w * 0.5).max(rect.left() + 4.0)
                };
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
                resp
            };

            let dir_for = |key: SortKey| -> Option<bool> {
                if cur_sort == key {
                    Some(cur_desc)
                } else {
                    None
                }
            };
            let pct_key = match percent_mode {
                SizeMode::Allocated => SortKey::Allocated,
                SizeMode::Logical => SortKey::Logical,
            };

            for col in HdrCol::ALL {
                let width = match col {
                    HdrCol::Name => w_name,
                    HdrCol::Logical => w_logical,
                    HdrCol::Allocated => w_alloc,
                    HdrCol::Files => w_files,
                    HdrCol::Dirs => w_dirs,
                    HdrCol::Percent => w_pct,
                    HdrCol::Mtime => w_mtime,
                };
                if width <= 0.0 {
                    continue;
                }
                let key = col.sort_key(pct_key);
                // Prozent-Spalte sortiert über die Größen-Spalte und zeigt daher keinen Pfeil.
                let arrow = if col == HdrCol::Percent {
                    None
                } else {
                    dir_for(key)
                };
                let label = if tree && col == HdrCol::Percent {
                    lang.text("Anteil am Elternordner", "Share of parent")
                } else {
                    col.title(tr, percent_mode)
                };
                let resp = header_btn(ui, width, label, arrow);
                if resp.clicked() {
                    // Name startet A–Z, Zahlen/Datum starten mit dem größten/neuesten Wert.
                    let first_desc = col != HdrCol::Name;
                    hdr_action = Some(HdrAction::Sort(
                        key,
                        if cur_sort == key {
                            !cur_desc
                        } else {
                            first_desc
                        },
                    ));
                }
                resp.context_menu(|ui| {
                    if let Some(a) = header_menu(ui, col, key, &menu_ctx) {
                        hdr_action = Some(a);
                    }
                });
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
                resp.context_menu(|ui| {
                    if let Some(a) = header_menu(ui, HdrCol::Name, SortKey::Name, &menu_ctx) {
                        hdr_action = Some(a);
                    }
                });
            }
        }
        ui.separator();

        if let Some(a) = hdr_action {
            let ctx = ui.ctx().clone();
            self.apply_header_action(&ctx, a, right);
        }

        FileColumns([w_name, w_logical, w_alloc, w_files, w_dirs, w_pct, w_mtime])
    }

    pub(super) fn show_details_table(&mut self, ui: &mut egui::Ui) {
        let tree = self.size_tree_active();
        let row_height = if tree { 30.0 } else { ROW_HEIGHT };
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let columns = self.show_file_header(ui, false);
        let FileColumns([w_name, w_logical, w_alloc, w_files, w_dirs, w_pct, w_mtime]) = columns;
        let total_w = columns.width();
        let cur_sort = self.vm.sort_key();
        let h_off_id = ui.make_persistent_id("details_table_hoff");
        let h_off: f32 = ui.ctx().data(|d| d.get_temp(h_off_id)).unwrap_or_default();
        let jump = self
            .view_restore
            .as_ref()
            .filter(|r| r.view == MainView::Details)
            .and_then(|r| r.selected.as_ref())
            .and_then(|p| self.vm.store().and_then(|s| s.find_node_by_path(p)));
        self.sync_min_keep(jump);
        let rows = self.details_rows();
        let large = (self.min_size() > 0).then(|| self.large_rows());
        self.show_hidden_rest(
            ui,
            large
                .as_ref()
                .and_then(|l| l.rest.get(&self.nav_dir).copied()),
        );
        let mut restore_offset = None;
        if let Some(r) = self.view_restore.take_if(|r| r.view == MainView::Details) {
            let ids: Vec<NodeId> = rows.iter().map(|r| r.id).collect();
            let remembered = r
                .selected
                .as_ref()
                .and_then(|p| self.vm.store().and_then(|s| s.find_node_by_path(p)));
            if let Some(id) =
                app_actions::restore_pick(&ids, remembered, r.selected.is_some(), r.row)
            {
                self.select_single(id);
            }
            restore_offset = Some(r.scroll);
        }
        let selected = self.vm.selected();
        let show_inline_name_bar = self.settings.show_name_inline_bar;
        let dark_mode = self.settings.dark_mode;
        let settings_snap = self.settings.clone();

        enum RowAction {
            Select(NodeId),
            ToggleMultiSelect(NodeId),
            SelectRange { target: NodeId, keep_existing: bool },
            ToggleFolder(NodeId),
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
            ToggleExclude(PathBuf),
        }
        let mut action: Option<RowAction> = None;
        let pinned_snap: Vec<PathBuf> = self
            .settings
            .bookmarks
            .iter()
            .map(|b| b.path.clone())
            .collect();
        let multi_snap: HashSet<_> = if self.multi_selected.is_empty() {
            HashSet::new()
        } else {
            rows.iter()
                .map(|r| r.id)
                .filter(|id| self.multi_selected.contains(id))
                .collect()
        };
        // "What is this, can it go?" for well-known folders and cleanup finds.
        let explain_rules = super::ui_cleanup::rules_from(&self.settings);
        let explain_home = dirsize_core::cleanup::user_home();
        let explain_de = lang == Lang::De;
        let mut explain_cache = std::mem::take(&mut self.explain_cache);
        let explain_key = (
            self.vm.store().map(|s| s.generation()).unwrap_or(0),
            explain_de,
        );
        if explain_cache.key != explain_key {
            explain_cache = ExplainCache {
                key: explain_key,
                map: HashMap::new(),
            };
        }

        let mut table_scroll = ScrollArea::both()
            .id_salt("details_table_scroll")
            .auto_shrink([false, false]);
        let pitch = row_height + ui.spacing().item_spacing.y;
        let sel_row = || selected.and_then(|s| rows.iter().position(|r| r.id == s));
        if std::mem::take(&mut self.kbd_scroll) {
            let (cur, view_h) = self.details_scroll;
            if let Some(off) = sel_row().and_then(|i| scroll_offset_for_row(i, pitch, cur, view_h))
            {
                table_scroll = table_scroll.vertical_scroll_offset(off);
            }
        }
        if std::mem::take(&mut self.center_selected) {
            // Sprung aus einer anderen Ansicht: Zeile mittig zeigen (auch wenn die Liste
            // noch nie gezeichnet wurde und ihre Höhe unbekannt ist).
            if let Some(i) = sel_row() {
                let view_h = match self.details_scroll.1 {
                    h if h > 0.0 => h,
                    _ => ui.available_height(),
                };
                let off = (i as f32 * pitch - (view_h - pitch) / 2.0).max(0.0);
                table_scroll = table_scroll.vertical_scroll_offset(off);
            }
        }
        if let Some(off) = restore_offset {
            table_scroll = table_scroll.vertical_scroll_offset(off);
        }
        let table_out = table_scroll.show_rows(ui, row_height, rows.len(), |ui, row_range| {
            let store = self.vm.store().unwrap();
            let row_w = total_w.max(ui.available_width());

            for (offset, row) in rows[row_range.clone()].iter().enumerate() {
                let row_idx = row_range.start + offset;
                let is_selected = multi_snap.contains(&row.id) || selected == Some(row.id);

                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(row_w, row_height), Sense::click_and_drag());
                if resp.drag_started_by(egui::PointerButton::Primary) && row.id != NodeId::ROOT {
                    let paths = if multi_snap.len() > 1 && multi_snap.contains(&row.id) {
                        multi_snap.iter().map(|&id| store.full_path(id)).collect()
                    } else {
                        vec![store.full_path(row.id)]
                    };
                    resp.dnd_set_drag_payload(ui_basket::CollectDrag(paths));
                }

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
                    painter.rect_filled(rect, CornerRadius::ZERO, bg);
                }
                let basket_mark = if self.basket.is_empty() {
                    BasketMark::None
                } else {
                    self.basket.mark(&store.full_path(row.id))
                };
                if multi_snap.len() > 1 && multi_snap.contains(&row.id) {
                    painter.rect_filled(
                        Rect::from_min_size(rect.min, Vec2::new(3.0, row_height)),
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

                let indent = if tree {
                    (16.0 * f32::from(row.depth.saturating_sub(1))).min((w_name - 100.0).max(0.0))
                } else {
                    0.0
                };
                let branch_x = x_name + indent + 10.0;
                let branch_hit = tree
                    && row.has_children
                    && resp
                        .hover_pos()
                        .is_some_and(|p| (p.x - branch_x).abs() <= 10.0);
                if tree && row.has_children {
                    paint_icon(
                        &painter,
                        Rect::from_center_size(
                            Pos2::new(branch_x, rect.center().y),
                            Vec2::splat(13.0),
                        ),
                        if row.is_expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        pal.text_secondary,
                    );
                }
                let x_name = x_name + indent + if tree { 20.0 } else { 0.0 };
                // 1. Name + Icon
                let type_icon_rect = Rect::from_center_size(
                    Pos2::new(x_name + 12.0, rect.center().y),
                    Vec2::splat(18.0),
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
                        CornerRadius::ZERO,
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
                let excluded = row.is_dir && store.is_excluded(row.id);
                let display_name = if row.is_hardlink_deduped {
                    format!("{name_str} [HL]")
                } else if excluded {
                    format!("{name_str} · {}", tr.excluded_tag)
                } else {
                    name_str.into_owned()
                };
                let text_col = if excluded || basket_mark != BasketMark::None {
                    pal.text_muted
                } else if is_major {
                    pal.accent
                } else if row.is_dir {
                    pal.text_primary
                } else {
                    pal.text_secondary
                };
                let name_font = FontId::proportional(if tree { 15.0 } else { 13.0 });
                let (shown_name, truncated) =
                    elide_middle_keep_ext(&painter, &display_name, &name_font, name_max_x - name_x);
                let name_rect = painter.with_clip_rect(name_clip).text(
                    Pos2::new(name_x, rect.center().y),
                    Align2::LEFT_CENTER,
                    shown_name,
                    name_font,
                    text_col,
                );
                let explanation = if row.id == NodeId::ROOT {
                    None
                } else {
                    explain_cache
                        .map
                        .entry(row.id)
                        .or_insert_with(|| {
                            dirsize_core::explain::explain(
                                store,
                                row.id,
                                &explain_rules,
                                explain_home.as_deref(),
                                explain_de,
                            )
                        })
                        .clone()
                };
                let mut tail_x = name_rect.right() + 8.0;
                if let Some(e) = &explanation {
                    let category = dirsize_core::explain::managed_folder(&store.full_path(row.id));
                    if let Some(kind) = category {
                        let label = painter.with_clip_rect(name_clip).text(
                            Pos2::new(tail_x, rect.center().y),
                            Align2::LEFT_CENTER,
                            kind.label(explain_de),
                            FontId::proportional(11.),
                            pal.text_secondary,
                        );
                        tail_x = label.right() + 8.0;
                    } else {
                        // Small "i" badge after the name, colored by the verdict.
                        let c = Pos2::new(name_rect.right() + 10.0, rect.center().y);
                        tail_x = c.x + 14.0;
                        if c.x + 6.0 < name_max_x {
                            let col = verdict_color(e.verdict);
                            painter.circle_stroke(c, 6.0, egui::Stroke::new(1.2, col));
                            painter.text(
                                c,
                                Align2::CENTER_CENTER,
                                "i",
                                FontId::proportional(10.0),
                                col,
                            );
                        }
                    }
                }
                // An open folder says what the size limit hides in it.
                if let Some(rest) = large
                    .as_ref()
                    .filter(|_| tree && row.is_expanded)
                    .and_then(|l| l.rest.get(&row.id))
                {
                    let galley = painter.layout_no_wrap(
                        format!("+ {}", self.rest_text(*rest)),
                        FontId::proportional(11.),
                        pal.text_muted,
                    );
                    if tail_x + galley.size().x <= name_max_x {
                        let y = rect.center().y - galley.size().y / 2.0;
                        painter.galley(Pos2::new(tail_x, y), galley, pal.text_muted);
                    }
                }
                let mark_col = match basket_mark {
                    BasketMark::Exact => Some(pal.text_muted),
                    BasketMark::Covered => Some(pal.text_muted),
                    BasketMark::None if over_mark => Some(pal.text_primary),
                    BasketMark::None if hovered => Some(pal.text_muted.gamma_multiply(0.7)),
                    BasketMark::None => None,
                };
                if let Some(col) = mark_col {
                    paint_icon(&painter, mark_rect, Icon::Trash, col);
                }
                let resp = if over_mark && row.id != NodeId::ROOT {
                    resp.on_hover_text(tr.basket_mark_tip)
                } else if let Some(e) = &explanation {
                    let title = display_name.clone();
                    resp.on_hover_ui(|ui| {
                        ui.set_max_width(380.0);
                        explanation_ui(ui, &title, e, explain_de);
                    })
                } else if truncated {
                    resp.on_hover_text(display_name)
                } else {
                    resp
                };

                let tree_bar = tree.then(|| {
                    if basket_mark != BasketMark::None {
                        pal.text_muted
                    } else {
                        heatmap_color(ratio, &settings_snap)
                    }
                });
                columns.paint_values(&painter, rect, row, &settings_snap, pal, text_col, tree_bar);

                if tree && resp.double_clicked() && row.is_dir {
                    // The first click already selected and toggled this folder.
                } else if resp.clicked() && branch_hit {
                    action = Some(RowAction::ToggleFolder(row.id));
                } else if resp.clicked() && over_mark {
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
                    } else if tree && row.has_children {
                        action = Some(RowAction::ToggleFolder(row.id));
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
                        if let Some(e) = &explanation {
                            ui.set_max_width(380.0);
                            explanation_ui(ui, "", e, explain_de);
                        }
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
                                action = Some(RowAction::TogglePin(fp.clone()));
                                ui.close();
                            }
                            if row.id != NodeId::ROOT {
                                let fp_s = fp.to_string_lossy();
                                let listed =
                                    settings_snap.scan_excludes.iter().any(|e| e.value == fp_s);
                                let lbl = if listed {
                                    tr.ctx_unexclude
                                } else {
                                    tr.ctx_exclude
                                };
                                if ui.button(lbl).clicked() {
                                    action = Some(RowAction::ToggleExclude(fp));
                                    ui.close();
                                }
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
        self.explain_cache = explain_cache;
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
                RowAction::ToggleFolder(id) => self.toggle_tree_folder(id),
                RowAction::Select(id) => self.select_single(id),
                RowAction::ToggleMultiSelect(id) => self.toggle_multi_select(id),
                RowAction::SelectRange {
                    target,
                    keep_existing,
                } => {
                    let ids: Vec<_> = rows.iter().map(|r| r.id).collect();
                    self.select_range_in_list(&ids, target, keep_existing);
                }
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
                RowAction::ToggleExclude(p) => self.toggle_exclude_path(&p),
                RowAction::CopyPath(id) => {
                    if let Some(path) = self.vm.store().map(|s| s.full_path(id)) {
                        ui.ctx().copy_text(path.to_string_lossy().into_owned());
                        self.status_toast = Some((tr.toast_copied.into(), false));
                    }
                }
            }
        }
    }

    fn top_file_controls(
        &mut self,
        ui: &mut egui::Ui,
    ) -> Option<dirsize_analysis::report::FormatKind> {
        use dirsize_analysis::report::FormatKind;
        let de = self.settings.lang == Lang::De;
        let mut export = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(if de { "Dateiendung" } else { "Extension" });
            ui.add(
                TextEdit::singleline(&mut self.top_filter_input.extension)
                    .desired_width(64.0)
                    .hint_text(".zip"),
            );
            ui.label("Min. MiB");
            ui.add(egui::DragValue::new(&mut self.top_filter_input.min_mib));
            ui.label(if de {
                "Tage seit Änderung ≥"
            } else {
                "Days since modified ≥"
            });
            ui.add(egui::DragValue::new(
                &mut self.top_filter_input.min_age_days,
            ));
            if ui
                .add_enabled(
                    self.top_filter_input != self.top_filter,
                    egui::Button::new(if de { "Anwenden" } else { "Apply" }),
                )
                .clicked()
            {
                self.top_filter = self.top_filter_input.clone();
                self.lists_cache.focus_dir = None;
            }
            if ui
                .add_enabled(
                    self.top_filter != Default::default()
                        || self.top_filter_input != Default::default(),
                    egui::Button::new(if de { "Zurücksetzen" } else { "Reset" }),
                )
                .clicked()
            {
                self.top_filter = Default::default();
                self.top_filter_input = Default::default();
                self.lists_cache.focus_dir = None;
            }
            ui.separator();
            for (label, format) in [
                ("CSV…", FormatKind::Csv),
                ("HTML…", FormatKind::Html),
                ("Excel…", FormatKind::Xlsx),
                ("PDF…", FormatKind::Pdf),
            ] {
                if ui
                    .add_enabled(
                        !self.vm.is_busy() && self.top_filter == self.top_filter_input,
                        egui::Button::new(label),
                    )
                    .on_hover_text(if de {
                        "Zielordner für die angezeigte Trefferliste wählen"
                    } else {
                        "Choose a destination folder for the displayed results"
                    })
                    .clicked()
                {
                    export = Some(format);
                }
            }
        });
        export
    }

    fn export_top_files(&mut self, format: dirsize_analysis::report::FormatKind) {
        let Some(folder) = pick_folder_dialog(None) else {
            return;
        };
        let Some(store) = self.vm.store() else { return };
        let ext = format.extension();
        let stamp = dirsize_core::report::filename_timestamp();
        let path = folder.join(format!("k-dirsize-top-{stamp}.{ext}"));
        let de = self.settings.lang == Lang::De;
        let result = platform::require_destination_access(&path).and_then(|_| {
            format
                .save(
                    &path,
                    store,
                    self.nav_dir,
                    &self.lists_cache.top_files,
                    de,
                    &self.export_columns,
                )
                .map_err(|e| e.to_string())
        });
        self.status_toast = Some(match result {
            Ok(()) => (
                format!(
                    "{} {}",
                    if de { "Gespeichert unter" } else { "Saved to" },
                    path.display()
                ),
                false,
            ),
            Err(error) => (error, true),
        });
    }

    pub(super) fn show_top_files_table(&mut self, ui: &mut egui::Ui) {
        self.ensure_lists_cache();
        self.analysis_filters(ui);
        let export = self.top_file_controls(ui);
        self.ensure_lists_cache();
        if let Some(format) = export {
            self.export_top_files(format);
        }
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let unit_style = self.settings.size_unit_style;
        let focus_dir = self.nav_dir;
        let size_mode = self.vm.size_mode();

        let mut top_restore_offset = None;
        if let Some(r) = self.view_restore.take_if(|r| r.view == MainView::TopFiles) {
            let list = self.visible_top_files();
            let remembered = r
                .selected
                .as_ref()
                .and_then(|p| self.vm.store().and_then(|s| s.find_node_by_path(p)));
            self.top_sel =
                app_actions::restore_pick(&list, remembered, r.selected.is_some(), r.row);
            top_restore_offset = Some(r.scroll);
        }
        let top_sel = self.top_sel;
        let row_sel_bg = self.palette.bg_row_selected;

        let mut reveal_file: Option<NodeId> = None;
        let mut picked_file: Option<NodeId> = None;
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

        let mut top_area = ScrollArea::vertical()
            .id_salt("top_files_scroll")
            .auto_shrink([false, false]);
        if let Some(off) = top_restore_offset {
            top_area = top_area.vertical_scroll_offset(off);
        }
        let top_out = top_area.show(ui, |ui| {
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

                let fill = if top_sel == Some(fid) {
                    row_sel_bg
                } else {
                    Color32::TRANSPARENT
                };
                let top_row = egui::Frame::new().fill(fill).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if reviewed_toggle(ui, self.analysis.reviewed.contains(&fid))
                            .on_hover_text(if lang == Lang::De {
                                "Als geprüft markieren"
                            } else {
                                "Mark as reviewed"
                            })
                            .clicked()
                        {
                            if !self.analysis.reviewed.remove(&fid) {
                                self.analysis.reviewed.insert(fid);
                            }
                            self.lists_cache.focus_dir = None;
                        }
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
                            picked_file = Some(fid);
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
                                picked_file = Some(fid);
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
                                picked_file = Some(fid);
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
                                picked_file = Some(fid);
                            }
                        });
                    })
                });
                if top_row.response.contains_pointer() {
                    picked_file = Some(fid);
                }
            }
        });
        self.top_scroll = top_out.state.clamped_offset().y;

        if let Some(id) = picked_file {
            self.top_sel = Some(id);
        }
        if let Some(fid) = reveal_file {
            self.reveal_from_top_files(fid);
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
}

#[derive(Copy, Clone)]
pub(super) struct FileColumns(pub [f32; 7]);

impl FileColumns {
    pub fn width(&self) -> f32 {
        self.0.iter().sum()
    }
    #[allow(clippy::too_many_arguments)]
    pub fn paint_values(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        row: &dirsize_viewmodel::VisibleRow,
        settings: &AppSettings,
        pal: theme::Palette,
        text_col: Color32,
        tree_bar: Option<Color32>,
    ) {
        let [w_name, w_logical, w_alloc, w_files, w_dirs, w_pct, w_mtime] = self.0;
        let x_logical = rect.left() + w_name;
        let x_alloc = x_logical + w_logical;
        let x_files = x_alloc + w_alloc;
        let x_dirs = x_files + w_files;
        let x_pct = x_dirs + w_dirs;
        let x_mtime = x_pct + w_pct;
        let lang = settings.lang;
        let unit_style = settings.size_unit_style;
        let ratio = row.percent_of_parent.clamp(0.0, 1.0);
        if w_logical > 0.0 {
            painter.text(
                Pos2::new(x_logical + w_logical - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format_size_locale(row.logical_size, unit_style, lang),
                FontId::proportional(12.0),
                text_col,
            );
        }

        if w_alloc > 0.0 {
            painter.text(
                Pos2::new(x_alloc + w_alloc - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format_size_locale(row.allocated_size, unit_style, lang),
                FontId::proportional(12.0),
                text_col,
            );
        }

        if w_files > 0.0 {
            let f_count = if row.is_dir { row.file_count as u64 } else { 1 };
            painter.text(
                Pos2::new(x_files + w_files - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format_int_locale(f_count, lang),
                FontId::proportional(12.0),
                pal.text_secondary,
            );
        }

        if w_dirs > 0.0 {
            let d_count = if row.is_dir { row.dir_count as u64 } else { 0 };
            painter.text(
                Pos2::new(x_dirs + w_dirs - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format_int_locale(d_count, lang),
                FontId::proportional(12.0),
                pal.text_secondary,
            );
        }

        if let Some(color) = tree_bar.filter(|_| w_pct > 0.0) {
            let y = rect.center().y;
            let track = Rect::from_min_max(
                Pos2::new(x_pct + 12.0, y - 2.0),
                Pos2::new(x_pct + w_pct - 66.0, y + 2.0),
            );
            painter.rect_filled(track, 0, pal.bar_track);
            let fill =
                Rect::from_min_size(track.min, Vec2::new(track.width() * ratio, track.height()));
            painter.rect_filled(fill, 0, color);
            painter.text(
                Pos2::new(x_pct + w_pct - 8.0, y),
                Align2::RIGHT_CENTER,
                format_percent_locale(ratio, lang),
                FontId::proportional(12.0),
                pal.text_secondary,
            );
        } else if w_pct > 0.0 {
            let bar_rect = Rect::from_min_size(
                Pos2::new(x_pct + 6.0, rect.center().y - 8.0),
                Vec2::new(w_pct - 12.0, 16.0),
            );
            let pct_lbl = format_percent_locale(ratio, lang);
            paint_percent_bar(painter, bar_rect, ratio, ratio, &pct_lbl, settings, pal);
        }

        if w_mtime > 0.0 {
            painter.text(
                Pos2::new(x_mtime + w_mtime - 6.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format_date_locale(row.mtime_secs, lang),
                FontId::proportional(11.5),
                pal.text_secondary,
            );
        }
    }
}

/// Spalten der Detailtabelle in Anzeigereihenfolge (für das Kopfzeilen-Kontextmenü).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(super) enum HdrCol {
    Name,
    Logical,
    Allocated,
    Files,
    Dirs,
    Percent,
    Mtime,
}

impl HdrCol {
    pub(super) const ALL: [HdrCol; 7] = [
        HdrCol::Name,
        HdrCol::Logical,
        HdrCol::Allocated,
        HdrCol::Files,
        HdrCol::Dirs,
        HdrCol::Percent,
        HdrCol::Mtime,
    ];

    fn sort_key(self, pct_key: SortKey) -> SortKey {
        match self {
            HdrCol::Name => SortKey::Name,
            HdrCol::Logical => SortKey::Logical,
            HdrCol::Allocated => SortKey::Allocated,
            HdrCol::Files => SortKey::Files,
            HdrCol::Dirs => SortKey::Dirs,
            HdrCol::Percent => pct_key,
            HdrCol::Mtime => SortKey::Modified,
        }
    }

    fn title(self, tr: &'static i18n::Strings, percent_mode: SizeMode) -> &'static str {
        match self {
            HdrCol::Name => tr.col_name,
            HdrCol::Logical => tr.col_size,
            HdrCol::Allocated => tr.col_allocated,
            HdrCol::Files => tr.col_files,
            HdrCol::Dirs => tr.col_dirs,
            HdrCol::Percent => match percent_mode {
                SizeMode::Allocated => tr.col_percent_alloc,
                SizeMode::Logical => tr.col_percent_logical,
            },
            HdrCol::Mtime => tr.col_mtime,
        }
    }
}

/// Sichtbarkeits-Schalter einer Spalte; die Name-Spalte ist immer sichtbar (`None`).
pub(super) fn col_visible_mut(s: &mut AppSettings, col: HdrCol) -> Option<&mut bool> {
    match col {
        HdrCol::Name => None,
        HdrCol::Logical => Some(&mut s.show_col_logical),
        HdrCol::Allocated => Some(&mut s.show_col_allocated),
        HdrCol::Files => Some(&mut s.show_col_files),
        HdrCol::Dirs => Some(&mut s.show_col_dirs),
        HdrCol::Percent => Some(&mut s.show_col_percent),
        HdrCol::Mtime => Some(&mut s.show_col_mtime),
    }
}

pub(super) fn col_visible(s: &AppSettings, col: HdrCol) -> bool {
    match col {
        HdrCol::Name => true,
        HdrCol::Logical => s.show_col_logical,
        HdrCol::Allocated => s.show_col_allocated,
        HdrCol::Files => s.show_col_files,
        HdrCol::Dirs => s.show_col_dirs,
        HdrCol::Percent => s.show_col_percent,
        HdrCol::Mtime => s.show_col_mtime,
    }
}

/// Was im Kopfzeilen-Kontextmenü gewählt wurde; wird nach dem Zeichnen der Kopfzeile angewandt.
#[derive(Copy, Clone, PartialEq, Debug)]
pub(super) enum HdrAction {
    Sort(SortKey, bool),
    DefaultSort,
    Hide(HdrCol),
    Toggle(HdrCol),
    ShowAll,
    FocusFilter,
    ClearFilter,
    OpenSearch,
    AutoNameWidth,
    Units(SizeUnitStyle),
    PercentBasis(SizeMode),
    CopyList,
}

struct HdrMenuCtx {
    tr: &'static i18n::Strings,
    cur_sort: SortKey,
    cur_desc: bool,
    unit_style: SizeUnitStyle,
    percent_mode: SizeMode,
    filter_active: bool,
    search_ok: bool,
    name_w_custom: bool,
    visible: [bool; 7],
}

fn header_menu(ui: &mut egui::Ui, col: HdrCol, key: SortKey, c: &HdrMenuCtx) -> Option<HdrAction> {
    let tr = c.tr;
    let mut out = None;
    fn pick(ui: &mut egui::Ui, resp: egui::Response, a: HdrAction, out: &mut Option<HdrAction>) {
        if resp.clicked() {
            *out = Some(a);
            ui.close();
        }
    }

    ui.label(RichText::new(col.title(tr, c.percent_mode)).strong());
    ui.separator();

    let sorted_here = c.cur_sort == key;
    let r = ui.radio(sorted_here && !c.cur_desc, tr.hdr_sort_asc);
    pick(ui, r, HdrAction::Sort(key, false), &mut out);
    let r = ui.radio(sorted_here && c.cur_desc, tr.hdr_sort_desc);
    pick(ui, r, HdrAction::Sort(key, true), &mut out);
    let r = ui.button(tr.hdr_sort_default);
    pick(ui, r, HdrAction::DefaultSort, &mut out);

    match col {
        HdrCol::Name => {
            ui.separator();
            let r = ui.button(tr.hdr_filter);
            pick(ui, r, HdrAction::FocusFilter, &mut out);
            if c.filter_active {
                let r = ui.button(tr.hdr_filter_clear);
                pick(ui, r, HdrAction::ClearFilter, &mut out);
            }
            if c.search_ok {
                let r = ui.add(egui::Button::new(tr.hdr_search).shortcut_text(
                    if cfg!(target_os = "macos") {
                        "Cmd+F"
                    } else {
                        tr.hdr_search_key
                    },
                ));
                pick(ui, r, HdrAction::OpenSearch, &mut out);
            }
            if c.name_w_custom {
                let r = ui.button(tr.hdr_auto_width);
                pick(ui, r, HdrAction::AutoNameWidth, &mut out);
            }
        }
        HdrCol::Logical | HdrCol::Allocated => {
            ui.separator();
            ui.menu_button(tr.hdr_units, |ui| {
                for (style, label) in [
                    (SizeUnitStyle::BinaryShort, tr.set_units_short),
                    (SizeUnitStyle::BinaryIec, tr.set_units_iec),
                    (SizeUnitStyle::DecimalSi, tr.set_units_si),
                ] {
                    let r = ui.radio(c.unit_style == style, label);
                    pick(ui, r, HdrAction::Units(style), &mut out);
                }
            });
        }
        HdrCol::Percent => {
            ui.separator();
            ui.menu_button(tr.hdr_percent_basis, |ui| {
                for (mode, label) in [
                    (SizeMode::Allocated, tr.allocated),
                    (SizeMode::Logical, tr.logical),
                ] {
                    let r = ui.radio(c.percent_mode == mode, label);
                    pick(ui, r, HdrAction::PercentBasis(mode), &mut out);
                }
            });
        }
        HdrCol::Files | HdrCol::Dirs | HdrCol::Mtime => {}
    }

    ui.separator();
    if col != HdrCol::Name {
        let r = ui.button(tr.hdr_hide);
        pick(ui, r, HdrAction::Hide(col), &mut out);
    }
    ui.menu_button(tr.hdr_columns, |ui| {
        for (i, other) in HdrCol::ALL.into_iter().enumerate() {
            if other == HdrCol::Name {
                continue;
            }
            let mut on = c.visible[i];
            // Bleibt offen, damit mehrere Spalten nacheinander umgeschaltet werden können.
            if ui
                .checkbox(&mut on, other.title(tr, c.percent_mode))
                .clicked()
            {
                out = Some(HdrAction::Toggle(other));
            }
        }
    });
    if c.visible.iter().any(|v| !v) {
        let r = ui.button(tr.hdr_show_all);
        pick(ui, r, HdrAction::ShowAll, &mut out);
    }

    ui.separator();
    let r = ui.button(tr.hdr_copy_list);
    pick(ui, r, HdrAction::CopyList, &mut out);
    out
}

/// Sichtbare Zeilen als Tabulator-getrennter Text (eine Kopfzeile, dann eine Zeile je Eintrag).
pub(super) fn details_list_tsv(
    store: &dirsize_core::TreeStore,
    rows: &[dirsize_viewmodel::VisibleRow],
    s: &AppSettings,
) -> String {
    let tr = s.lang.strings();
    let cols: Vec<HdrCol> = HdrCol::ALL
        .into_iter()
        .filter(|&c| col_visible(s, c))
        .collect();
    let clean = |t: &str| t.replace(['\t', '\n', '\r'], " ");
    let mut out = cols
        .iter()
        .map(|c| c.title(tr, s.percent_mode))
        .collect::<Vec<_>>()
        .join("\t");
    out.push('\n');
    for row in rows {
        let cells: Vec<String> = cols
            .iter()
            .map(|c| match c {
                HdrCol::Name => clean(&store.name_lossy(row.id)),
                HdrCol::Logical => format_size_locale(row.logical_size, s.size_unit_style, s.lang),
                HdrCol::Allocated => {
                    format_size_locale(row.allocated_size, s.size_unit_style, s.lang)
                }
                HdrCol::Files => {
                    format_int_locale(if row.is_dir { row.file_count as u64 } else { 1 }, s.lang)
                }
                HdrCol::Dirs => {
                    format_int_locale(if row.is_dir { row.dir_count as u64 } else { 0 }, s.lang)
                }
                HdrCol::Percent => {
                    format_percent_locale(row.percent_of_parent.clamp(0.0, 1.0), s.lang)
                }
                HdrCol::Mtime => format_date_locale(row.mtime_secs, s.lang),
            })
            .collect();
        out.push_str(&cells.join("\t"));
        out.push('\n');
    }
    out
}

impl DirectorySizeApp {
    fn apply_header_action(&mut self, ctx: &egui::Context, a: HdrAction, right: bool) {
        let vm = if right {
            &mut self.secondary_pane.as_mut().unwrap().vm
        } else {
            &mut self.vm
        };
        match a {
            HdrAction::Sort(key, descending) => {
                self.selection_anchor = None;
                let _ = vm.dispatch(Command::SetSort { key, descending });
                if let Some(sp) = self.secondary_pane.as_mut().filter(|_| right) {
                    sp.anchor = None;
                    sp.scroll_to_sel = sp.selected.is_some();
                }
            }
            HdrAction::DefaultSort => {
                let cmd = self
                    .settings
                    .default_sort
                    .command(self.settings.percent_mode);
                let _ = vm.dispatch(cmd);
            }
            HdrAction::Hide(col) => {
                if let Some(v) = col_visible_mut(&mut self.settings, col) {
                    *v = false;
                    self.save_settings();
                }
            }
            HdrAction::Toggle(col) => {
                if let Some(v) = col_visible_mut(&mut self.settings, col) {
                    *v = !*v;
                    self.save_settings();
                }
            }
            HdrAction::ShowAll => {
                for col in HdrCol::ALL {
                    if let Some(v) = col_visible_mut(&mut self.settings, col) {
                        *v = true;
                    }
                }
                self.save_settings();
            }
            HdrAction::FocusFilter => {
                self.right_active = right;
                self.focus_filter = true;
            }
            HdrAction::ClearFilter => {
                let _ = vm.dispatch(Command::SetFilter(String::new()));
                if right {
                    self.secondary_pane.as_mut().unwrap().filter_input.clear();
                } else {
                    self.filter_input.clear();
                }
            }
            HdrAction::OpenSearch => {
                self.search_modal = Some(GuiSearchModal {
                    right,
                    query: String::new(),
                    results: Vec::new(),
                });
            }
            HdrAction::AutoNameWidth => {
                self.settings.name_col_width = None;
                self.save_settings();
            }
            HdrAction::Units(style) => {
                self.settings.size_unit_style = style;
                self.save_settings();
            }
            HdrAction::PercentBasis(mode) => {
                self.settings.percent_mode = mode;
                let _ = self.vm.dispatch(Command::SetSizeMode(mode));
                if let Some(sp) = &mut self.secondary_pane {
                    let _ = sp.vm.dispatch(Command::SetSizeMode(mode));
                }
                self.save_settings();
            }
            HdrAction::CopyList => {
                let (store, rows) = if right {
                    let sp = self.secondary_pane.as_ref().unwrap();
                    (sp.vm.store(), sp.vm.children_rows(sp.nav_dir))
                } else {
                    (self.vm.store(), self.details_rows())
                };
                let Some(store) = store else {
                    return;
                };
                let text = details_list_tsv(store, &rows, &self.settings);
                ctx.copy_text(text);
                self.status_toast =
                    Some((self.settings.lang.strings().toast_list_copied.into(), false));
            }
        }
    }
}

/// Color for "can it go?": green = can go, amber = only with the right tool, blue = keep.
pub(super) fn verdict_color(v: dirsize_core::explain::Verdict) -> Color32 {
    use dirsize_core::explain::Verdict;
    match v {
        Verdict::CanGo => Color32::from_rgb(34, 197, 94),
        Verdict::Review | Verdict::UseTool => Color32::from_rgb(245, 158, 11),
        Verdict::Keep => Color32::from_rgb(96, 165, 250),
    }
}

/// Body of the "What is this?" tooltip and context-menu block.
pub(super) fn explanation_ui(
    ui: &mut egui::Ui,
    title: &str,
    e: &dirsize_core::explain::Explanation,
    de: bool,
) {
    if !title.is_empty() {
        ui.label(RichText::new(title).strong());
    }
    ui.label(
        RichText::new(e.verdict.label(de))
            .strong()
            .color(verdict_color(e.verdict)),
    );
    code_label(ui, &e.what);
    code_label(ui, &e.how);
}

/// Label in which `backtick` parts are shown as monospace (commands to type).
fn code_label(ui: &mut egui::Ui, text: &str) {
    let style = ui.style();
    let body = egui::TextStyle::Body.resolve(style);
    let mono = FontId::proportional(body.size - 0.5);
    let color = ui.visuals().text_color();
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    for (i, part) in text.split('`').enumerate() {
        if part.is_empty() {
            continue;
        }
        let format = if i % 2 == 1 {
            egui::TextFormat {
                font_id: mono.clone(),
                color,
                background: ui.visuals().code_bg_color,
                ..Default::default()
            }
        } else {
            egui::TextFormat::simple(body.clone(), color)
        };
        job.append(part, 0.0, format);
    }
    ui.label(job);
}

/// "Reviewed" toggle of a Top files row: a painted check mark, because the default fonts
/// have no glyph for ✓ (it showed as an empty box).
fn reviewed_toggle(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
    let visuals = ui.style().interact_selectable(&resp, on);
    let painter = ui.painter();
    if on || resp.hovered() {
        painter.rect_filled(rect.shrink(1.0), 3.0, visuals.weak_bg_fill);
    }
    let color = if on {
        visuals.fg_stroke.color
    } else {
        ui.visuals().weak_text_color()
    };
    let c = rect.center();
    let pts = vec![
        c + egui::vec2(-4.5, 0.5),
        c + egui::vec2(-1.5, 3.5),
        c + egui::vec2(4.5, -3.5),
    ];
    painter.add(egui::Shape::line(
        pts,
        egui::Stroke::new(if on { 2.0 } else { 1.2 }, color),
    ));
    resp
}

#[cfg(test)]
mod header_menu_tests {
    use super::*;
    use std::fs;

    #[test]
    fn name_column_cannot_be_hidden_and_others_toggle() {
        let mut s = AppSettings::default();
        assert!(col_visible_mut(&mut s, HdrCol::Name).is_none());
        assert!(col_visible(&s, HdrCol::Name));
        for col in HdrCol::ALL.into_iter().skip(1) {
            *col_visible_mut(&mut s, col).unwrap() = false;
            assert!(!col_visible(&s, col), "{col:?}");
        }
    }

    #[test]
    fn percent_column_sorts_by_the_percent_basis() {
        assert_eq!(HdrCol::Percent.sort_key(SortKey::Logical), SortKey::Logical);
        assert_eq!(
            HdrCol::Percent.sort_key(SortKey::Allocated),
            SortKey::Allocated
        );
        assert_eq!(
            HdrCol::Mtime.sort_key(SortKey::Allocated),
            SortKey::Modified
        );
    }

    #[test]
    fn copied_list_has_one_line_per_row_and_only_visible_columns() {
        let base = std::env::temp_dir().join(format!("k-dirsize-hdr-tsv-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("sub")).unwrap();
        fs::write(base.join("a.txt"), b"hello").unwrap();
        fs::write(base.join("sub").join("b.bin"), vec![0u8; 4096]).unwrap();

        let mut vm = ViewModel::default();
        vm.set_audit_log_enabled(false);
        vm.dispatch(Command::ScanSync {
            path: base.clone(),
            options: dirsize_scanner::ScanOptions::default(),
        })
        .unwrap();
        let store = vm.store().unwrap();
        let rows = vm.children_rows(NodeId::ROOT);

        let s = AppSettings {
            show_col_logical: true,
            show_col_mtime: true,
            show_col_dirs: false,
            show_col_percent: false,
            ..Default::default()
        };
        let tsv = details_list_tsv(store, &rows, &s);
        let lines: Vec<&str> = tsv.lines().collect();
        assert_eq!(lines.len(), rows.len() + 1);
        let tr = s.lang.strings();
        let header: Vec<&str> = lines[0].split('\t').collect();
        assert_eq!(header[0], tr.col_name);
        assert!(!header.contains(&tr.col_dirs));
        assert_eq!(header.len(), 5);
        assert!(lines[1..].iter().all(|l| l.split('\t').count() == 5));
        assert!(lines.iter().any(|l| l.starts_with("a.txt\t")));
        assert!(lines.iter().any(|l| l.starts_with("sub\t")));
        let _ = fs::remove_dir_all(&base);
    }
}
