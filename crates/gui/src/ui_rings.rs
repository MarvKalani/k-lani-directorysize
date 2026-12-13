//! Ring chart (sunburst) of the open folder: up to six levels outwards, so big files deep in
//! the tree show up as their own pieces on the outer rings. Each top-level branch keeps
//! its colour in the chart and the legend. The outer scale measures share of the open folder.
//! Clicking a folder opens it, clicking the centre goes up.

use super::*;
use dirsize_core::TreeStore;
use std::f32::consts::{FRAC_PI_2, TAU};

#[derive(Default)]
struct Picks {
    ids: HashSet<NodeId>,
    anchor: Option<NodeId>,
}
impl Picks {
    fn click(&mut self, id: NodeId, ctrl: bool, shift: bool, siblings: &[NodeId]) {
        if shift {
            let from = siblings.iter().position(|k| Some(*k) == self.anchor);
            let to = siblings.iter().position(|k| *k == id);
            if !ctrl {
                self.ids.clear();
            }
            if let (Some(a), Some(b)) = (from, to) {
                self.ids.extend(&siblings[a.min(b)..=a.max(b)]);
                return;
            }
        }
        if !ctrl || !self.ids.remove(&id) {
            self.ids.insert(id);
        }
        self.anchor = Some(id);
    }
    fn paths(&self, store: &TreeStore, id: NodeId) -> Vec<PathBuf> {
        if self.ids.contains(&id) {
            self.ids.iter().map(|&k| store.full_path(k)).collect()
        } else {
            vec![store.full_path(id)]
        }
    }
}
pub(super) struct Rings {
    picks: Picks,
    key: (u64, NodeId, SizeMode),
    face: RingLayer,
    behind: Option<RingLayer>,
    /// Previously opened ancestor folders, including jumps over intermediate rings.
    trail: Vec<NodeId>,
    /// Legend row under the mouse in the last frame (the legend is drawn after the ring).
    legend_hover: Option<usize>,
    legend_scope: NodeId,
    zoom: Option<RingZoom>,
    glint_started: Option<f64>,
}

/// A snapshot of one folder. The zoom and the backdrop share the same visible sectors.
#[derive(Clone)]
struct RingLayer {
    folder: NodeId,
    total: u64,
    arcs: std::sync::Arc<[Arc]>,
    levels: usize,
}

#[derive(Clone, Copy)]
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

impl RingLayer {
    fn new(store: &TreeStore, folder: NodeId, mode: SizeMode) -> Self {
        let size = |id| {
            store
                .get(id)
                .map(|n| {
                    if mode == SizeMode::Allocated {
                        n.allocated_size
                    } else {
                        n.logical_size
                    }
                })
                .unwrap_or(0)
        };
        let mut arcs = Vec::new();
        let mut pending = vec![(folder, 0u8, 0., TAU, None)];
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
                arcs.push(Arc {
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
                arcs.push(Arc {
                    id: None,
                    parent,
                    depth,
                    from: cursor,
                    to,
                    bytes: remaining,
                    family: family.unwrap_or(OTHER),
                    is_dir: false,
                });
            }
        }
        let levels = arcs
            .iter()
            .map(|arc| arc.depth as usize + 1)
            .max()
            .unwrap_or(1);
        Self {
            folder,
            total: size(folder),
            arcs: arcs.into(),
            levels,
        }
    }
}

impl Rings {
    /// Keep the view we drilled into. When entering from the tree or after a refresh,
    /// reconstruct the parent in the current size mode and generation.
    fn update(
        store: &TreeStore,
        key: (u64, NodeId, SizeMode),
        old: Option<Self>,
        animate: bool,
        now: f64,
    ) -> Self {
        let mut trail = store.ancestors(key.1);
        trail.pop();
        let same_generation = old.as_ref().filter(|r| r.key.0 == key.0);
        if let Some(r) = same_generation {
            if let Some(index) = r.trail.iter().position(|&id| id == key.1) {
                trail = r.trail[..index].to_vec();
            } else if key.1 == r.face.folder {
                trail.clone_from(&r.trail);
            } else if trail.contains(&r.face.folder) {
                trail.clone_from(&r.trail);
                trail.push(r.face.folder);
            }
        }
        let layer_for = |folder| {
            same_generation
                .filter(|r| r.key.2 == key.2)
                .and_then(|r| {
                    std::iter::once(&r.face)
                        .chain(r.behind.iter())
                        .find(|l| l.folder == folder)
                })
                .cloned()
                .unwrap_or_else(|| RingLayer::new(store, folder, key.2))
        };
        let mut next = Self {
            picks: Default::default(),
            key,
            face: layer_for(key.1),
            behind: trail.last().copied().map(layer_for),
            trail,
            legend_hover: None,
            legend_scope: key.1,
            zoom: None,
            glint_started: None,
        };
        if animate {
            next.zoom = old.and_then(|r| RingZoom::between(r, &next, now));
            next.glint_started = next.zoom.as_ref().filter(|z| z.opening).map(|z| z.start);
        }
        next
    }

    fn color(arc: &Arc, pal: &Palette) -> Color32 {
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

const ZOOM_SECONDS: f64 = 0.22;
// The reflection trails the lift; the ring is already interactive again after the zoom.
const GLINT_SECONDS: f64 = 0.72;

/// Only the previous visible geometry is retained, and only while moving between folders.
struct RingZoom {
    previous: RingLayer,
    previous_behind: Option<RingLayer>,
    branch: Arc,
    opening: bool,
    start: f64,
}

impl RingZoom {
    fn between(previous: Rings, next: &Rings, start: f64) -> Option<Self> {
        let (old_generation, old_folder, old_mode) = previous.key;
        let (new_generation, new_folder, new_mode) = next.key;
        if old_generation != new_generation || old_mode != new_mode {
            return None;
        }
        let find = |rings: &Rings, id| {
            rings
                .face
                .arcs
                .iter()
                .find(|arc| arc.id == Some(id) && arc.to > arc.from)
                .copied()
        };
        let (branch, opening) = match find(&previous, new_folder) {
            Some(arc) => (arc, true),
            None => (find(next, old_folder)?, false),
        };
        Some(Self {
            previous: previous.face,
            previous_behind: previous.behind,
            branch,
            opening,
            start,
        })
    }

    fn progress(&self, now: f64) -> f32 {
        let t = ((now - self.start) / ZOOM_SECONDS).clamp(0., 1.) as f32;
        t * t * (3. - 2. * t)
    }

    fn paint(
        &self,
        painter: &egui::Painter,
        center: Pos2,
        radius: f32,
        next: &Rings,
        pal: Palette,
        marked: impl Fn(Option<NodeId>) -> bool,
    ) {
        let p = self.progress(painter.ctx().input(|i| i.time));
        let (parent, child, t) = if self.opening {
            (&self.previous, &next.face, p)
        } else {
            (&next.face, &self.previous, 1. - p)
        };
        let (parent_levels, child_levels) = (parent.levels, child.levels);
        let branch = self.branch;
        let offset = branch.depth as usize + 1;
        let span = branch.to - branch.from;
        let mix = |a: f32, b: f32| egui::lerp(a..=b, t);
        let project = |angle: f32| ((angle - branch.from) / span).clamp(0., 1.) * TAU;
        let collected = lerp(pal.text_muted, pal.bg_base, 0.52);
        let ink = |arc: &Arc| {
            if marked(Some(arc.id.unwrap_or(arc.parent))) {
                collected
            } else {
                Rings::color(arc, &pal)
            }
        };
        let branch_ink = ink(&branch);
        let mut mesh = egui::Mesh::default();
        let mut draw = |angles, inner, outer, color: Color32, opacity, arc: &Arc| {
            append_sector(
                &mut mesh,
                center,
                angles,
                (inner * radius, outer * radius),
                color.gamma_multiply(opacity),
                pal,
                arc.id.is_some() && !arc.is_dir,
            );
        };

        // Open the selected angular window. The folder and its ancestors sink into
        // the centre while adjacent branches contract towards the seam at twelve o'clock.
        for arc in parent.arcs.iter() {
            let from = mix(arc.from, project(arc.from));
            let to = mix(arc.to, project(arc.to));
            let (i, o) = band(arc.depth, parent_levels);
            let projected_band = if (arc.depth as usize) < offset {
                (HOLE, HOLE)
            } else {
                band(
                    (arc.depth as usize - offset).min(child_levels - 1) as u8,
                    child_levels,
                )
            };
            let opacity = if arc.depth as usize >= offset {
                1. - t
            } else {
                1.
            };
            draw(
                (from, to),
                mix(i, projected_band.0),
                mix(o, projected_band.1),
                ink(arc),
                opacity,
                arc,
            );
        }
        // Rebuilds can split a former "other" segment into several actual children.
        // Project the detailed chart into the same window and reveal the new detail.
        for arc in child.arcs.iter() {
            let from = mix(branch.from + span * arc.from / TAU, arc.from);
            let to = mix(branch.from + span * arc.to / TAU, arc.to);
            let far_depth = arc.depth as usize + offset;
            let (i, o) = if far_depth < parent_levels {
                band(far_depth as u8, parent_levels)
            } else {
                (1., 1.)
            };
            let near = band(arc.depth, child_levels);
            let is_marked = marked(Some(arc.id.unwrap_or(arc.parent)));
            let color = if is_marked {
                collected
            } else {
                lerp(branch_ink, Rings::color(arc, &pal), t)
            };
            draw((from, to), mix(i, near.0), mix(o, near.1), color, t, arc);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

#[derive(Clone, Copy)]
struct Disc {
    center: Pos2,
    radius: f32,
}

impl Disc {
    fn contains(self, point: Pos2) -> bool {
        self.center.distance(point) <= self.radius
    }
}

impl RingLayer {
    fn paint_behind(
        &self,
        painter: &egui::Painter,
        back: Disc,
        front: Disc,
        pal: Palette,
        strength: f32,
        marked: &impl Fn(Option<NodeId>) -> bool,
    ) {
        if strength <= 0. {
            return;
        }
        let plate = lerp(pal.bg_base, pal.bg_elevated, 0.76);
        painter.circle_filled(back.center, back.radius, plate.gamma_multiply(strength));
        let offset = back.center.distance(front.center);
        let mut mesh = egui::Mesh::default();
        for arc in self.arcs.iter() {
            let (inner, outer) = band(arc.depth, self.levels);
            let visible = outer * back.radius * 0.94 + offset > front.radius;
            if !visible && arc.depth != 0 {
                continue;
            }
            let color = if marked(arc.id.or(Some(arc.parent))) {
                pal.text_muted
            } else {
                Rings::color(arc, &pal)
            };
            let ink = lerp(plate, color, 0.56).gamma_multiply(strength);
            if visible {
                append_sector(
                    &mut mesh,
                    back.center,
                    (arc.from, arc.to),
                    (inner * back.radius * 0.94, outer * back.radius * 0.94),
                    ink,
                    pal,
                    arc.id.is_some() && !arc.is_dir,
                );
            }
            // The lip repeats the first-level proportions even for shallow branches.
            if arc.depth == 0 {
                append_sector(
                    &mut mesh,
                    back.center,
                    (arc.from, arc.to),
                    (0.96 * back.radius, back.radius),
                    ink,
                    pal,
                    false,
                );
            }
        }
        painter.add(egui::Shape::mesh(mesh));
        painter.circle_stroke(
            back.center,
            back.radius,
            Stroke::new(1., pal.border.gamma_multiply(strength)),
        );
    }
}

/// Parallel chords form a translucent sweep clipped to the current face. Sampling
/// by angle keeps the curved silhouette smooth near the entry and exit points.
fn disc_reflection(face: Disc, phase: f32, dark: bool) -> egui::Mesh {
    let peak = egui::lerp(-1.5..=1.5, phase);
    let direction = Vec2::new(0.94, -0.342).normalized();
    let tangent = Vec2::new(-direction.y, direction.x);
    let mut mesh = egui::Mesh::default();
    let left = (peak - 0.50).clamp(-1., 1.);
    let right = (peak + 0.50).clamp(-1., 1.);
    if right <= left {
        return mesh;
    }
    let from = left.acos();
    let to = right.acos();
    let steps = ((from - to) * face.radius / 4.).ceil().max(8.) as usize;
    for k in 0..=steps {
        let angle = egui::lerp(from..=to, k as f32 / steps as f32);
        let x = angle.cos();
        let delta = x - peak;
        // A broad pearl highlight, with a cooler trailing shoulder for light surfaces.
        let lobe = |d: f32| (1. - d.abs()).max(0.).powi(2);
        let light = 0.46 * lobe(delta / 0.50) + 0.18 * lobe(delta / 0.15);
        let shade = (if dark { 0.10 } else { 0.37 }) * lobe((delta + 0.27) / 0.23);
        let tint = Color32::from_rgba_unmultiplied(55, 74, 90, (shade * 255.) as u8).blend(
            Color32::from_rgba_unmultiplied(252, 248, 231, (light * 255.) as u8),
        );
        let mid = face.center + direction * (face.radius * x);
        let half = tangent * (face.radius * angle.sin());
        mesh.colored_vertex(mid - half, tint);
        mesh.colored_vertex(mid + half, tint);
        if k > 0 {
            let i = (2 * k) as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i + 1, i);
        }
    }
    mesh
}

/// Append a sector to the layer mesh. Neighbouring sectors are separated by a
/// small gap. A narrow transparent fringe smooths the curved edges.
pub(super) fn append_sector(
    mesh: &mut egui::Mesh,
    center: Pos2,
    angles: (f32, f32),
    radii: (f32, f32),
    ink: Color32,
    pal: Palette,
    file: bool,
) {
    let (inner, outer) = (radii.0 + 0.65, radii.1 - 0.65);
    let span = angles.1 - angles.0;
    if outer <= inner || span * outer < 0.35 || ink.a() == 0 {
        return;
    }
    let gap = (0.6 / outer).min(span * 0.15);
    let start = angles.0 + gap - FRAC_PI_2;
    let sweep = span - 2. * gap;
    let steps = (sweep * outer / 4.).ceil().max(1.) as usize;
    let aa = 0.65_f32.min((outer - inner) * 0.25);
    let dark = ink.lerp_to_gamma(pal.bg_base.gamma_multiply_u8(ink.a()), 0.12);
    let bright = ink.lerp_to_gamma(Color32::WHITE.gamma_multiply_u8(ink.a()), 0.035);
    let first = mesh.vertices.len() as u32;
    for i in 0..=steps {
        let v = Vec2::angled(start + sweep * i as f32 / steps as f32);
        for (r, color) in [
            (inner, Color32::TRANSPARENT),
            (inner + aa, dark),
            (outer - aa, bright),
            (outer, Color32::TRANSPARENT),
        ] {
            mesh.colored_vertex(center + v * r, color);
        }
        if i > 0 {
            let k = first + 4 * i as u32;
            for x in k..k + 3 {
                mesh.add_triangle(x - 4, x - 3, x);
                mesh.add_triangle(x - 3, x + 1, x);
            }
        }
    }
    if file {
        // Slanted hatching stays inside the sector and leaves its angular share intact.
        let mid = (inner + outer) * 0.5;
        let count = (sweep * mid / 9.).floor() as usize;
        let shade = Color32::from_black_alpha((ink.a() as f32 * 0.30) as u8);
        for i in 0..count {
            let step = sweep / count as f32;
            let angle = start + (i as f32 + 0.5) * step;
            let skew = (step * 0.28).min((outer - inner) * 0.22 / mid);
            let half = (0.75 / mid).min(step * 0.11);
            let k = mesh.vertices.len() as u32;
            for (r, tilt) in [(inner + aa, -skew), (outer - aa, skew)] {
                mesh.colored_vertex(center + Vec2::angled(angle + tilt - half) * r, shade);
                mesh.colored_vertex(center + Vec2::angled(angle + tilt + half) * r, shade);
            }
            mesh.add_triangle(k, k + 1, k + 2);
            mesh.add_triangle(k + 1, k + 3, k + 2);
        }
    }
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
            self.analysis.rings = Some(Rings::update(
                store,
                key,
                self.analysis.rings.take(),
                !self.settings.reduce_motion,
                ui.input(|i| i.time),
            ));
        }
        let Some(rings) = self.analysis.rings.as_mut() else {
            return;
        };
        let now = ui.input(|i| i.time);
        if self.settings.reduce_motion
            || rings.zoom.as_ref().is_some_and(|zoom| {
                now - zoom.start >= ZOOM_SECONDS
                    // Finish on fresh input so a moving target never swallows a hover or click.
                    || ui.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed())
            })
        {
            rings.zoom = None;
        }
        rings.glint_started = rings
            .glint_started
            .filter(|start| !self.settings.reduce_motion && now - start < GLINT_SECONDS);
        let glint = rings
            .glint_started
            .map(|start| ((now - start) / GLINT_SECONDS).clamp(0., 1.) as f32);
        if glint.is_some() {
            ui.ctx().request_repaint();
        }
        let moving = rings.zoom.is_some();
        let sense = if moving {
            Sense::hover()
        } else {
            Sense::click_and_drag()
        };
        let pal = self.palette;
        let unit_style = self.settings.size_unit_style;
        let total = rings.face.total.max(1);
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
        let mut collect = None;
        ui.horizontal_wrapped(|ui| {
            if rings.picks.ids.is_empty() {
                ui.weak(lang.text(
                    "Strg/Cmd + Klick · auswählen     Umschalt · Bereich auf derselben Ebene",
                    "Ctrl/Cmd + click · select     Shift · range within one folder",
                ));
            } else {
                let ids =
                    store.dedup_selection(&rings.picks.ids.iter().copied().collect::<Vec<_>>());
                let bytes: u64 = ids
                    .iter()
                    .filter_map(|&id| store.get(id))
                    .map(|n| {
                        if key.2 == SizeMode::Allocated {
                            n.allocated_size
                        } else {
                            n.logical_size
                        }
                    })
                    .sum();
                ui.strong(format!(
                    "{} {} · {}",
                    ids.len(),
                    lang.text("ausgewählt", "selected"),
                    fmt(bytes)
                ));
                if ui
                    .button(lang.text("In den Löschkorb", "Add to basket"))
                    .clicked()
                {
                    collect = Some(ids);
                }
                if ui
                    .button(lang.text("Auswahl aufheben", "Clear selection"))
                    .clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    rings.picks = Picks::default();
                }
            }
        });
        let other_label = lang.text("Weitere kleine Einträge", "Other small entries");
        let up_possible = self.nav_dir != NodeId::ROOT;
        let mut target: Option<NodeId> = None;
        let mut more = None;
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
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), sense);
            let base_radius = side * 0.5 - if side >= 340. { 32. } else { 12. };
            let painter = ui.painter_at(rect);
            let marked = |id: Option<NodeId>| {
                !self.basket.is_empty()
                    && id.is_some_and(|id| {
                        self.basket.mark(&store.full_path(id)) != basket::BasketMark::None
                    })
            };
            let previous_back = rings.zoom.as_ref().and_then(|z| z.previous_behind.as_ref());
            let progress = rings.zoom.as_ref().map_or(1., |z| z.progress(now));
            let lift = egui::lerp(
                f32::from(previous_back.is_some())..=f32::from(rings.behind.is_some()),
                progress,
            );
            let back = Disc {
                center: rect.center() - Vec2::new(0.15, 0.14) * base_radius,
                radius: base_radius * 0.91,
            };
            let center = rect.center() + Vec2::new(0.14, 0.14) * (base_radius * lift);
            let radius = base_radius * (1. - 0.20 * lift);
            let face = Disc {
                center,
                radius: radius + ((radius - 130.).clamp(0., 21.) + 10.).min(radius * 0.24) * lift,
            };
            if let Some(old) = previous_back {
                old.paint_behind(&painter, back, face, pal, 1. - progress, &marked);
            }
            if let Some(layer) = &rings.behind {
                layer.paint_behind(&painter, back, face, pal, progress, &marked);
            }
            if lift > 0. {
                for (offset, opacity) in [(7., 24), (3., 46)] {
                    painter.circle_filled(
                        center + Vec2::new(1., offset) * lift,
                        face.radius,
                        Color32::from_black_alpha((opacity as f32 * lift) as u8),
                    );
                }
                // Opaque foreground: holes between child branches must not show parent data.
                painter.circle_filled(center, face.radius, pal.bg_base);
                painter.circle_stroke(
                    center,
                    face.radius,
                    Stroke::new(1., pal.border.gamma_multiply(lift)),
                );
            }

            let pointer = response.hover_pos().filter(|_| !moving);
            let mut over_back = false;
            if let Some(layer) = &rings.behind {
                let path = store.full_path(layer.folder);
                let label = format!("↖ {}", path.display());
                let font = FontId::proportional(12.);
                let (shown, _) =
                    elide_middle_keep_ext(&painter, &label, &font, (side * 0.36).max(28.));
                let label_rect = painter.text(
                    rect.left_top() + Vec2::new(5., 4.),
                    Align2::LEFT_TOP,
                    shown,
                    font,
                    pal.text_secondary.gamma_multiply(progress),
                );
                let anchor = back.center + Vec2::new(-0.67, -0.742) * back.radius;
                if side >= 300. && anchor.x > label_rect.right() + 12. {
                    painter.add(egui::Shape::line(
                        vec![
                            label_rect.right_center() + Vec2::new(5., 0.),
                            Pos2::new(anchor.x - 14., label_rect.center().y),
                            anchor,
                        ],
                        Stroke::new(1., pal.border.gamma_multiply(progress)),
                    ));
                }
                over_back = pointer.is_some_and(|p| {
                    label_rect.expand(3.).contains(p) || (back.contains(p) && !face.contains(p))
                });
                if over_back {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    response.clone().on_hover_text(format!(
                        "{} {}",
                        lang.text("Zurück zu", "Back to"),
                        path.display()
                    ));
                    if response.clicked() {
                        target = Some(layer.folder);
                    }
                }
            }
            let mouse = pointer.filter(|_| !over_back).map(|pos| pos - center);

            let hit = |v: Vec2| {
                let angle = (v.angle() + FRAC_PI_2).rem_euclid(TAU);
                let r = v.length() / radius;
                rings.face.arcs.iter().position(|a| {
                    let (i, o) = band(a.depth, rings.face.levels);
                    (i..=o).contains(&r) && (a.from..a.to).contains(&angle)
                })
            };
            let ring_hit = mouse.and_then(hit);
            if let Some(a) = ring_hit.map(|i| &rings.face.arcs[i]) {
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
                    .and_then(|i| rings.face.arcs[i].id)
                {
                    response
                        .dnd_set_drag_payload(ui_basket::CollectDrag(rings.picks.paths(store, id)));
                }
            }
            let hovered =
                ring_hit.or_else(|| rings.legend_hover.filter(|&i| i < rings.face.arcs.len()));
            let in_hole = mouse.is_some_and(|v| v.length() < band(0, rings.face.levels).0 * radius);
            let focus = hovered.map(|i| &rings.face.arcs[i]);
            path_hover = hovered;

            paint_guides(&painter, center, radius, rings.face.levels, pal);
            let collected_color = lerp(pal.text_muted, pal.bg_base, 0.52);
            if let Some(zoom) = &rings.zoom {
                zoom.paint(&painter, center, radius, rings, pal, &marked);
                ui.ctx().request_repaint();
            } else {
                let layer = painter.add(egui::Shape::Noop);
                let mut mesh = egui::Mesh::default();
                for arc in rings.face.arcs.iter() {
                    let (i, o) = band(arc.depth, rings.face.levels);
                    let inner = i * radius;
                    let outer = o * radius;
                    let is_marked = marked(arc.id.or(Some(arc.parent)));
                    let active = focus.is_some_and(|f| std::ptr::eq(f, arc));
                    let related = focus.is_none_or(|f| Rings::related(arc, f));
                    let mut color = if is_marked {
                        collected_color
                    } else {
                        Rings::color(arc, &pal)
                    };
                    if !related {
                        color = lerp(color, pal.bg_base, 0.44);
                    }
                    if arc.id.is_some_and(|id| rings.picks.ids.contains(&id)) {
                        color = pal.accent;
                    } else if active {
                        color = lerp(color, pal.text_primary, 0.14);
                    }
                    append_sector(
                        &mut mesh,
                        center,
                        (arc.from, arc.to),
                        (inner, outer),
                        color,
                        pal,
                        arc.id.is_some() && !arc.is_dir,
                    );
                    if active {
                        let n = ((arc.to - arc.from) * outer / 4.).ceil().max(1.) as usize;
                        let pts = (0..=n)
                            .map(|k| {
                                center
                                    + Vec2::angled(
                                        egui::lerp(arc.from..=arc.to, k as f32 / n as f32)
                                            - FRAC_PI_2,
                                    ) * outer
                            })
                            .collect();
                        painter.add(egui::Shape::line(pts, Stroke::new(2., pal.text_primary)));
                    }
                    if arc.depth <= 1 && related && (arc.to - arc.from) * inner > 20. {
                        if let Some(id) = arc.id {
                            sector_label(
                                &painter,
                                center,
                                (inner, outer),
                                arc,
                                &name_of(id),
                                color,
                            );
                        }
                    }
                }
                painter.set(layer, egui::Shape::mesh(mesh));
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
                            Rings::color(a, &pal)
                        },
                    ),
                ));
            }
            if let Some(phase) = glint {
                painter.add(egui::Shape::mesh(disc_reflection(
                    face,
                    phase,
                    self.settings.dark_mode,
                )));
            }
            let (title, size, share) = match focus {
                Some(a) => (
                    a.id.map_or(other_label.to_string(), name_of),
                    fmt(a.bytes),
                    Some(match a.id {
                        Some(_) => format!(
                            "{} · {}",
                            if a.is_dir {
                                lang.text("Ordner", "Folder")
                            } else {
                                lang.text("Datei", "File")
                            },
                            pct(a.bytes)
                        ),
                        None => pct(a.bytes),
                    }),
                ),
                None => (name_of(self.nav_dir), fmt(rings.face.total), None),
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

            if let Some(a) = mouse.and_then(hit).map(|i| &rings.face.arcs[i]) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    target = a.id;
                    if target.is_none() {
                        more = Some((a.parent, None, a.bytes));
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
                ui.horizontal_wrapped(|ui| {
                    for (icon, label) in [
                        (Icon::Folder, lang.text("Ordner · voll", "Folder · solid")),
                        (
                            Icon::File,
                            lang.text("Datei · schraffiert", "File · hatched"),
                        ),
                    ] {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.), Sense::hover());
                        paint_icon(ui.painter(), r, icon, pal.text_secondary);
                        ui.weak(label);
                    }
                });
                ui.separator();
                let top: Vec<usize> = rings
                    .face
                    .arcs
                    .iter()
                    .enumerate()
                    .filter(|(_, a)| a.parent == scope)
                    .map(|(i, _)| i)
                    .collect();
                for &i in top.iter().take(LEGEND_ROWS) {
                    let a = &rings.face.arcs[i];
                    let row_w = ui.available_width();
                    let (row, resp) = ui.allocate_exact_size(Vec2::new(row_w, 29.), sense);
                    if let Some(id) =
                        a.id.filter(|_| resp.drag_started_by(egui::PointerButton::Primary))
                    {
                        resp.dnd_set_drag_payload(ui_basket::CollectDrag(
                            rings.picks.paths(store, id),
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
                        Rings::color(a, &pal)
                    };
                    let sw = Rect::from_center_size(
                        Pos2::new(row.left() + 9., row.center().y),
                        Vec2::splat(17.),
                    );
                    if a.id.is_some() {
                        paint_icon(
                            ui.painter(),
                            sw,
                            if a.is_dir { Icon::Folder } else { Icon::File },
                            ink,
                        );
                    } else {
                        ui.painter().text(
                            sw.center(),
                            Align2::CENTER_CENTER,
                            "…",
                            FontId::proportional(14.),
                            ink,
                        );
                    }
                    let name = a.id.map_or(other_label.to_string(), name_of);
                    let name = if a.id.is_some_and(|id| rings.picks.ids.contains(&id)) {
                        format!("● {name}")
                    } else if collected {
                        format!("✓ {name}")
                    } else {
                        name
                    };
                    let share_end = row.right() - 3.;
                    let track_end = share_end - 50.;
                    let track_w = ((row_w - 215.) * 0.38).clamp(0., 80.);
                    let size_end = track_end - track_w - 9.;
                    let name_w = (size_end - row.left() - 92.).max(1.);
                    let font = FontId::proportional(14.);
                    let (shown, _) = elide_middle_keep_ext(ui.painter(), &name, &font, name_w);
                    ui.painter().text(
                        Pos2::new(row.left() + 24., row.center().y),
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
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        target = a.id;
                        if target.is_none() {
                            more = Some((a.parent, None, a.bytes));
                        }
                    }
                }
                if top.len() > LEGEND_ROWS {
                    let rest: u64 = top[LEGEND_ROWS..]
                        .iter()
                        .map(|&i| rings.face.arcs[i].bytes)
                        .sum();
                    if ui
                        .button(
                            RichText::new(format!(
                                "+ {} {} · {}",
                                top.len() - LEGEND_ROWS,
                                lang.text("weitere", "more"),
                                fmt(rest)
                            ))
                            .size(12.)
                            .color(pal.text_secondary),
                        )
                        .clicked()
                    {
                        more = Some((scope, Some(LEGEND_ROWS), rest));
                    }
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
                        let resp = ui
                            .horizontal(|ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::splat(17.), Sense::hover());
                                paint_icon(
                                    ui.painter(),
                                    r,
                                    if row.is_dir { Icon::Folder } else { Icon::File },
                                    pal.text_secondary,
                                );
                                ui.add(
                                    egui::Label::new(RichText::new(text).color(if mark {
                                        pal.text_muted
                                    } else {
                                        pal.text_primary
                                    }))
                                    .truncate()
                                    .sense(Sense::click_and_drag()),
                                )
                            })
                            .inner;
                        if resp.drag_started() {
                            resp.dnd_set_drag_payload(ui_basket::CollectDrag(
                                rings.picks.paths(store, id),
                            ));
                        }
                        if resp.clicked() {
                            target = Some(id);
                        }
                    }
                }
                rings.legend_hover = legend_hover;
            });
        });
        // Full path of what is under the mouse (the centre has only room for the name).
        let path = path_hover
            .and_then(|i| rings.face.arcs.get(i))
            .and_then(|a| a.id)
            .or_else(|| {
                self.vm
                    .selected()
                    .filter(|id| store.get(*id).is_some_and(|n| !n.is_dir()))
            })
            .map(|id| store.full_path(id).display().to_string())
            .unwrap_or_else(|| store.full_path(self.nav_dir).display().to_string());
        ui.add(egui::Label::new(RichText::new(&path).size(11.5).color(pal.text_muted)).truncate())
            .on_hover_text(path);
        if let Some((parent, limit, bytes)) = more {
            let shown: HashSet<_> = rings
                .face
                .arcs
                .iter()
                .filter(|a| a.parent == parent)
                .take(limit.unwrap_or(usize::MAX))
                .filter_map(|a| a.id)
                .collect();
            let mut rows: Vec<_> = store
                .children(parent)
                .filter(|id| !shown.contains(id))
                .filter_map(|id| {
                    let n = store.get(id)?;
                    let b = if key.2 == SizeMode::Allocated {
                        n.allocated_size
                    } else {
                        n.logical_size
                    };
                    (!n.is_deleted() && !store.is_excluded(id)).then_some((id, b))
                })
                .collect();
            rows.sort_unstable_by_key(|(id, b)| (std::cmp::Reverse(*b), id.0));
            self.analysis.more = Some(More {
                key,
                rows,
                bytes,
                query: String::new(),
                parent,
            });
        }
        if let Some(ids) = collect {
            rings.picks = Picks::default();
            self.collect_nodes(&ids, false);
            return;
        }
        if let Some(id) = target {
            let m = ui.input(|i| i.modifiers);
            if (m.shift || m.command || m.ctrl)
                && store.get(id).is_some_and(|n| n.parent.is_some())
                && id != self.nav_dir
                && store.get(self.nav_dir).is_none_or(|n| n.parent != id)
            {
                let parent = store.get(id).unwrap().parent;
                let siblings: Vec<_> = rings
                    .face
                    .arcs
                    .iter()
                    .filter(|a| a.parent == parent)
                    .filter_map(|a| a.id)
                    .collect();
                rings
                    .picks
                    .click(id, m.command || m.ctrl, m.shift, &siblings);
                return;
            }
            if store.get(id).is_some_and(|n| n.is_dir()) {
                self.navigate_to_dir(id, true);
            } else {
                self.select_single(id);
            }
        }
    }
}

pub(super) struct More {
    key: (u64, NodeId, SizeMode),
    parent: NodeId,
    rows: Vec<(NodeId, u64)>,
    bytes: u64,
    query: String,
}

impl DirectorySizeApp {
    pub(super) fn show_more(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let Some(m) = self.analysis.more.as_mut() else {
            return false;
        };
        let Some(s) = self.vm.store() else {
            return false;
        };
        if m.key != (s.generation(), self.nav_dir, self.vm.size_mode()) {
            self.analysis.more = None;
            return false;
        }
        if ui
            .button(lang.text("← Zum Ring", "← Back to ring"))
            .clicked()
        {
            self.analysis.more = None;
            return true;
        }
        ui.label(s.full_path(m.parent).display().to_string());
        let fmt = |b| format_size_locale(b, self.settings.size_unit_style, lang);
        let own = m.bytes.saturating_sub(m.rows.iter().map(|r| r.1).sum());
        ui.horizontal_wrapped(|ui| {
            ui.add(
                TextEdit::singleline(&mut m.query)
                    .hint_text(lang.text("Einträge suchen", "Find entries")),
            );
            ui.strong(format!(
                "{} {} · {}",
                m.rows.len(),
                lang.text("Einträge", "entries"),
                fmt(m.bytes)
            ));
            if own > 0 {
                ui.weak(format!(
                    "{} {}",
                    fmt(own),
                    lang.text("Ordner selbst / Rest", "directory itself / remainder")
                ));
            }
        });
        let q = m.query.to_lowercase();
        let hits: Vec<_> = m
            .rows
            .iter()
            .filter(|(id, _)| q.is_empty() || s.name_lossy(*id).to_lowercase().contains(&q))
            .collect();
        let mut click = None;
        ScrollArea::vertical()
            .id_salt(("ring-more", m.parent))
            .show_rows(ui, 24., hits.len(), |ui, range| {
                for i in range {
                    let &(id, b) = hits[i];
                    let label = format!("{}   {}", fmt(b), s.full_path(id).display());
                    if ui
                        .selectable_label(self.vm.selected() == Some(id), label)
                        .clicked()
                    {
                        click = Some(id);
                    }
                }
            });
        if let Some(id) = click {
            if s.get(id).is_some_and(|n| n.is_dir()) {
                self.analysis.more = None;
                self.navigate_to_dir(id, true);
            } else {
                self.select_single(id);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dirsize_core::EntrySpec;

    #[test]
    fn file_hatching_stays_inside_its_sector_in_a_shared_mesh() {
        let add = |mesh: &mut egui::Mesh, file| {
            append_sector(
                mesh,
                Pos2::ZERO,
                (FRAC_PI_2, std::f32::consts::PI),
                (30., 80.),
                Palette::DARK.accent,
                Palette::DARK,
                file,
            )
        };
        let mut mesh = egui::Mesh::default();
        add(&mut mesh, false);
        let solid_vertices = mesh.vertices.len();
        add(&mut mesh, true);
        assert!(mesh.is_valid());
        let hatch = &mesh.vertices[solid_vertices * 2..];
        assert!(!hatch.is_empty());
        for v in hatch {
            assert!(v.pos.x >= 0. && v.pos.y >= 0.);
            assert!((30.0..80.0).contains(&v.pos.to_vec2().length()));
        }
    }

    #[test]
    fn reflection_crosses_the_face_without_spilling_onto_the_parent() {
        let face = Disc {
            center: Pos2::new(27., 19.),
            radius: 185.,
        };
        for dark in [true, false] {
            for phase in [0., 1.] {
                assert!(disc_reflection(face, phase, dark).vertices.is_empty());
            }
            let mesh = disc_reflection(face, 0.5, dark);
            assert!(mesh.is_valid() && !mesh.indices.is_empty());
            assert!(mesh
                .vertices
                .iter()
                .all(|v| v.pos.distance(face.center) <= face.radius + 0.001));
            assert!(mesh
                .vertices
                .chunks_exact(2)
                .any(|chord| chord[0].color.a() > 135
                    && chord[0].pos.distance(chord[1].pos) > face.radius * 1.95));
        }
    }

    #[test]
    fn back_layer_remembers_a_jump_over_a_level() {
        let mut store = TreeStore::new(PathBuf::from("root"), 1, 0);
        let mut folder = NodeId::ROOT;
        let mut dirs = Vec::new();
        for name in [b"a", b"b", b"c"] {
            let entry = store.add_entry_unpropagated(
                folder,
                EntrySpec {
                    name,
                    is_dir: true,
                    is_symlink: false,
                    has_error: false,
                    logical_size: 0,
                    allocated_size: 1,
                    mtime_secs: 0,
                    dev: 0,
                    ino: 0,
                    nlink: 1,
                },
            );
            store.propagate_delta(folder, 0, 1, 0, 1);
            folder = entry.id;
            dirs.push(folder);
        }
        let open = |folder, old| {
            Rings::update(
                &store,
                (store.generation(), folder, SizeMode::Allocated),
                old,
                false,
                0.,
            )
        };
        let root = open(NodeId::ROOT, None);
        let b = open(dirs[1], Some(root));
        assert_eq!(b.behind.as_ref().unwrap().folder, NodeId::ROOT);
        let saved = b.face.arcs.clone();
        let c = open(dirs[2], Some(b));
        assert!(std::sync::Arc::ptr_eq(
            &saved,
            &c.behind.as_ref().unwrap().arcs
        ));
        let b = open(dirs[1], Some(c));
        assert!(std::sync::Arc::ptr_eq(&saved, &b.face.arcs));
        assert_eq!(b.behind.as_ref().unwrap().folder, NodeId::ROOT);
        assert!(open(NodeId::ROOT, Some(b)).behind.is_none());
    }
}

#[test]
fn ring_picks_range_is_local_and_ctrl_toggles() {
    let mut p = Picks::default();
    let ids = [NodeId(5), NodeId(2), NodeId(9)];
    p.click(ids[2], true, false, &ids);
    p.click(ids[0], false, true, &ids);
    assert_eq!(p.ids.len(), 3);
    p.click(ids[1], true, false, &ids);
    assert!(!p.ids.contains(&ids[1]));
    p.click(NodeId(8), false, true, &[NodeId(8)]);
    assert_eq!(p.ids, HashSet::from([NodeId(8)]));
}
