use super::*;
use dirsize_core::TreeStore;
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) struct Rings {
    key: (u64, NodeId, SizeMode),
    arcs: Vec<Arc>,
}
struct Arc {
    id: Option<NodeId>,
    depth: u8,
    from: f32,
    to: f32,
    bytes: u64,
    color: Color32,
}
const COLORS: [Color32; 6] = [
    Color32::from_rgb(63, 143, 214),
    Color32::from_rgb(224, 149, 67),
    Color32::from_rgb(77, 169, 128),
    Color32::from_rgb(168, 125, 205),
    Color32::from_rgb(214, 111, 135),
    Color32::from_rgb(68, 166, 178),
];

impl Rings {
    fn new(store: &TreeStore, key: (u64, NodeId, SizeMode)) -> Self {
        let mut rings = Self {
            key,
            arcs: Vec::new(),
        };
        let mut pending = vec![(key.1, 0, 0., TAU, None)];
        while let Some((parent, depth, from, to, hue)) = pending.pop() {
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
            let total = size(parent);
            if total == 0 {
                continue;
            }
            // Only keep arcs large enough to hit. Many tiny items share the grey sector.
            let mut large: Vec<_> = store
                .children(parent)
                .filter_map(|id| {
                    let bytes = size(id);
                    let angle = (to - from) * (bytes as f64 / total as f64) as f32;
                    (angle >= 0.024 && bytes > 0).then_some((bytes, id, angle))
                })
                .collect();
            large.sort_by_key(|&(size, id, _)| (std::cmp::Reverse(size), id.0));
            let (mut cursor, mut remaining) = (from, total);
            for (i, (bytes, id, angle)) in large.into_iter().enumerate() {
                let next = (cursor + angle).min(to);
                let base = hue.unwrap_or(COLORS[i % COLORS.len()]);
                let color = base.gamma_multiply(1.0 - depth as f32 * 0.15);
                rings.arcs.push(Arc {
                    id: Some(id),
                    depth,
                    from: cursor,
                    to: next,
                    bytes,
                    color,
                });
                if depth < 2 && store.get(id).is_some_and(|n| n.is_dir()) {
                    pending.push((id, depth + 1, cursor, next, Some(base)));
                }
                remaining = remaining.saturating_sub(bytes);
                cursor = next;
            }
            if remaining > 0 && cursor < to {
                rings.arcs.push(Arc {
                    id: None,
                    depth,
                    from: cursor,
                    to,
                    bytes: remaining,
                    color: Color32::from_gray(115),
                })
            }
        }
        rings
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
        let side = ui.available_width().clamp(120., 280.);
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
        let center = rect.center();
        let ring = side / 8.;
        let mouse = response.hover_pos().map(|pos| pos - center);
        let mut target = None;
        let mut label = String::new();
        for arc in &rings.arcs {
            let inner = ring * (1. + arc.depth as f32);
            let outer = inner + ring - 1.;
            let hover = mouse.is_some_and(|v| {
                let angle = (v.angle() + FRAC_PI_2).rem_euclid(TAU);
                (inner..=outer).contains(&v.length()) && (arc.from..arc.to).contains(&angle)
            });
            let steps = ((arc.to - arc.from) * outer / 5.).ceil().max(1.) as usize;
            let mut mesh = egui::Mesh::default();
            let color = if hover {
                arc.color.gamma_multiply(1.2)
            } else {
                arc.color
            };
            for i in 0..=steps {
                let t = arc.from + (arc.to - arc.from) * i as f32 / steps as f32 - FRAC_PI_2;
                let unit = Vec2::angled(t);
                mesh.colored_vertex(center + unit * inner, color);
                mesh.colored_vertex(center + unit * outer, color);
                if i > 0 {
                    let n = (2 * i) as u32;
                    mesh.add_triangle(n - 2, n - 1, n);
                    mesh.add_triangle(n, n - 1, n + 1);
                }
            }
            ui.painter().add(egui::Shape::mesh(mesh));
            if hover {
                label = match arc.id {
                    Some(id) => store.full_path(id).display().to_string(),
                    None => {
                        if lang == Lang::De {
                            "Weitere Einträge und Ordnerbelegung".into()
                        } else {
                            "Other entries and directory allocation".into()
                        }
                    }
                };
                label.push_str(&format!(" · {}", dirsize_core::format_bytes_iec(arc.bytes)));
                target = arc
                    .id
                    .filter(|id| store.get(*id).is_some_and(|n| n.is_dir()));
            }
        }
        if self.nav_dir != NodeId::ROOT {
            ui.painter().text(
                center,
                Align2::CENTER_CENTER,
                "↑",
                FontId::proportional(20.),
                self.palette.text_primary,
            );
            if mouse.is_some_and(|v| v.length() < ring) {
                target = store.get(self.nav_dir).map(|n| n.parent);
                label = if lang == Lang::De {
                    "Übergeordneter Ordner".into()
                } else {
                    "Parent directory".into()
                };
            }
        }
        if label.is_empty() {
            label = store.full_path(self.nav_dir).display().to_string();
        }
        ui.label(label);
        if response.clicked() {
            if let Some(id) = target {
                self.navigate_to_dir(id, true);
            }
        }
    }
}
