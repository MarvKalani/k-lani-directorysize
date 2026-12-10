use crate::theme::Palette;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Response, Sense, Shape,
    Stroke, Vec2,
};
use std::f32::consts::TAU;

/// Zero-Dependency Vektor-Icon-Set (1:1 Geometrie zu `assets/icons/*.svg`, HiDPI-scharf).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Icon {
    Trash,
    DeleteForever,
    Refresh,
    Folder,
    FolderOpen,
    File,
    Symlink,
    Drive,
    Scan,
    Stop,
    Pause,
    Play,
    OpenExternal,
    Copy,
    Filter,
    Sun,
    Moon,
    Globe,
    Settings,
    ChevronRight,
    ChevronDown,
    MoveTo,
    Preview,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    Swap,
    Enter,
    History,
    Save,
    Undo,
    Redo,
    Search,
    Paste,
    Edit,
    LineNumbers,
    Wrap,
    Close,
    Plus,
    Minus,
}

/// Zeichnet ein Icon im 24×24-Koordinatensystem gestochen scharf in `rect`.
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height()) / 24.0;
    let ox = rect.center().x - 12.0 * s;
    let oy = rect.center().y - 12.0 * s;
    let pt = |x: f32, y: f32| Pos2::new(ox + x * s, oy + y * s);
    let sw = (1.8 * s).clamp(1.1, 2.2);
    let stroke = Stroke::new(sw, color);

    match icon {
        Icon::Trash => {
            // Deckel & Griff
            painter.line_segment([pt(4.0, 6.5), pt(20.0, 6.5)], stroke);
            painter.add(Shape::line(
                vec![pt(8.5, 6.5), pt(8.5, 4.0), pt(15.5, 4.0), pt(15.5, 6.5)],
                stroke,
            ));
            // Eimer-Korpus
            painter.add(Shape::line(
                vec![pt(5.8, 6.5), pt(6.8, 20.5), pt(17.2, 20.5), pt(18.2, 6.5)],
                stroke,
            ));
            // Zwei Innen-Rippen
            painter.line_segment([pt(10.0, 10.5), pt(10.3, 17.0)], stroke);
            painter.line_segment([pt(14.0, 10.5), pt(13.7, 17.0)], stroke);
        }
        Icon::DeleteForever => {
            painter.line_segment([pt(4.0, 6.5), pt(20.0, 6.5)], stroke);
            painter.add(Shape::line(
                vec![pt(8.5, 6.5), pt(8.5, 4.0), pt(15.5, 4.0), pt(15.5, 6.5)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(5.8, 6.5), pt(6.8, 20.5), pt(17.2, 20.5), pt(18.2, 6.5)],
                stroke,
            ));
            // X im Inneren
            painter.line_segment([pt(9.5, 11.0), pt(14.5, 16.0)], stroke);
            painter.line_segment([pt(14.5, 11.0), pt(9.5, 16.0)], stroke);
        }
        Icon::Refresh => {
            // 290°-Kreisbogen + Pfeilspitze oben rechts
            let mut pts = Vec::with_capacity(18);
            let cx = 12.0;
            let cy = 12.0;
            let r = 7.5;
            for i in 0..=16 {
                let a = -0.75 + (i as f32 / 16.0) * (TAU * 0.80);
                pts.push(pt(cx + r * a.cos(), cy + r * a.sin()));
            }
            painter.add(Shape::line(pts, stroke));
            painter.add(Shape::line(
                vec![pt(19.5, 4.5), pt(19.5, 9.2), pt(14.8, 9.2)],
                stroke,
            ));
        }
        Icon::Folder => {
            painter.rect_filled(
                Rect::from_min_max(pt(3., 10.), pt(21., 19.)),
                0,
                color.gamma_multiply(0.82),
            );
            painter.add(Shape::closed_line(
                vec![
                    pt(3.0, 6.5),
                    pt(9.5, 6.5),
                    pt(11.5, 8.8),
                    pt(21.0, 8.8),
                    pt(21.0, 19.0),
                    pt(3.0, 19.0),
                ],
                stroke,
            ));
        }
        Icon::FolderOpen => {
            painter.add(Shape::line(
                vec![
                    pt(3.0, 18.5),
                    pt(3.0, 6.5),
                    pt(9.5, 6.5),
                    pt(11.3, 8.5),
                    pt(19.5, 8.5),
                    pt(19.5, 11.0),
                ],
                stroke,
            ));
            painter.add(Shape::closed_line(
                vec![pt(3.0, 11.0), pt(21.5, 11.0), pt(19.2, 19.0), pt(3.0, 19.0)],
                stroke,
            ));
        }
        Icon::File => {
            painter.add(Shape::closed_line(
                vec![
                    pt(5.5, 3.5),
                    pt(14.0, 3.5),
                    pt(18.5, 8.0),
                    pt(18.5, 20.5),
                    pt(5.5, 20.5),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(14.0, 3.5), pt(14.0, 8.0), pt(18.5, 8.0)],
                stroke,
            ));
            painter.line_segment([pt(8., 13.), pt(16., 13.)], stroke);
            painter.line_segment([pt(8., 16.), pt(13., 16.)], stroke);
        }
        Icon::Symlink => {
            painter.add(Shape::line(
                vec![pt(13.5, 5.5), pt(19.0, 5.5), pt(19.0, 11.0)],
                stroke,
            ));
            painter.line_segment([pt(19.0, 5.5), pt(10.5, 14.0)], stroke);
            painter.add(Shape::line(
                vec![
                    pt(14.5, 14.5),
                    pt(14.5, 19.0),
                    pt(5.0, 19.0),
                    pt(5.0, 9.5),
                    pt(9.5, 9.5),
                ],
                stroke,
            ));
        }
        Icon::Drive => {
            let r = Rect::from_min_max(pt(3.5, 5.5), pt(20.5, 18.5));
            painter.rect_stroke(r, CornerRadius::same(2), stroke, egui::StrokeKind::Middle);
            painter.line_segment([pt(3.5, 14.0), pt(20.5, 14.0)], stroke);
            painter.circle_filled(pt(16.8, 16.3), (1.2 * s).max(1.0), color);
        }
        Icon::Scan => {
            painter.add(Shape::convex_polygon(
                vec![pt(6.5, 4.5), pt(19.5, 12.0), pt(6.5, 19.5)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Stop => {
            let r = Rect::from_min_max(pt(6.0, 6.0), pt(18.0, 18.0));
            painter.rect_filled(r, CornerRadius::same(2), color);
        }
        Icon::Pause => {
            for x in [6.5, 13.5] {
                let r = Rect::from_min_max(pt(x, 5.5), pt(x + 4.0, 18.5));
                painter.rect_filled(r, CornerRadius::same(1), color);
            }
        }
        Icon::Play => {
            painter.add(Shape::convex_polygon(
                vec![pt(7.0, 5.0), pt(19.0, 12.0), pt(7.0, 19.0)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::OpenExternal => {
            painter.add(Shape::line(
                vec![pt(14.0, 4.5), pt(19.5, 4.5), pt(19.5, 10.0)],
                stroke,
            ));
            painter.line_segment([pt(10.5, 13.5), pt(19.5, 4.5)], stroke);
            painter.add(Shape::line(
                vec![
                    pt(18.0, 13.5),
                    pt(18.0, 19.5),
                    pt(4.5, 19.5),
                    pt(4.5, 6.0),
                    pt(10.5, 6.0),
                ],
                stroke,
            ));
        }
        Icon::Copy => {
            let front = Rect::from_min_max(pt(9.0, 9.0), pt(19.5, 19.5));
            painter.rect_stroke(
                front,
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.add(Shape::line(
                vec![
                    pt(6.5, 15.0),
                    pt(4.5, 15.0),
                    pt(4.5, 4.5),
                    pt(15.0, 4.5),
                    pt(15.0, 6.5),
                ],
                stroke,
            ));
        }
        Icon::Filter => {
            painter.circle_stroke(pt(10.5, 10.5), 6.2 * s, stroke);
            painter.line_segment([pt(15.2, 15.2), pt(20.0, 20.0)], stroke);
        }
        Icon::Sun => {
            painter.circle_stroke(pt(12.0, 12.0), 3.8 * s, stroke);
            for i in 0..8 {
                let a = (i as f32 / 8.0) * TAU;
                painter.line_segment(
                    [
                        pt(12.0 + 6.4 * a.cos(), 12.0 + 6.4 * a.sin()),
                        pt(12.0 + 8.8 * a.cos(), 12.0 + 8.8 * a.sin()),
                    ],
                    stroke,
                );
            }
        }
        Icon::Moon => {
            let mut pts = Vec::with_capacity(14);
            for i in 0..=12 {
                let a = 0.6 + (i as f32 / 12.0) * (TAU * 0.65);
                pts.push(pt(12.0 + 7.2 * a.cos(), 12.0 + 7.2 * a.sin()));
            }
            pts.push(pt(14.5, 11.0));
            painter.add(Shape::closed_line(pts, stroke));
        }
        Icon::Globe => {
            painter.circle_stroke(pt(12.0, 12.0), 8.2 * s, stroke);
            painter.line_segment([pt(3.8, 12.0), pt(20.2, 12.0)], stroke);
            painter.add(Shape::line(
                vec![pt(12.0, 3.8), pt(8.8, 12.0), pt(12.0, 20.2)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(12.0, 3.8), pt(15.2, 12.0), pt(12.0, 20.2)],
                stroke,
            ));
        }
        Icon::Settings => {
            // Zahnrad: Innenkreis + Außenring + 8 Zähne
            painter.circle_stroke(pt(12.0, 12.0), 3.1 * s, stroke);
            painter.circle_stroke(pt(12.0, 12.0), 6.5 * s, stroke);
            for i in 0..8 {
                let a = (i as f32 / 8.0) * TAU;
                painter.line_segment(
                    [
                        pt(12.0 + 6.8 * a.cos(), 12.0 + 6.8 * a.sin()),
                        pt(12.0 + 9.4 * a.cos(), 12.0 + 9.4 * a.sin()),
                    ],
                    stroke,
                );
            }
        }
        Icon::ChevronRight => {
            painter.add(Shape::line(
                vec![pt(9.0, 6.5), pt(15.5, 12.0), pt(9.0, 17.5)],
                stroke,
            ));
        }
        Icon::ChevronDown => {
            painter.add(Shape::line(
                vec![pt(6.5, 9.0), pt(12.0, 15.5), pt(17.5, 9.0)],
                stroke,
            ));
        }
        Icon::MoveTo => {
            // Ordner-Umriss + Pfeil nach rechts hinein
            painter.add(Shape::line(
                vec![
                    pt(10.0, 18.5),
                    pt(20.5, 18.5),
                    pt(20.5, 8.5),
                    pt(12.5, 8.5),
                    pt(10.5, 6.2),
                    pt(4.5, 6.2),
                    pt(4.5, 9.5),
                ],
                stroke,
            ));
            painter.line_segment([pt(3.5, 13.5), pt(14.5, 13.5)], stroke);
            painter.add(Shape::line(
                vec![pt(11.0, 10.5), pt(14.8, 13.5), pt(11.0, 16.5)],
                stroke,
            ));
        }
        Icon::Preview => {
            // Auge (oberer & unterer Bogen + Pupille)
            painter.add(Shape::line(
                vec![
                    pt(2.8, 12.0),
                    pt(6.5, 7.5),
                    pt(12.0, 6.2),
                    pt(17.5, 7.5),
                    pt(21.2, 12.0),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![
                    pt(2.8, 12.0),
                    pt(6.5, 16.5),
                    pt(12.0, 17.8),
                    pt(17.5, 16.5),
                    pt(21.2, 12.0),
                ],
                stroke,
            ));
            painter.circle_stroke(pt(12.0, 12.0), 2.8 * s, stroke);
        }
        Icon::History => {
            // Uhr mit Rückwärtspfeil: offener Kreis, Pfeilspitze, Zeiger
            let c = pt(12.5, 12.5);
            let r = 8.0 * s;
            let pts: Vec<Pos2> = (0..=28)
                .map(|i| {
                    let a = std::f32::consts::PI * (1.15 + 1.55 * i as f32 / 28.0 * 1.2);
                    Pos2::new(c.x + r * a.cos(), c.y + r * a.sin())
                })
                .collect();
            let start = pts[0];
            painter.add(Shape::line(pts, stroke));
            painter.add(Shape::line(
                vec![
                    Pos2::new(start.x - 2.6 * s, start.y - 2.2 * s),
                    start,
                    Pos2::new(start.x + 2.4 * s, start.y - 1.4 * s),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(12.5, 8.0), pt(12.5, 12.5), pt(15.8, 14.6)],
                stroke,
            ));
        }
        Icon::ArrowLeft => {
            painter.line_segment([pt(19.0, 12.0), pt(5.5, 12.0)], stroke);
            painter.add(Shape::line(
                vec![pt(11.0, 6.5), pt(5.5, 12.0), pt(11.0, 17.5)],
                stroke,
            ));
        }
        Icon::ArrowRight => {
            painter.line_segment([pt(5.0, 12.0), pt(18.5, 12.0)], stroke);
            painter.add(Shape::line(
                vec![pt(13.0, 6.5), pt(18.5, 12.0), pt(13.0, 17.5)],
                stroke,
            ));
        }
        Icon::Swap => {
            painter.add(Shape::line(
                vec![pt(3., 8.), pt(20., 8.), pt(16., 4.)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(21., 16.), pt(4., 16.), pt(8., 20.)],
                stroke,
            ));
        }
        Icon::Enter => {
            painter.add(Shape::line(
                vec![pt(20., 5.), pt(20., 14.), pt(4., 14.)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(9., 9.), pt(4., 14.), pt(9., 19.)],
                stroke,
            ));
        }
        Icon::ArrowUp => {
            painter.line_segment([pt(12.0, 19.0), pt(12.0, 5.5)], stroke);
            painter.add(Shape::line(
                vec![pt(6.5, 11.0), pt(12.0, 5.5), pt(17.5, 11.0)],
                stroke,
            ));
        }
        Icon::Save => {
            // Diskette: Körper mit abgeschrägter Ecke, Schieber oben, Etikett unten
            painter.add(Shape::closed_line(
                vec![
                    pt(4.5, 4.5),
                    pt(16.5, 4.5),
                    pt(19.5, 7.5),
                    pt(19.5, 19.5),
                    pt(4.5, 19.5),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(8.0, 4.5), pt(8.0, 9.0), pt(15.0, 9.0), pt(15.0, 4.5)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![pt(7.5, 19.5), pt(7.5, 13.5), pt(16.5, 13.5), pt(16.5, 19.5)],
                stroke,
            ));
        }
        Icon::Undo | Icon::Redo => {
            // Bogenpfeil; Redo ist gespiegelt
            let flip = icon == Icon::Redo;
            let fx = |x: f32| if flip { 24.0 - x } else { x };
            let p = |x: f32, y: f32| pt(fx(x), y);
            let mut body = vec![p(5.0, 9.5), p(14.0, 9.5)];
            for i in 0..=12 {
                let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 12.0;
                body.push(p(14.0 + 4.75 * a.cos(), 14.25 + 4.75 * a.sin()));
            }
            body.push(p(8.0, 19.0));
            painter.add(Shape::line(body, stroke));
            painter.add(Shape::line(
                vec![p(9.0, 5.5), p(5.0, 9.5), p(9.0, 13.5)],
                stroke,
            ));
        }
        Icon::Search => {
            painter.circle_stroke(pt(10.5, 10.5), 5.8 * s, stroke);
            painter.line_segment([pt(14.8, 14.8), pt(19.5, 19.5)], stroke);
        }
        Icon::Paste => {
            painter.add(Shape::line(
                vec![
                    pt(9.0, 5.5),
                    pt(5.5, 5.5),
                    pt(5.5, 20.5),
                    pt(18.5, 20.5),
                    pt(18.5, 5.5),
                    pt(15.0, 5.5),
                ],
                stroke,
            ));
            painter.rect_stroke(
                Rect::from_min_max(pt(9.0, 3.5), pt(15.0, 7.5)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([pt(9.0, 12.0), pt(15.0, 12.0)], stroke);
            painter.line_segment([pt(9.0, 16.0), pt(13.5, 16.0)], stroke);
        }
        Icon::Edit => {
            // Stift schräg
            painter.add(Shape::closed_line(
                vec![
                    pt(15.5, 4.5),
                    pt(19.5, 8.5),
                    pt(9.0, 19.0),
                    pt(4.5, 19.5),
                    pt(5.0, 15.0),
                ],
                stroke,
            ));
            painter.line_segment([pt(13.0, 7.0), pt(17.0, 11.0)], stroke);
        }
        Icon::LineNumbers => {
            for (i, y) in [6.5f32, 12.0, 17.5].into_iter().enumerate() {
                painter.text(
                    pt(5.5, y),
                    Align2::CENTER_CENTER,
                    format!("{}", i + 1),
                    FontId::monospace(6.2 * s),
                    color,
                );
                painter.line_segment([pt(10.0, y), pt(20.0, y)], stroke);
            }
        }
        Icon::Wrap => {
            painter.line_segment([pt(4.0, 6.5), pt(20.0, 6.5)], stroke);
            let mut mid = vec![pt(4.0, 12.0), pt(16.5, 12.0)];
            for i in 0..=8 {
                let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 8.0;
                mid.push(pt(16.5 + 2.75 * a.cos(), 14.75 + 2.75 * a.sin()));
            }
            mid.push(pt(12.0, 17.5));
            painter.add(Shape::line(mid, stroke));
            painter.add(Shape::line(
                vec![pt(14.0, 15.5), pt(12.0, 17.5), pt(14.0, 19.5)],
                stroke,
            ));
            painter.line_segment([pt(4.0, 17.5), pt(8.0, 17.5)], stroke);
        }
        Icon::Close => {
            painter.line_segment([pt(6.5, 6.5), pt(17.5, 17.5)], stroke);
            painter.line_segment([pt(17.5, 6.5), pt(6.5, 17.5)], stroke);
        }
        Icon::Plus => {
            painter.line_segment([pt(5.5, 12.0), pt(18.5, 12.0)], stroke);
            painter.line_segment([pt(12.0, 5.5), pt(12.0, 18.5)], stroke);
        }
        Icon::Minus => {
            painter.line_segment([pt(5.5, 12.0), pt(18.5, 12.0)], stroke);
        }
    }
}

/// Kompakter Icon-Only-Button (z. B. Papierkorb, Refresh, Öffnen, Kopieren, Theme).
pub fn icon_only_button(
    ui: &mut egui::Ui,
    icon: Icon,
    tint: Color32,
    pal: Palette,
    enabled: bool,
    tooltip: &str,
) -> Response {
    let size = Vec2::new(28.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );

    let bg = if !enabled {
        Color32::TRANSPARENT
    } else if resp.is_pointer_button_down_on() {
        pal.bg_row_selected
    } else if resp.hovered() {
        pal.bg_row_hover
    } else {
        pal.bg_elevated
    };

    let border = if !enabled {
        Color32::TRANSPARENT
    } else if resp.hovered() {
        pal.accent
    } else {
        pal.border
    };

    let draw_tint = if enabled {
        tint
    } else {
        Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 80)
    };

    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::ZERO, bg);
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(15.0));
    paint_icon(painter, icon_rect, icon, draw_tint);

    resp.on_hover_text(tooltip)
}

/// Icon-Umschalter (z. B. Zeilennummern, Umbruch): eingeschaltet hinterlegt und in Akzentfarbe.
pub fn icon_toggle_button(
    ui: &mut egui::Ui,
    icon: Icon,
    on: bool,
    pal: Palette,
    tooltip: &str,
) -> Response {
    let size = Vec2::new(28.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let bg = if resp.is_pointer_button_down_on() || on {
        pal.bg_row_selected
    } else if resp.hovered() {
        pal.bg_row_hover
    } else {
        pal.bg_elevated
    };
    let border = if on || resp.hovered() {
        pal.accent
    } else {
        pal.border
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::ZERO, bg);
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(15.0));
    paint_icon(
        painter,
        icon_rect,
        icon,
        if on { pal.accent } else { pal.text_secondary },
    );
    resp.on_hover_text(tooltip)
}

/// Moderner Icon + Text Button (z. B. Scannen, Stopp, Laufwerk-Pill, Sprache DE/EN).
#[allow(clippy::too_many_arguments)] // reine Darstellungsparameter, ein Struct brächte nichts
pub fn icon_text_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    icon_tint: Color32,
    text_color: Color32,
    fill: Color32,
    border: Color32,
    tooltip: Option<&str>,
) -> Response {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, text_color);
    let total_w = 8.0 + 14.0 + 6.0 + galley.size().x + 9.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(total_w, 24.0), Sense::click());

    let draw_fill = if resp.hovered() {
        Color32::from_rgb(
            fill.r().saturating_add(12),
            fill.g().saturating_add(12),
            fill.b().saturating_add(12),
        )
    } else {
        fill
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::ZERO, draw_fill);
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, if resp.hovered() { icon_tint } else { border }),
        egui::StrokeKind::Inside,
    );

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0, rect.center().y),
        Vec2::splat(13.5),
    );
    paint_icon(painter, icon_rect, icon, icon_tint);
    painter.text(
        Pos2::new(rect.left() + 25.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        text_color,
    );

    if let Some(tip) = tooltip {
        resp.on_hover_text(tip)
    } else {
        resp
    }
}
