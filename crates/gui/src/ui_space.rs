//! "Where is the rest?" – the drive reports more used space than the scan found.

use super::*;
use dirsize_core::hidden_space::{Os, Reason, Verdict};

impl DirectorySizeApp {
    /// Card at the top of the Analysis view. Shown after a finished scan of a whole drive.
    pub(super) fn show_space_check(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let de = lang == Lang::De;
        let pal = self.palette;
        let Some(check) = self.last_scan.as_ref().and_then(|s| s.space.clone()) else {
            return;
        };
        let style = self.settings.size_unit_style;
        let size = |b: u64| format_size_locale(b, style, lang);
        let verdict = check.verdict();
        egui::CollapsingHeader::new(lang.text("Wo ist der Rest?", "Where is the rest?"))
            .default_open(matches!(verdict, Verdict::Hidden(_)))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} {}  ·  {} {}  ({})",
                        lang.text("Laufwerk belegt:", "Drive used:"),
                        size(check.drive_used),
                        lang.text("Scan gefunden:", "Scan found:"),
                        size(check.scanned),
                        lang.text("zum Scanzeitpunkt", "at scan time"),
                    ))
                    .color(pal.text_secondary),
                );
                let headline = check.headline(de, size);
                ui.label(RichText::new(headline).strong().size(15.0));
                let mut open_errors = false;
                for reason in check.reasons() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("•");
                        ui.label(reason.text(de, Os::CURRENT));
                        if matches!(reason, Reason::NoAccess(_))
                            && ui
                                .small_button(lang.text("Ordner zeigen", "Show folders"))
                                .clicked()
                        {
                            open_errors = true;
                        }
                    });
                }
                if open_errors {
                    self.show_errors_modal = true;
                }
            });
    }
}
