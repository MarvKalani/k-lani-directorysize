use crate::settings::{AppSettings, HeatmapPreset};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Painter, Rect, Stroke, Vec2, Visuals,
};

#[derive(Copy, Clone, Debug)]
pub struct Palette {
    pub bg_base: Color32,
    pub bg_panel: Color32,
    pub bg_elevated: Color32,
    pub bg_row_alt: Color32,
    pub bg_row_hover: Color32,
    pub bg_row_selected: Color32,
    pub border: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub bar_track: Color32,
    pub folder_tint: Color32,
}

impl Palette {
    pub const DARK: Self = Self {
        bg_base: Color32::from_rgb(22, 24, 23),
        bg_panel: Color32::from_rgb(29, 32, 30),
        bg_elevated: Color32::from_rgb(39, 43, 40),
        bg_row_alt: Color32::from_rgb(26, 29, 27),
        bg_row_hover: Color32::from_rgb(46, 51, 45),
        bg_row_selected: Color32::from_rgb(61, 58, 44),
        border: Color32::from_rgb(66, 70, 63),
        text_primary: Color32::from_rgb(240, 238, 228),
        text_secondary: Color32::from_rgb(190, 195, 183),
        text_muted: Color32::from_rgb(158, 163, 153),
        on_accent: Color32::from_rgb(29, 27, 21),
        accent: Color32::from_rgb(237, 191, 116),
        danger: Color32::from_rgb(239, 83, 80),
        success: Color32::from_rgb(52, 211, 153),
        bar_track: Color32::from_rgb(60, 65, 58),
        folder_tint: Color32::from_rgb(198, 190, 164),
    };

    pub const LIGHT: Self = Self {
        bg_base: Color32::from_rgb(246, 248, 252),
        bg_panel: Color32::from_rgb(255, 255, 255),
        bg_elevated: Color32::from_rgb(238, 242, 249),
        bg_row_alt: Color32::from_rgb(249, 250, 253),
        bg_row_hover: Color32::from_rgb(232, 240, 254),
        bg_row_selected: Color32::from_rgb(214, 230, 255),
        border: Color32::from_rgb(216, 223, 235),
        text_primary: Color32::from_rgb(18, 24, 38),
        text_secondary: Color32::from_rgb(76, 88, 110),
        text_muted: Color32::from_rgb(126, 138, 160),
        on_accent: Color32::WHITE,
        accent: Color32::from_rgb(135, 80, 19),
        danger: Color32::from_rgb(220, 38, 38),
        success: Color32::from_rgb(16, 155, 108),
        bar_track: Color32::from_rgb(228, 234, 244),
        folder_tint: Color32::from_rgb(107, 86, 56),
    };
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let r = (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round() as u8;
    let g = (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round() as u8;
    let bl = (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round() as u8;
    Color32::from_rgb(r, g, bl)
}

/// Berechnet die kontinuierliche Heatmap-Farbe für `ratio` in `0.0..=1.0`
/// (0.0 = klein/entspannt, 1.0 = größter Brocken). Standard: Gelb (1.0) → Grün (0.0).
pub fn heatmap_color(ratio: f32, settings: &AppSettings) -> Color32 {
    let t = ratio.clamp(0.0, 1.0);
    match settings.heatmap_preset {
        HeatmapPreset::Accent => {
            if settings.dark_mode {
                Palette::DARK.accent
            } else {
                Palette::LIGHT.accent
            }
        }
        HeatmapPreset::YellowGreen => {
            // Smaragdgrün (#22C55E) -> Limette (#84CC16) -> Warmes Goldgelb (#FACC15)
            let low = [34, 197, 94];
            let mid = [132, 204, 22];
            let high = [250, 204, 21];
            if t < 0.5 {
                lerp_rgb(low, mid, t * 2.0)
            } else {
                lerp_rgb(mid, high, (t - 0.5) * 2.0)
            }
        }
        HeatmapPreset::CyanBlue => {
            // Ruhiges Blau (#3B82F6) -> Leuchtendes Cyan (#22D3EE)
            lerp_rgb([59, 130, 246], [34, 211, 238], t)
        }
        HeatmapPreset::VioletIndigo => {
            // Indigo (#6366F1) -> Modernes Violett (#C084FC)
            lerp_rgb([99, 102, 241], [192, 132, 252], t)
        }
        HeatmapPreset::RedGreen => {
            // Klassisch Ampel: Grün (#22C55E) -> Amber (#F59E0B) -> Korall-Rot (#EF4444)
            let low = [34, 197, 94];
            let mid = [245, 158, 11];
            let high = [239, 68, 68];
            if t < 0.5 {
                lerp_rgb(low, mid, t * 2.0)
            } else {
                lerp_rgb(mid, high, (t - 0.5) * 2.0)
            }
        }
        HeatmapPreset::Custom => lerp_rgb(settings.heatmap_low, settings.heatmap_high, t),
    }
}

/// Liefert (dezente Hintergrund-Füllung, klare Akzent-Linie) für den optionalen Balken hinter dem Namen.
pub fn inline_bar_colors(ratio: f32, settings: &AppSettings) -> (Color32, Color32) {
    let base = heatmap_color(ratio, settings);
    let fill_alpha = if settings.dark_mode { 36 } else { 42 };
    let line_alpha = if settings.dark_mode { 220 } else { 210 };
    (
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), fill_alpha),
        Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), line_alpha),
    )
}

/// Einheitlicher, scharfer Prozent-/Heatmap-Balken mit Rahmen und zentrierter Beschriftung
/// (genutzt in Details, Top-100 Dateien und Dateitypen).
pub fn paint_percent_bar(
    painter: &Painter,
    rect: Rect,
    bar_ratio: f32,
    heat_ratio: f32,
    label: &str,
    settings: &AppSettings,
    pal: Palette,
) {
    let bar_ratio = bar_ratio.clamp(0.0, 1.0);
    painter.rect_filled(rect, CornerRadius::ZERO, pal.bar_track);
    if bar_ratio > 0.001 {
        let fill_w = (rect.width() * bar_ratio).max(2.0);
        let base = heatmap_color(heat_ratio, settings);
        let fill = Color32::from_rgba_unmultiplied(
            base.r(),
            base.g(),
            base.b(),
            if settings.dark_mode { 145 } else { 155 },
        );
        painter.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height())),
            CornerRadius::ZERO,
            fill,
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(11.5),
        pal.text_primary,
    );
}

pub fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default();
    let name = "IBM Plex Sans";
    fonts.font_data.insert(
        name.into(),
        FontData::from_static(include_bytes!("../../../assets/fonts/IBMPlexSans-Text.ttf")).into(),
    );
    fonts
        .families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, name.into());
    ctx.set_fonts(fonts);
}

pub fn title_font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) -> Palette {
    let pal = if dark { Palette::DARK } else { Palette::LIGHT };
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    // At fractional Windows zoom levels, prefer pixel-aligned, hinted glyphs.
    // Egui applies grayscale coverage, so fractional glyph offsets soften vertical stems.
    #[cfg(windows)]
    {
        visuals.text_options.font_hinting = true;
        visuals.text_options.subpixel_binning = false;
    }

    visuals.panel_fill = pal.bg_panel;
    visuals.window_fill = pal.bg_panel;
    visuals.extreme_bg_color = pal.bg_base;
    visuals.faint_bg_color = pal.bg_row_alt;
    visuals.override_text_color = Some(pal.text_primary);
    visuals.selection.bg_fill = pal.bg_row_selected;
    visuals.selection.stroke = Stroke::new(1.0, pal.accent);

    visuals.widgets.noninteractive.bg_fill = pal.bg_panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::ZERO;

    visuals.widgets.inactive.bg_fill = pal.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = pal.bg_elevated;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.inactive.corner_radius = CornerRadius::ZERO;

    visuals.widgets.hovered.bg_fill = pal.bg_row_hover;
    visuals.widgets.hovered.weak_bg_fill = pal.bg_row_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.accent);
    visuals.widgets.hovered.corner_radius = CornerRadius::ZERO;

    visuals.widgets.active.bg_fill = pal.bg_row_selected;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, pal.accent);
    visuals.widgets.active.corner_radius = CornerRadius::ZERO;

    visuals.widgets.open.corner_radius = CornerRadius::ZERO;
    visuals.window_corner_radius = CornerRadius::ZERO;
    visuals.menu_corner_radius = CornerRadius::ZERO;
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 4.0);
        style.spacing.button_padding = Vec2::new(8.0, 4.0);
    });
    pal
}

/// Erzeugt das passende 64×64 RGBA-Fenster-Icon (identisch zu `assets/favicon.svg`, facettiertes "M") – 0 extra Crates.
pub fn build_window_icon() -> egui::IconData {
    const W: usize = 64;
    const H: usize = 64;
    let mut rgba = vec![0u8; W * H * 4];

    let set_px = |buf: &mut [u8], x: usize, y: usize, c: [u8; 4]| {
        if x < W && y < H {
            let idx = (y * W + x) * 4;
            buf[idx..idx + 4].copy_from_slice(&c);
        }
    };

    let in_rounded_rect =
        |x: f32, y: f32, rx0: f32, ry0: f32, rx1: f32, ry1: f32, r: f32| -> bool {
            if x < rx0 || x > rx1 || y < ry0 || y > ry1 {
                return false;
            }
            let r = r.min((rx1 - rx0) * 0.5).min((ry1 - ry0) * 0.5).max(0.0);
            let lo_x = rx0 + r;
            let hi_x = (rx1 - r).max(lo_x);
            let lo_y = ry0 + r;
            let hi_y = (ry1 - r).max(lo_y);
            let cx = x.clamp(lo_x, hi_x);
            let cy = y.clamp(lo_y, hi_y);
            let dx = x - cx;
            let dy = y - cy;
            dx * dx + dy * dy <= r * r
        };

    let in_tri = |px: f32, py: f32, a: (f32, f32), b: (f32, f32), c: (f32, f32)| -> bool {
        let sign = |p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)| -> f32 {
            (p1.0 - p3.0) * (p2.1 - p3.1) - (p2.0 - p3.0) * (p1.1 - p3.1)
        };
        let d1 = sign((px, py), a, b);
        let d2 = sign((px, py), b, c);
        let d3 = sign((px, py), c, a);
        let has_neg = (d1 < 0.0) || (d2 < 0.0) || (d3 < 0.0);
        let has_pos = (d1 > 0.0) || (d2 > 0.0) || (d3 > 0.0);
        !(has_neg && has_pos)
    };

    // Facetten des kristallinen "M" (identisch zu `assets/favicon.svg`)
    type Point = (f32, f32);
    let facets: &[(Point, Point, Point, [u8; 4])] = &[
        ((6.0, 46.0), (11.2, 35.0), (16.4, 46.0), [125, 28, 52, 255]),
        ((11.2, 35.0), (16.4, 46.0), (21.6, 35.0), [184, 50, 94, 255]),
        (
            (11.2, 35.0),
            (16.4, 24.0),
            (21.6, 35.0),
            [162, 63, 140, 255],
        ),
        (
            (16.4, 24.0),
            (21.6, 12.5),
            (21.6, 35.0),
            [206, 132, 219, 255],
        ),
        (
            (21.6, 12.5),
            (26.8, 24.0),
            (21.6, 35.0),
            [165, 86, 201, 255],
        ),
        (
            (21.6, 35.0),
            (26.8, 24.0),
            (32.0, 35.0),
            [118, 63, 178, 255],
        ),
        (
            (21.6, 35.0),
            (26.8, 46.0),
            (32.0, 35.0),
            [154, 83, 194, 255],
        ),
        ((26.8, 46.0), (32.0, 35.0), (37.2, 46.0), [99, 64, 158, 255]),
        ((32.0, 35.0), (37.2, 24.0), (42.4, 35.0), [42, 94, 168, 255]),
        (
            (32.0, 35.0),
            (37.2, 46.0),
            (42.4, 35.0),
            [70, 114, 189, 255],
        ),
        (
            (37.2, 24.0),
            (42.4, 12.5),
            (42.4, 35.0),
            [93, 146, 207, 255],
        ),
        (
            (42.4, 12.5),
            (47.6, 24.0),
            (42.4, 35.0),
            [59, 138, 199, 255],
        ),
        (
            (42.4, 35.0),
            (47.6, 24.0),
            (52.8, 35.0),
            [56, 168, 209, 255],
        ),
        ((42.4, 35.0), (47.6, 46.0), (52.8, 35.0), [23, 77, 150, 255]),
        (
            (47.6, 46.0),
            (52.8, 35.0),
            (58.0, 46.0),
            [45, 117, 186, 255],
        ),
    ];

    for y in 0..H {
        for x in 0..W {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            if !in_rounded_rect(fx, fy, 2.0, 2.0, 62.0, 62.0, 14.0) {
                continue;
            }
            if !in_rounded_rect(fx, fy, 3.6, 3.6, 60.4, 60.4, 12.6) {
                let u = (fx / 64.0).clamp(0.0, 1.0);
                let rim = [
                    (140.0 + u * (56.0 - 140.0)) as u8,
                    (100.0 + u * (170.0 - 100.0)) as u8,
                    (200.0 + u * (230.0 - 200.0)) as u8,
                    255,
                ];
                set_px(&mut rgba, x, y, rim);
                continue;
            }
            let t = ((fx + fy) / 128.0).clamp(0.0, 1.0);
            let bg = [
                (19.0 + t * (11.0 - 19.0)) as u8,
                (28.0 + t * (17.0 - 28.0)) as u8,
                (49.0 + t * (32.0 - 49.0)) as u8,
                255,
            ];
            set_px(&mut rgba, x, y, bg);

            for &(a, b, c, col) in facets {
                if in_tri(fx, fy, a, b, c) {
                    set_px(&mut rgba, x, y, col);
                    break;
                }
            }

            if in_rounded_rect(fx, fy, 11.0, 51.5, 35.0, 54.1, 1.3) {
                let u = ((fx - 11.0) / 24.0).clamp(0.0, 1.0);
                set_px(
                    &mut rgba,
                    x,
                    y,
                    [
                        (221.0 + u * (168.0 - 221.0)) as u8,
                        (75.0 + u * (85.0 - 75.0)) as u8,
                        (107.0 + u * (247.0 - 107.0)) as u8,
                        255,
                    ],
                );
            } else if in_rounded_rect(fx, fy, 37.5, 51.5, 53.0, 54.1, 1.3) {
                let u = ((fx - 37.5) / 15.5).clamp(0.0, 1.0);
                set_px(
                    &mut rgba,
                    x,
                    y,
                    [
                        (139.0 + u * (56.0 - 139.0)) as u8,
                        (92.0 + u * (189.0 - 92.0)) as u8,
                        (246.0 + u * (248.0 - 246.0)) as u8,
                        255,
                    ],
                );
            }
        }
    }

    egui::IconData {
        rgba,
        width: W as u32,
        height: H as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_icon_generates_cleanly() {
        let icon = build_window_icon();
        assert_eq!(icon.width, 64);
        assert_eq!(icon.height, 64);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
    }
}
