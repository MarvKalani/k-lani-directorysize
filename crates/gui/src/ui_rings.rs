//! Ring chart (sunburst) of the open folder: up to six levels outwards, so big files deep in
//! the tree show up as their own pieces on the outer rings. Each top-level branch keeps
//! its colour in the chart and the legend. The outer scale measures share of the open folder.
//! Clicking a folder opens it, clicking the centre goes up.

use super::*;
use dirsize_core::TreeStore;
use std::cell::Cell;
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) struct Rings {
    key: (u64, NodeId, SizeMode),
    arcs: Vec<Arc>,
    total: u64,
    levels: usize,
    /// Legend row under the mouse in the last frame (the legend is drawn after the ring).
    legend_hover: Cell<Option<usize>>,
    legend_scope: NodeId,
}

struct Arc {
    id: Option<NodeId>,
    parent: NodeId,
    depth: u8,
    from: f32,
    to: f32,
    bytes: u64,
    /// Colour family: index of the top-level entry this arc belongs to.
    family: usize,
    is_dir: bool,
}

/// Marker for "many small entries" (neutral colour).
const OTHER: usize = usize::MAX;
const LEVELS: u8 = 6;
/// Radius of the centre hole, as a share of the chart radius.
const HOLE: f32 = 0.33;
const LEGEND_ROWS: usize = 14;

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Inner and outer radius of a level, as a share of the chart radius; outer rings are thinner.
fn band(depth: u8, levels: usize) -> (f32, f32) {
    const W: [f32; LEVELS as usize] = [1.0, 0.85, 0.72, 0.6, 0.5, 0.42];
    let sum: f32 = W[..levels].iter().sum();
    let scale = (1.0 - HOLE) / sum;
    let d = (depth as usize).min(W.len() - 1);
    let inner = HOLE + W[..d].iter().sum::<f32>() * scale;
    (inner, inner + W[d] * scale)
}

impl Rings {
    fn new(store: &TreeStore, key: (u64, NodeId, SizeMode)) -> Self {
        let size = |id| {
            store
                .get(id)
                .map(|n| {
                    if key.2 == SizeMode::Allocated {
                        n.allocated_size
                    } else {
                        n.logical_size
                    }
                })
                .unwrap_or(0)
        };
        let mut rings = Self {
            key,
            arcs: Vec::new(),
            total: size(key.1),
            levels: 1,
            legend_hover: Cell::new(None),
            legend_scope: key.1,
        };
        let mut pending = vec![(key.1, 0u8, 0., TAU, None)];
        while let Some((parent, depth, from, to, family)) = pending.pop() {
            let total = size(parent);
            if total == 0 {
                continue;
            }
            // Only arcs large enough to see and hit; the rest shares one neutral arc.
            let mut large: Vec<_> = store
                .children(parent)
                .filter_map(|id| {
                    let bytes = size(id);
                    let angle = (to - from) * (bytes as f64 / total as f64) as f32;
                    (angle >= 0.02 && bytes > 0).then_some((bytes, id, angle))
                })
                .collect();
            large.sort_by_key(|&(size, id, _)| (std::cmp::Reverse(size), id.0));
            let (mut cursor, mut remaining) = (from, total);
            for (i, (bytes, id, angle)) in large.into_iter().enumerate() {
                let next = (cursor + angle).min(to);
                let family = family.unwrap_or(i);
                let is_dir = store.get(id).is_some_and(|n| n.is_dir());
                rings.arcs.push(Arc {
                    id: Some(id),
                    parent,
                    depth,
                    from: cursor,
                    to: next,
                    bytes,
                    family,
                    is_dir,
                });
                if depth + 1 < LEVELS && is_dir {
                    pending.push((id, depth + 1, cursor, next, Some(family)));
                }
                remaining = remaining.saturating_sub(bytes);
                cursor = next;
            }
            if remaining > 0 && to - cursor > 0.002 {
                rings.arcs.push(Arc {
                    id: None,
                    parent,
                    depth,
                    from: cursor,
                    to,
                    bytes: remaining,
                    family: family.unwrap_or(OTHER),
                    is_dir: false,
                })
            }
        }
        rings.levels = rings
            .arcs
            .iter()
            .map(|a| a.depth as usize + 1)
            .max()
            .unwrap_or(1);
        rings
    }

    fn color(&self, arc: &Arc, pal: &Palette) -> Color32 {
        // Interleave warm and cool branches. Depth changes the lightness, not the hue.
        const INKS: [[u8; 3]; 8] = [
            [58, 158, 148],
            [221, 163, 83],
            [105, 148, 193],
            [207, 117, 89],
            [153, 170, 104],
            [166, 130, 170],
            [95, 169, 189],
            [185, 143, 111],
        ];
        if arc.family == OTHER {
            return lerp(pal.text_muted, pal.bg_base, 0.38);
        }
        let [r, g, b] = INKS[arc.family % INKS.len()];
        let ink = Color32::from_rgb(r, g, b);
        let tint = arc.depth as f32 * 0.085 + if arc.is_dir { 0.0 } else { 0.13 };
        let paper = Color32::from_rgb(241, 238, 216);
        let color = lerp(ink, paper, tint);
        if arc.id.is_none() {
            lerp(color, pal.bg_base, 0.32)
        } else {
            color
        }
    }

    /// Is `arc` on the branch of `focus` (the arc itself, a parent or a child of it)?
    fn related(arc: &Arc, focus: &Arc) -> bool {
        let inside = |a: &Arc, b: &Arc| a.from >= b.from - 1e-4 && a.to <= b.to + 1e-4;
        (arc.depth >= focus.depth && inside(arc, focus))
            || (arc.depth < focus.depth && inside(focus, arc))
    }
}

/// Annular sector as a closed outline (outer edge forwards, inner edge back).
fn sector_points(center: Pos2, inner: f32, outer: f32, from: f32, to: f32) -> Vec<Pos2> {
    let steps = ((to - from) * outer / 4.).ceil().max(1.) as usize;
    let at = |r: f32, i: usize| {
        let t = from + (to - from) * i as f32 / steps as f32 - FRAC_PI_2;
        center + Vec2::angled(t) * r
    };
    let mut pts: Vec<Pos2> = (0..=steps).map(|i| at(outer, i)).collect();
    pts.extend((0..=steps).rev().map(|i| at(inner, i)));
    pts
}

fn fill_sector(painter: &egui::Painter, pts: &[Pos2], inner: Color32, outer: Color32) {
    let n = pts.len() / 2;
    let mut mesh = egui::Mesh::default();
    for i in 0..n {
        mesh.colored_vertex(pts[i], outer);
        mesh.colored_vertex(pts[pts.len() - 1 - i], inner);
        if i > 0 {
            let k = (2 * i) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k, k - 1, k + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Prefer horizontal names. Rotate tangentially only where the measured text fits
/// that way; narrow chips stay unlabelled and can still be inspected by pointer.
fn sector_label(
    painter: &egui::Painter,
    center: Pos2,
    radii: (f32, f32),
    arc: &Arc,
    name: &str,
    fill: Color32,
) {
    let (inner, outer) = radii;
    let r = (inner + outer) * 0.5;
    let half_angle = ((arc.to - arc.from) * 0.5).min(FRAC_PI_2);
    let ink = if egui::Rgba::from(fill).intensity() > 0.19 {
        Color32::from_rgb(15, 27, 29)
    } else {
        Color32::from_rgb(248, 248, 235)
    };
    let font = FontId::proportional(if arc.depth == 0 { 14.0 } else { 12.0 });
    let galley = painter.layout_no_wrap(name.into(), font, ink);
    let half = galley.size() * 0.5 + Vec2::new(4.0, 2.0);
    let mid = (arc.from + arc.to) * 0.5;
    let pivot = center + Vec2::angled(mid - FRAC_PI_2) * r;
    let bounds = Rect::from_center_size(pivot, half * 2.0);
    if bounds.distance_to_pos(center) >= inner
        && [
            bounds.left_top(),
            bounds.right_top(),
            bounds.left_bottom(),
            bounds.right_bottom(),
        ]
        .into_iter()
        .all(|corner| {
            let v = corner - center;
            let delta = (v.angle() + FRAC_PI_2 - mid + std::f32::consts::PI).rem_euclid(TAU)
                - std::f32::consts::PI;
            v.length() <= outer && delta.abs() <= half_angle
        })
    {
        painter.galley(pivot - galley.size() * 0.5, galley, ink);
        return;
    }
    if r - half.y < inner
        || (r + half.y).hypot(half.x) > outer
        || half.x.atan2(r - half.y) > half_angle
    {
        return;
    }
    let angle = (mid + FRAC_PI_2).rem_euclid(std::f32::consts::PI) - FRAC_PI_2;
    let pos = pivot - galley.size() * 0.5;
    painter.add(
        egui::epaint::TextShape::new(pos, galley, ink)
            .with_angle_and_anchor(angle, Align2::CENTER_CENTER),
    );
}

/// The perimeter is a scale for the angular share, including where a shallow
/// branch ends before the outermost ring.
fn paint_guides(p: &egui::Painter, center: Pos2, radius: f32, levels: usize, pal: Palette) {
    let hair = lerp(pal.bg_base, pal.text_muted, 0.16);
    for depth in 0..levels {
        p.circle_stroke(
            center,
            radius * band(depth as u8, levels).1,
            Stroke::new(0.7, hair),
        );
    }
    for tick in 0..40 {
        let v = Vec2::angled(TAU * tick as f32 / 40.0 - FRAC_PI_2);
        let major = tick % 10 == 0;
        p.line_segment(
            [
                center + v * (radius + 3.0),
                center + v * (radius + if major { 10.0 } else { 5.5 }),
            ],
            Stroke::new(
                if major { 1.2 } else { 0.7 },
                if major { pal.text_muted } else { hair },
            ),
        );
        if major && radius >= 170. {
            let (align, offset) = match tick {
                10 => (Align2::LEFT_CENTER, 13.),
                30 => (Align2::RIGHT_CENTER, 13.),
                _ => (Align2::CENTER_CENTER, 18.),
            };
            p.text(
                center + v * (radius + offset),
                align,
                format!("{}%", tick * 5 / 2),
                FontId::proportional(10.),
                pal.text_muted,
            );
        }
    }
}

impl DirectorySizeApp {
    pub(super) fn show_rings(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let Some(store) = self.vm.store() else { return };
        let key = (store.generation(), self.nav_dir, self.vm.size_mode());
        if self.analysis.rings.as_ref().is_none_or(|r| r.key != key) {
            self.analysis.rings = Some(Rings::new(store, key));
        }
        let Some(rings) = self.analysis.rings.as_mut() else {
            return;
        };
        let pal = self.palette;
        let unit_style = self.settings.size_unit_style;
        let total = rings.total.max(1);
        let fmt = |b: u64| format_size_locale(b, unit_style, lang);
        let pct = |b: u64| format_percent_locale(b as f32 / total as f32, lang);
        let name_of = |id: NodeId| {
            store
                .get(id)
                .map(|_| String::from_utf8_lossy(store.name_bytes(id)).into_owned())
                .filter(|_| id != NodeId::ROOT)
                .unwrap_or_else(|| {
                    let p = store.full_path(id);
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.display().to_string())
                })
        };
        let other_label = lang.text("Weitere kleine Einträge", "Other small entries");
        let up_possible = self.nav_dir != NodeId::ROOT;
        let mut target: Option<NodeId> = None;
        let mut path_hover: Option<usize> = None;

        ui.add_space(6.0);
        let available = ui.available_width();
        let stacked = available < 550.;
        let layout = if stacked {
            Layout::top_down(Align::Min)
        } else {
            Layout::left_to_right(Align::Min)
        };
        ui.with_layout(layout, |ui| {
            // ---------------------------------------------------------------- ring
            let side = (if stacked { available } else { available * 0.56 })
                .min(ui.clip_rect().height().max(180.) - 24.)
                .min(520.)
                .max(60.);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
            let center = rect.center();
            let radius = side * 0.5 - if side >= 340. { 32. } else { 12. };
            let painter = ui.painter_at(rect);
            let mouse = response.hover_pos().map(|pos| pos - center);

            let hit = |v: Vec2| {
                let angle = (v.angle() + FRAC_PI_2).rem_euclid(TAU);
                let r = v.length() / radius;
                rings.arcs.iter().position(|a| {
                    let (i, o) = band(a.depth, rings.levels);
                    (i..=o).contains(&r) && (a.from..a.to).contains(&angle)
                })
            };
            let ring_hit = mouse.and_then(hit);
            if let Some(a) = ring_hit.map(|i| &rings.arcs[i]) {
                rings.legend_scope = if a.is_dir {
                    a.id.unwrap_or(a.parent)
                } else {
                    a.parent
                };
            } else if mouse.is_some_and(|v| v.length() < HOLE * radius) {
                rings.legend_scope = self.nav_dir;
            }
            if response.drag_started_by(egui::PointerButton::Primary) {
                let origin = ui.input(|i| i.pointer.press_origin());
                if let Some(id) = origin
                    .and_then(|p| hit(p - center))
                    .and_then(|i| rings.arcs[i].id)
                {
                    response
                        .dnd_set_drag_payload(ui_basket::CollectDrag(vec![store.full_path(id)]));
                }
            }
            let hovered =
                ring_hit.or_else(|| rings.legend_hover.get().filter(|&i| i < rings.arcs.len()));
            let marked = |id: Option<NodeId>| {
                !self.basket.is_empty()
                    && id.is_some_and(|id| {
                        self.basket.mark(&store.full_path(id)) != basket::BasketMark::None
                    })
            };
            let in_hole = mouse.is_some_and(|v| v.length() < band(0, rings.levels).0 * radius);
            let focus = hovered.map(|i| &rings.arcs[i]);
            path_hover = hovered;

            paint_guides(&painter, center, radius, rings.levels, pal);
            let collected_color = lerp(pal.text_muted, pal.bg_base, 0.52);
            for arc in &rings.arcs {
                let (i, o) = band(arc.depth, rings.levels);
                let inner = i * radius;
                let outer = o * radius;
                let pts = sector_points(center, inner + 0.55, outer - 0.55, arc.from, arc.to);
                let is_marked = marked(arc.id.or(Some(arc.parent)));
                let active = focus.is_some_and(|f| std::ptr::eq(f, arc));
                let related = focus.is_none_or(|f| Rings::related(arc, f));
                let mut color = if is_marked {
                    collected_color
                } else {
                    rings.color(arc, &pal)
                };
                if !related {
                    color = lerp(color, pal.bg_base, 0.44);
                }
                if active {
                    color = lerp(color, pal.text_primary, 0.14);
                }
                let inside = lerp(color, pal.bg_base, 0.12);
                let outside = lerp(color, Color32::WHITE, 0.035);
                fill_sector(&painter, &pts, inside, outside);
                let edge = ((arc.to - arc.from) * outer * 0.25).min(1.05);
                if active {
                    painter.add(egui::Shape::line(
                        pts[..pts.len() / 2].to_vec(),
                        Stroke::new(2.4, pal.text_primary),
                    ));
                }
                painter.add(egui::Shape::closed_line(
                    pts,
                    Stroke::new(edge, pal.bg_base),
                ));
                if arc.depth <= 1 && related && (arc.to - arc.from) * inner > 20. {
                    if let Some(id) = arc.id {
                        sector_label(&painter, center, (inner, outer), arc, &name_of(id), color);
                    }
                }
            }

            // Centre: what is under the mouse, otherwise the open folder.
            let hole = HOLE * radius;
            painter.circle_filled(
                center,
                hole - 3.,
                if in_hole && up_possible {
                    pal.bg_row_hover
                } else {
                    pal.bg_panel
                },
            );
            painter.circle_stroke(center, hole - 4., Stroke::new(1., pal.border));
            if let Some(a) = focus {
                let fraction = (a.bytes as f64 / total as f64).clamp(0., 1.) as f32;
                let steps = (fraction * 96.).ceil().max(1.) as usize;
                let pts = (0..=steps)
                    .map(|k| {
                        center
                            + Vec2::angled(-FRAC_PI_2 + TAU * fraction * k as f32 / steps as f32)
                                * (hole - 4.)
                    })
                    .collect();
                painter.add(egui::Shape::line(
                    pts,
                    Stroke::new(
                        2.,
                        if marked(a.id.or(Some(a.parent))) {
                            pal.text_muted
                        } else {
                            rings.color(a, &pal)
                        },
                    ),
                ));
            }
            let (title, size, share) = match focus {
                Some(a) => (
                    a.id.map_or(other_label.to_string(), name_of),
                    fmt(a.bytes),
                    Some(pct(a.bytes)),
                ),
                None => (name_of(self.nav_dir), fmt(rings.total), None),
            };
            let title_font = FontId::proportional((hole * 0.20).clamp(10., 15.));
            let (shown, _) = elide_middle_keep_ext(&painter, &title, &title_font, hole * 1.65);
            painter.text(
                center - Vec2::new(0., hole * 0.34),
                Align2::CENTER_CENTER,
                shown,
                title_font,
                pal.text_secondary,
            );
            let mut size_font = FontId::proportional((hole * 0.44).clamp(12., 34.));
            let measured = painter
                .layout_no_wrap(size.clone(), size_font.clone(), pal.text_primary)
                .size()
                .x;
            size_font.size *= (hole * 1.75 / measured.max(1.)).min(1.);
            painter.text(
                center,
                Align2::CENTER_CENTER,
                size,
                size_font,
                pal.text_primary,
            );
            if hole >= 32. {
                let hint = share.as_deref().unwrap_or(if up_possible {
                    lang.text("↑ Zurück", "↑ Back")
                } else if key.2 == SizeMode::Allocated {
                    lang.text("Belegt", "Allocated")
                } else {
                    lang.text("Logisch", "Logical")
                });
                painter.text(
                    center + Vec2::new(0., hole * 0.35),
                    Align2::CENTER_CENTER,
                    hint,
                    FontId::proportional(11.),
                    pal.text_secondary,
                );
            }

            if let Some(a) = mouse.and_then(hit).map(|i| &rings.arcs[i]) {
                if a.is_dir {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        target = a.id;
                    }
                }
            } else if in_hole && up_possible {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    target = store.get(self.nav_dir).map(|n| n.parent);
                }
            }

            // ---------------------------------------------------------------- legend
            ui.add_space(18.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width().clamp(1., 460.));
                let mut legend_hover = None;
                // Include the gap between chart and list so its contents stay put as
                // the pointer crosses into the legend, also when stacked vertically.
                let legend_rect = Rect::from_min_size(
                    ui.cursor().min,
                    Vec2::new(
                        ui.available_width(),
                        (LEGEND_ROWS as f32 * 34. + 76.).max(side),
                    ),
                );
                let interactive_region = rect.union(legend_rect).intersect(ui.clip_rect());
                if !ui.input(|i| {
                    i.pointer
                        .hover_pos()
                        .is_some_and(|p| interactive_region.contains(p))
                }) && !egui::DragAndDrop::has_payload_of_type::<ui_basket::CollectDrag>(ui.ctx())
                {
                    rings.legend_scope = self.nav_dir;
                }
                let scope = rings.legend_scope;
                ui.add_space(if stacked { 0. } else { 10. });
                ui.add(
                    egui::Label::new(
                        RichText::new(name_of(scope))
                            .size(23.)
                            .color(pal.text_primary),
                    )
                    .truncate(),
                )
                .on_hover_text(store.full_path(scope).display().to_string());
                ui.horizontal(|ui| {
                    ui.weak(lang.text("Inhalt", "Contents"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{} {}",
                                    lang.text("Anteil an", "Share of"),
                                    name_of(self.nav_dir)
                                ))
                                .weak(),
                            )
                            .truncate(),
                        );
                    });
                });
                ui.separator();
                let top: Vec<usize> = rings
                    .arcs
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.parent == scope)
                    .map(|(i, _)| i)
                    .collect();
                for &i in top.iter().take(LEGEND_ROWS) {
                    let a = &rings.arcs[i];
                    let row_w = ui.available_width();
                    let (row, resp) =
                        ui.allocate_exact_size(Vec2::new(row_w, 29.), Sense::click_and_drag());
                    if let Some(id) =
                        a.id.filter(|_| resp.drag_started_by(egui::PointerButton::Primary))
                    {
                        resp.dnd_set_drag_payload(ui_basket::CollectDrag(
                            vec![store.full_path(id)],
                        ));
                    }
                    let collected = marked(a.id.or(Some(a.parent)));
                    let hot = resp.hovered() || hovered == Some(i);
                    if hot {
                        ui.painter().rect_filled(row, 0., pal.bg_row_hover);
                        legend_hover = resp.hovered().then_some(i);
                    }
                    let ink = if collected {
                        collected_color
                    } else {
                        rings.color(a, &pal)
                    };
                    let sw = Rect::from_center_size(
                        Pos2::new(row.left() + 4., row.center().y),
                        Vec2::new(4., 15.),
                    );
                    ui.painter().rect_filled(sw, 0., ink);
                    let name = a.id.map_or(other_label.to_string(), name_of);
                    let name = if collected {
                        format!("✓ {name}")
                    } else {
                        name
                    };
                    let share_end = row.right() - 3.;
                    let track_end = share_end - 50.;
                    let track_w = ((row_w - 215.) * 0.38).clamp(0., 80.);
                    let size_end = track_end - track_w - 9.;
                    let name_w = (size_end - row.left() - 82.).max(1.);
                    let font = FontId::proportional(14.);
                    let (shown, _) = elide_middle_keep_ext(ui.painter(), &name, &font, name_w);
                    ui.painter().text(
                        Pos2::new(row.left() + 13., row.center().y),
                        Align2::LEFT_CENTER,
                        shown,
                        font,
                        if collected {
                            pal.text_muted
                        } else {
                            pal.text_primary
                        },
                    );
                    ui.painter().text(
                        Pos2::new(size_end, row.center().y),
                        Align2::RIGHT_CENTER,
                        fmt(a.bytes),
                        FontId::proportional(13.),
                        pal.text_secondary,
                    );
                    if track_w >= 10. {
                        let track = Rect::from_min_size(
                            Pos2::new(track_end - track_w, row.center().y - 1.5),
                            Vec2::new(track_w, 3.),
                        );
                        ui.painter().rect_filled(track, 0., pal.bar_track);
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                track.min,
                                Vec2::new(
                                    track_w * (a.bytes as f64 / total as f64).clamp(0., 1.) as f32,
                                    3.,
                                ),
                            ),
                            0.,
                            ink,
                        );
                    }
                    ui.painter().text(
                        Pos2::new(share_end, row.center().y),
                        Align2::RIGHT_CENTER,
                        pct(a.bytes),
                        FontId::proportional(12.),
                        pal.text_secondary,
                    );
                    if a.is_dir {
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.clicked() {
                            target = a.id;
                        }
                    }
                }
                if top.len() > LEGEND_ROWS {
                    let rest: u64 = top[LEGEND_ROWS..]
                        .iter()
                        .map(|&i| rings.arcs[i].bytes)
                        .sum();
                    ui.label(
                        RichText::new(format!(
                            "+ {} {} · {}",
                            top.len() - LEGEND_ROWS,
                            lang.text("weitere", "more"),
                            fmt(rest)
                        ))
                        .size(12.)
                        .color(pal.text_muted),
                    );
                }
                // At the outermost ring the children have no drawn arc. Keep their list usable.
                if top.is_empty() {
                    let children = self.vm.children_rows(scope);
                    if children.is_empty() {
                        ui.weak(lang.text("Keine sichtbaren Einträge", "No visible entries"));
                    }
                    for row in children.iter().take(LEGEND_ROWS) {
                        let id = row.id;
                        let size = if key.2 == SizeMode::Allocated {
                            row.allocated_size
                        } else {
                            row.logical_size
                        };
                        let mark = marked(Some(id));
                        let text = format!(
                            "{}{}   {}",
                            if mark { "✓ " } else { "" },
                            name_of(id),
                            fmt(size)
                        );
                        let resp = ui.add(
                            egui::Label::new(RichText::new(text).color(if mark {
                                pal.text_muted
                            } else {
                                pal.text_primary
                            }))
                            .truncate()
                            .sense(Sense::click_and_drag()),
                        );
                        if resp.drag_started() {
                            resp.dnd_set_drag_payload(ui_basket::CollectDrag(vec![
                                store.full_path(id)
                            ]));
                        }
                        if resp.clicked() && row.is_dir {
                            target = Some(id);
                        }
                    }
                }
                rings.legend_hover.set(legend_hover);
            });
        });
        // Full path of what is under the mouse (the centre has only room for the name).
        let path = path_hover
            .and_then(|i| rings.arcs.get(i))
            .and_then(|a| a.id)
            .map(|id| store.full_path(id).display().to_string())
            .unwrap_or_else(|| store.full_path(self.nav_dir).display().to_string());
        ui.add(egui::Label::new(RichText::new(&path).size(11.5).color(pal.text_muted)).truncate())
            .on_hover_text(path);
        if let Some(id) = target {
            self.navigate_to_dir(id, true);
        }
    }
}
