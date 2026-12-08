//! Zoom der ganzen Oberfläche, wie in Word oder im Browser: Strg/Cmd + Plus/Minus/0,
//! Strg/Cmd + Mausrad und ein Menü in der Kopfleiste. Gespeichert als `ui_zoom` in Prozent.
//!
//! Der Bereich endet bei 50–300 %: Darunter ist die Schrift nicht mehr lesbar, darüber passt
//! selbst auf großen Bildschirmen kaum noch eine Zeile Bedienelemente ins Fenster.

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, MouseWheelUnit};

pub const MIN: u16 = 50;
pub const MAX: u16 = 300;
pub const DEFAULT: u16 = 100;
/// Feste Stufen für Plus/Minus und das Menü.
pub const STEPS: &[u16] = &[50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];

/// Mausrad-Weg (in Punkten) für eine Stufe.
const WHEEL_STEP: f32 = 50.0;

pub fn clamp(z: u16) -> u16 {
    z.clamp(MIN, MAX)
}

/// Nächste Stufe nach oben bzw. unten.
pub fn step(z: u16, up: bool) -> u16 {
    if up {
        STEPS.iter().copied().find(|&s| s > z).unwrap_or(MAX)
    } else {
        STEPS.iter().rev().copied().find(|&s| s < z).unwrap_or(MIN)
    }
}

pub fn factor(z: u16) -> f32 {
    f32::from(clamp(z)) / 100.0
}

/// Zoom-Tasten und Strg/Cmd+Mausrad dieses Frames. Liefert den neuen Wert, falls er sich ändert.
/// `wheel_acc` sammelt kleine Trackpad-Schritte, bis eine ganze Stufe erreicht ist.
pub fn handle_input(ctx: &egui::Context, current: u16, wheel_acc: &mut f32) -> Option<u16> {
    let mut z = current;
    ctx.input_mut(|i| {
        let reset = KeyboardShortcut::new(Modifiers::COMMAND, Key::Num0);
        let zoom_in = [
            KeyboardShortcut::new(Modifiers::COMMAND, Key::Plus),
            KeyboardShortcut::new(Modifiers::COMMAND, Key::Equals),
        ];
        let zoom_out = KeyboardShortcut::new(Modifiers::COMMAND, Key::Minus);
        if i.consume_shortcut(&reset) {
            z = DEFAULT;
        }
        for sc in &zoom_in {
            if i.consume_shortcut(sc) {
                z = step(z, true);
            }
        }
        if i.consume_shortcut(&zoom_out) {
            z = step(z, false);
        }

        let mut wheel = 0.0;
        for e in &i.events {
            if let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } = e
            {
                if modifiers.ctrl || modifiers.command {
                    wheel += delta.y
                        * match unit {
                            MouseWheelUnit::Point => 1.0,
                            MouseWheelUnit::Line => WHEEL_STEP,
                            MouseWheelUnit::Page => WHEEL_STEP * 4.0,
                        };
                }
            }
        }
        if wheel == 0.0 {
            return;
        }
        *wheel_acc += wheel;
        while wheel_acc.abs() >= WHEEL_STEP {
            let up = *wheel_acc > 0.0;
            z = step(z, up);
            *wheel_acc -= WHEEL_STEP.copysign(*wheel_acc);
        }
    });
    (z != current).then_some(z)
}

/// Kompakte Bedienung: −, Prozent-Auswahl, +. Liefert den gewählten Wert bei Änderung.
pub fn controls(ui: &mut egui::Ui, current: u16, tip_out: &str, tip_in: &str) -> Option<u16> {
    let mut out = None;
    if ui
        .add_enabled(current > MIN, egui::Button::new("−"))
        .on_hover_text(tip_out)
        .clicked()
    {
        out = Some(step(current, false));
    }
    egui::ComboBox::from_id_salt("ui_zoom_combo")
        .selected_text(format!("{current} %"))
        .width(72.0)
        .show_ui(ui, |ui| {
            for &s in STEPS {
                if ui
                    .selectable_label(s == current, format!("{s} %"))
                    .clicked()
                {
                    out = Some(s);
                }
            }
        });
    if ui
        .add_enabled(current < MAX, egui::Button::new("+"))
        .on_hover_text(tip_in)
        .clicked()
    {
        out = Some(step(current, true));
    }
    out.filter(|&z| z != current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_snap_to_next_level_and_stop_at_bounds() {
        assert_eq!(step(100, true), 110);
        assert_eq!(step(100, false), 90);
        assert_eq!(step(105, true), 110);
        assert_eq!(step(105, false), 100);
        assert_eq!(step(MAX, true), MAX);
        assert_eq!(step(MIN, false), MIN);
        assert_eq!(clamp(10), MIN);
        assert_eq!(clamp(900), MAX);
        assert!(STEPS.windows(2).all(|w| w[0] < w[1]));
        assert_eq!((STEPS[0], *STEPS.last().unwrap()), (MIN, MAX));
    }
}
