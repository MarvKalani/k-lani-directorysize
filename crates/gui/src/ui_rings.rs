//! Ring chart (sunburst) of the open folder: up to six levels outwards, so big files deep in
//! the tree show up as their own pieces on the outer rings. Colours run round the colour wheel
//! by position; outer rings get lighter, files are muted. A legend sits beside it.
//! Clicking a folder opens it, clicking the centre goes up.

use super::*;
use dirsize_core::TreeStore;
use std::cell::Cell;
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) struct Rings {
    key: (u64, NodeId, SizeMode),
    arcs: Vec<Arc>,
    total: u64,
    /// Legend row under the mouse in the last frame (the legend is drawn after the ring).
    legend_hover: Cell<Option<usize>>,
}

struct Arc {
    id: Option<NodeId>,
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
const HOLE: f32 = 0.30;
const LEGEND_ROWS: usize = 14;

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Inner and outer radius of a level, as a share of the chart radius; outer rings are thinner.
fn band(depth: u8) -> (f32, f32) {
    const W: [f32; LEVELS as usize] = [1.0, 0.85, 0.72, 0.6, 0.5, 0.42];
    let sum: f32 = W.iter().sum();
    let scale = (1.0 - HOLE) / sum;
    let d = (depth as usize).min(W.len() - 1);
    let inner = HOLE + W[..d].iter().sum::<f32>() * scale;
    (inner + 0.006, inner + W[d] * scale)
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
            legend_hover: Cell::new(None),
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
                    depth,
                    from: cursor,
                    to,
                    bytes: remaining,
                    family: OTHER,
                    is_dir: false,
                })
            }
        }
        rings
    }

    fn color(&self, arc: &Arc, pal: &Palette) -> Color32 {
        if arc.family == OTHER {
            return lerp(pal.text_muted, pal.bg_base, 0.55);
        }
        // Hue by position round the circle, so a branch keeps related colours outwards.
        let hue = ((arc.from + arc.to) / 2. / TAU + 0.58).fract();
        let d = arc.depth as f32;
        let dark = pal.bg_base.r() < 128;
        // Dark theme: outer rings lighter and slightly towards the background.
        // Light theme: outer rings keep their strength, files a little darker than folders.
        let (mut sat, mut val, fade) = if dark {
            (0.66 - d * 0.07, 0.86 + d * 0.02, d * 0.05)
        } else {
            (0.60 - d * 0.045, 0.82 - d * 0.02, 0.0)
        };
        if !arc.is_dir {
            sat *= 0.35;
            if !dark {
                val -= 0.08;
            }
        }
        let c: Color32 = egui::ecolor::Hsva::new(hue, sat.max(0.08), val.min(0.98), 1.0).into();
        lerp(c, pal.bg_base, fade)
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

fn fill_sector(painter: &egui::Painter, pts: &[Pos2], color: Color32) {
    let n = pts.len() / 2;
    let mut mesh = egui::Mesh::default();
    for i in 0..n {
        mesh.colored_vertex(pts[i], color);
        mesh.colored_vertex(pts[pts.len() - 1 - i], color);
        if i > 0 {
            let k = (2 * i) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k, k - 1, k + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max - 1).collect();
        t.push('…');
        t
    }
}

impl DirectorySizeApp {
    pub(super) fn show_rings(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let Some(store) = self.vm.store() else { return };
        let key = (store.generation(), self.nav_dir, self.vm.size_mode());
        if self.analysis.rings.as_ref().is_none_or(|r| r.key != key) {
            self.analysis.rings = Some(Rings::new(store, key));
        }
        let Some(rings) = self.analysis.rings.as_ref() else {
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
        ui.horizontal_top(|ui| {
            // ---------------------------------------------------------------- ring
            let side = (ui.available_width() * 0.55).clamp(240., 520.);
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
            let center = rect.center();
            let radius = side / 2. - 2.;
            let painter = ui.painter_at(rect);
            let mouse = response.hover_pos().map(|pos| pos - center);

            let hit = |v: Vec2| {
                let angle = (v.angle() + FRAC_PI_2).rem_euclid(TAU);
                let r = v.length() / radius;
                rings.arcs.iter().position(|a| {
                    let (i, o) = band(a.depth);
                    (i..=o).contains(&r) && (a.from..a.to).contains(&angle)
                })
            };
            let hovered = mouse
                .and_then(hit)
                .or_else(|| rings.legend_hover.get().filter(|&i| i < rings.arcs.len()));
            let in_hole = mouse.is_some_and(|v| v.length() < band(0).0 * radius);
            let focus = hovered.map(|i| &rings.arcs[i]);
            path_hover = hovered;

            for arc in &rings.arcs {
                let (i, o) = band(arc.depth);
                let pts = sector_points(center, i * radius, o * radius, arc.from, arc.to);
                let mut color = rings.color(arc, &pal);
                match focus {
                    Some(f) if std::ptr::eq(f, arc) => color = lerp(color, Color32::WHITE, 0.22),
                    Some(f) if !Rings::related(arc, f) => color = lerp(color, pal.bg_base, 0.6),
                    _ => {}
                }
                fill_sector(&painter, &pts, color);
                // Background-coloured outline: crisp gaps between the pieces and smooth edges.
                if (arc.to - arc.from) * o * radius > 2.5 {
                    painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, pal.bg_base)));
                }
            }

            // Centre: what is under the mouse, otherwise the open folder.
            if in_hole && up_possible {
                painter.circle_filled(center, band(0).0 * radius - 3., pal.bg_row_hover);
            }
            let (title, size, share) = match focus {
                Some(a) => (
                    a.id.map_or(other_label.to_string(), name_of),
                    fmt(a.bytes),
                    Some(pct(a.bytes)),
                ),
                None => (name_of(self.nav_dir), fmt(rings.total), None),
            };
            let hole = band(0).0 * radius;
            let max_chars = ((hole * 2. - 16.) / 7.).max(6.) as usize;
            painter.text(
                center - Vec2::new(0., 18.),
                Align2::CENTER_CENTER,
                ellipsize(&title, max_chars),
                FontId::proportional(13.),
                pal.text_secondary,
            );
            painter.text(
                center + Vec2::new(0., 2.),
                Align2::CENTER_CENTER,
                size,
                FontId::proportional(20.),
                pal.text_primary,
            );
            let hint = match (&share, up_possible) {
                (Some(p), _) => Some(p.clone()),
                (None, true) => Some(
                    lang.text("Klick: eine Ebene höher", "Click: one level up")
                        .into(),
                ),
                (None, false) => None,
            };
            if let Some(h) = hint {
                painter.text(
                    center + Vec2::new(0., 22.),
                    Align2::CENTER_CENTER,
                    h,
                    FontId::proportional(11.5),
                    pal.text_muted,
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
                ui.set_max_width(ui.available_width().min(420.));
                let mut legend_hover = None;
                let top: Vec<usize> = rings
                    .arcs
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.depth == 0)
                    .map(|(i, _)| i)
                    .collect();
                for &i in top.iter().take(LEGEND_ROWS) {
                    let a = &rings.arcs[i];
                    let row_w = ui.available_width();
                    let (row, resp) = ui.allocate_exact_size(Vec2::new(row_w, 22.), Sense::click());
                    let hot = resp.hovered() || hovered == Some(i);
                    if hot {
                        ui.painter().rect_filled(row, 4., pal.bg_row_hover);
                        legend_hover = resp.hovered().then_some(i);
                    }
                    let sw = Rect::from_center_size(
                        Pos2::new(row.left() + 10., row.center().y),
                        Vec2::splat(10.),
                    );
                    ui.painter().rect_filled(sw, 3., rings.color(a, &pal));
                    let name = a.id.map_or(other_label.to_string(), name_of);
                    let name_col = if a.is_dir {
                        pal.text_primary
                    } else {
                        pal.text_secondary
                    };
                    ui.painter().text(
                        Pos2::new(row.left() + 22., row.center().y),
                        Align2::LEFT_CENTER,
                        ellipsize(&name, 34),
                        FontId::proportional(12.5),
                        name_col,
                    );
                    ui.painter().text(
                        Pos2::new(row.right() - 6., row.center().y),
                        Align2::RIGHT_CENTER,
                        format!("{}   {:>6}", fmt(a.bytes), pct(a.bytes)),
                        FontId::monospace(12.),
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
                rings.legend_hover.set(legend_hover);
            });
        });
        // Full path of what is under the mouse (the centre has only room for the name).
        let path = path_hover
            .and_then(|i| rings.arcs.get(i))
            .and_then(|a| a.id)
            .map(|id| store.full_path(id).display().to_string())
            .unwrap_or_else(|| store.full_path(self.nav_dir).display().to_string());
        ui.label(RichText::new(path).size(11.5).color(pal.text_muted));
        if let Some(id) = target {
            self.navigate_to_dir(id, true);
        }
    }
}
