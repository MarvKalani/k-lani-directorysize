use super::*;
use dirsize_viewmodel::Rest;
use std::f32::consts::{FRAC_PI_2, TAU};

const COLORS: [[u8; 3]; 8] = [
    [236, 182, 98],
    [77, 186, 165],
    [104, 159, 220],
    [218, 123, 101],
    [169, 150, 210],
    [174, 191, 110],
    [80, 176, 200],
    [215, 151, 179],
];
fn ink(i: usize, pal: Palette) -> Color32 {
    COLORS
        .get(i)
        .map_or(pal.text_muted, |&[r, g, b]| Color32::from_rgb(r, g, b))
}
#[derive(Default)]
pub(super) struct Overview {
    key: Option<(NodeId, bool, u64)>,
    pub(super) files: bool,
    pub(super) rows: Vec<NodeId>,
    /// What the size limit leaves out of `rows`.
    pub(super) rest: Rest,
}
impl Overview {
    pub(super) fn update(&mut self, store: &TreeStore, dir: NodeId, area: &scope::Scope, min: u64) {
        let key = (dir, self.files, min);
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.rows = if self.files {
            dirsize_core::report::FileFilter::default().largest_with(
                store,
                dir,
                100,
                true,
                0,
                |id, n| area.contains(id) && n.allocated_size > 0,
            )
        } else {
            let mut rows: Vec<_> = store
                .children(dir)
                .filter(|&id| area.totals(store, id).0 > 0)
                .collect();
            rows.sort_unstable_by(|&a, &b| {
                area.totals(store, b)
                    .0
                    .cmp(&area.totals(store, a).0)
                    .then_with(|| store.name_bytes(a).cmp(store.name_bytes(b)))
            });
            rows
        };
        self.rest = Rest::default();
        // Largest first: everything after the first small entry is small, too.
        let all = self.rows.len();
        let shown = self
            .rows
            .partition_point(|&id| area.totals(store, id).0 >= min);
        if shown < all {
            self.rows.truncate(shown);
            let (bytes, files) = area.totals(store, dir);
            let listed: u64 = self.rows.iter().map(|&id| area.totals(store, id).0).sum();
            self.rest = Rest {
                // The file list is a top 100; its rest is every other file of the folder.
                entries: if self.files {
                    (files as u64).saturating_sub(shown as u64)
                } else {
                    (all - shown) as u64
                },
                bytes: bytes.saturating_sub(listed),
            };
        }
    }
}

fn name(store: &TreeStore, id: NodeId) -> String {
    if id == NodeId::ROOT {
        let p = store.root_path();
        p.file_name()
            .unwrap_or(p.as_os_str())
            .to_string_lossy()
            .into_owned()
    } else {
        store.name_lossy(id).into_owned()
    }
}

impl DirectorySizeApp {
    pub(super) fn guide_overview(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let l = self.settings.lang;
        let Some(store) = self.vm.store() else { return };
        let dir = self.nav_dir;
        let folder = store.get(dir).unwrap();
        let path = store.full_path(dir);
        let mut target = None;
        let mut ignore = None;
        let mut next = false;
        let limit = self.limit();
        let mut new_limit = None;
        let unit = self.settings.size_unit_style;
        let fmt = |n| format_size_locale(n, unit, l);
        let projection = &self.guide.area;
        let (total, file_count) = projection.totals(store, dir);
        if !self.vm.last_scan_stopped() {
            self.guide
                .profiles
                .detect(store, projection, &self.settings.ignored_profiles);
        }
        let view = &mut self.guide.overview;
        let compact = ui.available_width() < 730. || ui.available_height() < 375.;
        ui.horizontal(|ui| {
            if folder.parent.is_some()
                && icon_only_button(
                    ui,
                    Icon::ArrowLeft,
                    pal.text_primary,
                    pal,
                    true,
                    l.text("Eine Ebene zurück", "Up one level"),
                )
                .clicked()
            {
                target = Some(folder.parent);
            }
            ui.add(
                egui::Label::new(
                    RichText::new(path.display().to_string())
                        .color(pal.text_secondary)
                        .size(14.),
                )
                .truncate(),
            )
            .on_hover_text(path.display().to_string());
        });
        if !projection.complete(dir) {
            ui.label(RichText::new(l.text("Geschützte und ausgeschlossene Inhalte sind aus den Größen und Anteilen herausgerechnet.","Sizes and percentages exclude protected and ignored content.")).size(13.).color(pal.accent));
        }
        ui.add_space(if compact { 3. } else { 12. });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(l.text("Größte Einträge", "Largest items"))
                    .font(theme::title_font(if compact { 20. } else { 26. })),
            );
            ui.add_space(16.);
            ui.selectable_value(
                &mut view.files,
                false,
                l.text("Ordner und Dateien", "Folders and files"),
            );
            ui.selectable_value(
                &mut view.files,
                true,
                l.text("Größte Dateien", "Largest files"),
            );
            self.guide.profiles.button(ui, l, pal);
            ui.separator();
            new_limit = limit.switch(ui);
            new_limit = limit.menu(ui, pal).or(new_limit);
        });
        view.update(store, dir, projection, limit.bytes());
        ui.add_space(10.);
        let rows = &view.rows;
        let bytes = |i: usize| projection.totals(store, rows[i]).0;
        let share = |b: u64| (b as f64 / total.max(1) as f64).min(1.) as f32;
        let footer = if ui.available_width() < 670. {
            95.
        } else {
            73.
        };
        let height = (ui.available_height() - footer).max(85.);
        let width = ui.available_width();
        let chart = if width >= 650. && height >= 208. {
            (width * 0.39).min(height).min(455.)
        } else {
            0.
        };
        let gap = if chart > 0. { 30. } else { 0. };
        let (area, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let mid = Pos2::new(area.left() + chart * 0.5, area.center().y);
        let list = Rect::from_min_max(area.min + Vec2::new(chart + gap, 0.), area.max);
        let mut hot = None;
        let mut chart_hit = None;
        let mut scroll_more = false;
        let radius = chart * 0.46;
        let visible = rows.len().min(COLORS.len());
        let mut angles = Vec::new();
        if chart > 0. {
            let chart_rect = Rect::from_center_size(mid, Vec2::splat(chart));
            let hit = ui.interact(
                chart_rect,
                ui.scope_id().with("usage-chart"),
                Sense::click(),
            );
            let angle = hit
                .hover_pos()
                .map(|pos| pos - mid)
                .filter(|d| d.length() >= radius * 0.63 && d.length() <= radius)
                .map(|d| (d.angle() + FRAC_PI_2).rem_euclid(TAU));
            let mut start = 0.;
            for i in 0..=visible {
                let end = if i < visible {
                    (start + TAU * share(bytes(i))).min(TAU)
                } else {
                    TAU
                };
                if angle.is_some_and(|a| a >= start && a < end)
                    && (i < visible || rows.len() > visible || view.rest.entries > 0)
                {
                    chart_hit = Some(i);
                    if hit.clicked() {
                        if i < visible {
                            target = Some(rows[i]);
                        } else {
                            scroll_more = rows.len() > visible;
                        }
                    }
                }
                angles.push((start, end));
                start = end;
            }
            if chart_hit.is_some() {
                hit.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        }
        let mut body = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("usage-list")
                .max_rect(list)
                .layout(Layout::top_down(Align::Min)),
        );
        body.set_clip_rect(list.intersect(ui.clip_rect()));
        if chart == 0. {
            body.strong(format!(
                "{} {} · {} {}",
                fmt(total),
                l.text("sichtbar", "visible"),
                file_count,
                l.text("Dateien", "files")
            ));
        }
        if rows.is_empty() {
            body.label(if view.rest.entries > 0 {
                l.text("Nichts in dieser Größe.", "Nothing of this size.")
            } else { l.text(
                "Keine passenden Einträge. Geschützte und ausgeschlossene Bereiche sind ausgeblendet.",
                "No matching items. Protected and excluded locations are hidden.",
            ) });
        }
        let row_height = if height > 400. { 48. } else { 39. };
        body.spacing_mut().item_spacing.y = 0.;
        let mut scroll = ScrollArea::vertical().id_salt(("usage", dir, view.files));
        if scroll_more {
            scroll = scroll.vertical_scroll_offset(row_height * visible as f32);
        }
        scroll.show_rows(&mut body, row_height, rows.len(), |ui, range| {
            for i in range {
                let id = rows[i];
                let n = store.get(id).unwrap();
                let (r, resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), row_height),
                    Sense::click(),
                );
                if resp.hovered() {
                    hot = Some(i);
                }
                if resp.clicked() {
                    target = Some(id);
                }
                let active = resp.hovered() || resp.has_focus() || chart_hit == Some(i);
                let p = ui.painter_at(r);
                if active {
                    p.rect_filled(r, 0, pal.bg_row_hover);
                }
                let full = store.full_path(id);
                let label = if view.files {
                    full.strip_prefix(&path)
                        .unwrap_or(&full)
                        .display()
                        .to_string()
                } else {
                    name(store, id)
                };
                let c = ink(i, pal);
                let y = r.center().y;
                let x = r.left() + 8.;
                let edge = r.right() - 6.;
                let bar = if r.width() > 465. {
                    (r.width() * 0.22).min(196.)
                } else {
                    0.
                };
                let pct = if r.width() > 380. { 72. } else { 0. };
                let end = edge - 126. - bar - pct;
                p.line_segment(
                    [r.left_bottom(), r.right_bottom()],
                    Stroke::new(1., pal.border),
                );
                p.rect_filled(
                    Rect::from_center_size(Pos2::new(x + 2., y), Vec2::new(4., 20.)),
                    0,
                    c,
                );
                paint_icon(
                    &p,
                    Rect::from_center_size(Pos2::new(x + 23., y), Vec2::splat(18.)),
                    if n.is_dir() { Icon::Folder } else { Icon::File },
                    if n.is_dir() {
                        pal.folder_tint
                    } else {
                        pal.text_secondary
                    },
                );
                let font = FontId::proportional(15.);
                let (shown, _) = elide_middle_keep_ext(&p, &label, &font, (end - x - 46.).max(40.));
                p.text(
                    Pos2::new(x + 41., y),
                    Align2::LEFT_CENTER,
                    shown,
                    font,
                    pal.text_primary,
                );
                if bar > 0. {
                    let track = Rect::from_min_size(Pos2::new(end, y - 3.), Vec2::new(bar, 6.));
                    p.rect_filled(track, 0, pal.bar_track);
                    p.rect_filled(
                        Rect::from_min_size(track.min, Vec2::new(bar * share(bytes(i)), 6.)),
                        0,
                        c,
                    );
                }
                if pct > 0. {
                    p.text(
                        Pos2::new(edge - 126., y),
                        Align2::RIGHT_CENTER,
                        format_percent_locale(share(bytes(i)), l),
                        FontId::proportional(13.),
                        pal.text_secondary,
                    );
                }
                p.text(
                    Pos2::new(edge - 24., y),
                    Align2::RIGHT_CENTER,
                    fmt(bytes(i)),
                    FontId::proportional(15.),
                    pal.text_primary,
                );
                paint_icon(
                    &p,
                    Rect::from_center_size(Pos2::new(edge - 6., y), Vec2::splat(15.)),
                    if n.is_dir() {
                        Icon::ChevronRight
                    } else {
                        Icon::Preview
                    },
                    pal.text_muted,
                );
                resp.context_menu(|ui| {
                    if ui
                        .button(l.text("Ausblenden und nie vorschlagen", "Hide and never suggest"))
                        .clicked()
                    {
                        ignore = Some(full.clone());
                        ui.close();
                    }
                });
                resp.on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(full.display().to_string());
            }
        });
        if chart > 0. {
            let focus = chart_hit.or(hot);
            let mut mesh = egui::Mesh::default();
            let mut remainder = total;
            for (i, &(a, b)) in angles.iter().enumerate() {
                if i < visible {
                    remainder = remainder.saturating_sub(bytes(i));
                }
                let other = i == visible;
                let chosen = focus.is_some_and(|k| k.min(visible) == i);
                let mut color = if other { pal.bar_track } else { ink(i, pal) };
                if !chosen && focus.is_some() {
                    color = color.lerp_to_gamma(pal.bg_base, 0.27);
                }
                let gap = (1.1 / radius).min((b - a) * 0.15);
                ui_rings::append_sector(
                    &mut mesh,
                    mid,
                    (a + gap, b - gap),
                    (radius * 0.63, radius + if chosen { 5. } else { 0. }),
                    color,
                    pal,
                    false,
                );
            }
            let p = ui.painter();
            p.add(egui::Shape::mesh(mesh));
            let (label, value, detail) = match focus {
                Some(i) if i < rows.len() && !(chart_hit.is_some() && i == visible) => (
                    name(store, rows[i]),
                    bytes(i),
                    format_percent_locale(share(bytes(i)), l),
                ),
                Some(_) => (
                    l.text("Weitere", "Other").into(),
                    remainder,
                    format_percent_locale(share(remainder), l),
                ),
                None => (
                    l.text("Sichtbare Daten", "Visible data").into(),
                    total,
                    format!(
                        "{} {}",
                        format_int_locale(file_count as u64, l),
                        l.text("Dateien", "files")
                    ),
                ),
            };
            let font = FontId::proportional((chart * 0.041).clamp(12., 16.));
            let (short, _) = elide_middle_keep_ext(p, &label, &font, radius * 1.04);
            let dy = chart * 0.084;
            p.text(
                mid - Vec2::new(0., dy),
                Align2::CENTER_CENTER,
                short,
                font,
                pal.text_secondary,
            );
            p.text(
                mid,
                Align2::CENTER_CENTER,
                fmt(value),
                theme::title_font((chart * 0.079).clamp(17., 34.)),
                pal.text_primary,
            );
            p.text(
                mid + Vec2::new(0., dy),
                Align2::CENTER_CENTER,
                detail,
                FontId::proportional((chart * 0.039).clamp(11., 15.)),
                pal.text_secondary,
            );
        }
        ui.add_space(8.);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if view.rest.entries > 0 {
                new_limit = limit.show_rest(ui, pal, view.rest).or(new_limit);
            } else {
                ui.label(
                    RichText::new(l.text(
                        "Ordner öffnen oder eine Datei in der Vorschau ansehen.",
                        "Open a folder or preview a file.",
                    ))
                    .color(pal.text_secondary),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                next = primary(
                    ui,
                    pal,
                    l.text("Aufräumvorschläge ansehen  →", "See cleanup suggestions  →"),
                    true,
                )
                .clicked();
            });
        });
        if let Some(limit) = new_limit {
            self.set_limit(limit);
            return;
        }
        if let Some(p) = ignore {
            self.never_suggest(p);
            return;
        }
        if let Some(id) = target {
            if store.get(id).is_some_and(|n| n.is_dir()) {
                self.navigate_to_dir(id, false);
            } else {
                self.open_preview(id);
            }
        }
        if next {
            self.guide.step = Step::Suggestions;
        }
    }
}
