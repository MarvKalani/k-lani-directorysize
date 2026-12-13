use super::*;

impl DirectorySizeApp {
    pub(super) fn show_welcome(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let pal = self.palette;
        // Discovery prepends the personal folder. A later mounted volume may also be named Home.
        let (home, drives) = match self.mounts.split_first() {
            Some((first, rest)) if first.label == "Home" => (Some(first), rest),
            _ => (None, self.mounts.as_slice()),
        };
        let mut scan = None;
        ScrollArea::vertical()
            .id_salt("start_volumes")
            .show(ui, |ui| {
                let width = ui.available_width().min(1200.0);
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(width, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            if !self.expert {
                                ui.label(RichText::new(lang.text("Wo möchtest du Platz schaffen?", "Where do you need more space?")).font(theme::title_font(34.)));
                                ui.label(RichText::new(lang.text("Wähle ein Laufwerk oder einen Ordner. Der Scan liest nur die Belegung und verändert keine Dateien.", "Choose a drive or folder. Scanning checks disk usage without changing files.")).size(15.).color(pal.text_secondary));
                                ui.add_space(22.);
                                if ui.add(egui::Button::new(lang.text("Ordner auswählen …","Choose folder…")).min_size(egui::vec2(166.,34.))).clicked(){
                                    scan=pick_folder_dialog(None);
                                }
                                ui.add_space(24.);
                            }
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(if platform::MAC_APP_STORE {
                                        lang.text("Ordner auswählen", "Choose a folder")
                                    } else {
                                        lang.text("Laufwerke", "Drives")
                                    })
                                    .font(theme::title_font(if self.expert {34.}else{20.})),
                                );
                                if !platform::MAC_APP_STORE {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .button(lang.text("Aktualisieren", "Refresh"))
                                            .clicked()
                                        {
                                            self.mount_refresh.request();
                                        }
                                    });
                                }
                            });
                            ui.add_space(16.0);
                            if drives.is_empty() && self.expert {
                                if !platform::MAC_APP_STORE {
                                    ui.label(
                                        lang.text("Keine Laufwerke erkannt.", "No drives found."),
                                    );
                                }
                                if ui
                                    .add_enabled(
                                        !self.vm.is_busy(),
                                        egui::Button::new(
                                            lang.text("Ordner wählen…", "Choose folder…"),
                                        ),
                                    )
                                    .clicked()
                                {
                                    scan = pick_folder_dialog(None);
                                }
                            } else {
                                let columns =
                                    ((width + 16.0) / 320.0).floor().clamp(1.0, 3.0) as usize;
                                ui.spacing_mut().item_spacing.x = 16.0;
                                for row in drives.chunks(columns) {
                                    ui.columns(columns, |cols| {
                                        for (col, drive) in cols.iter_mut().zip(row) {
                                            col.push_id(&drive.path, |ui| {
                                                if self.drive_card(ui, drive) {
                                                    scan = Some(drive.path.clone());
                                                }
                                            });
                                        }
                                    });
                                    ui.add_space(10.0);
                                }
                            }
                            if let Some(home) = home {
                                ui.add_space(18.0);
                                ui.separator();
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    let (rect, _) =
                                        ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                                    paint_icon(ui.painter(), rect, Icon::Folder, pal.folder_tint);
                                    ui.label(lang.text("Persönlicher Ordner", "Home folder"));
                                    ui.label(
                                        RichText::new(home.path.display().to_string())
                                            .color(pal.text_secondary),
                                    );
                                    if ui
                                        .add_enabled(
                                            !self.vm.is_busy(),
                                            egui::Button::new(lang.strings().scan),
                                        )
                                        .clicked()
                                    {
                                        scan = Some(home.path.clone());
                                    }
                                });
                            }
                        },
                    );
                });
            });
        if let Some(path) = scan {
            self.start_scan(path);
        }
    }

    fn drive_card(&self, ui: &mut egui::Ui, drive: &QuickMount) -> bool {
        let pal = self.palette;
        let lang = self.settings.lang;
        let path = drive.path.to_string_lossy();
        let title = if path == "/" {
            lang.text("Systemlaufwerk", "System drive")
        } else {
            &drive.label
        };
        egui::Frame::NONE
            .fill(pal.bg_panel)
            .stroke(Stroke::new(1.0, pal.border))
            .inner_margin(20)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    paint_icon(ui.painter(), rect, Icon::Drive, pal.folder_tint);
                    ui.add(egui::Label::new(RichText::new(title).size(20.0)).truncate())
                        .on_hover_text(path.as_ref());
                });
                let space = drive.space.filter(|s| s.total_bytes > 0);
                let caption = match space {
                    Some(s) if title != path => format!(
                        "{}  ·  {} {}",
                        path,
                        self.fmt_size(s.total_bytes),
                        lang.text("gesamt", "total")
                    ),
                    Some(s) => format!(
                        "{} {}",
                        self.fmt_size(s.total_bytes),
                        lang.text("gesamt", "total")
                    ),
                    None => lang
                        .text("Kapazität unbekannt", "Capacity unknown")
                        .to_owned(),
                };
                ui.add(
                    egui::Label::new(RichText::new(caption).color(pal.text_secondary)).truncate(),
                )
                .on_hover_text(path.as_ref());
                ui.add_space(20.0);
                let ratio =
                    space.map(|s| (s.used_bytes as f64 / s.total_bytes as f64).clamp(0.0, 1.0));
                ui.horizontal(|ui| {
                    let value =
                        ratio.map_or_else(|| "—".to_owned(), |r| format!("{:.0} %", r * 100.0));
                    ui.label(RichText::new(value).font(theme::title_font(32.0)));
                    if ratio.is_some() {
                        ui.label(
                            RichText::new(lang.text("belegt", "used")).color(pal.text_secondary),
                        );
                    }
                });
                let (bar, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
                if let Some(r) = ratio {
                    ui.painter().rect_filled(bar, 0, pal.bar_track);
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            bar.min,
                            Vec2::new(bar.width() * r as f32, bar.height()),
                        ),
                        0,
                        pal.accent,
                    );
                }
                ui.add_space(4.0);
                if let Some(s) = space {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "{} {}",
                            self.fmt_size(s.used_bytes),
                            lang.text("belegt", "used")
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} {}",
                                    self.fmt_size(s.free_bytes),
                                    lang.text("verfügbar", "available")
                                ))
                                .color(pal.text_secondary),
                            );
                        });
                    });
                } else {
                    ui.label(lang.text(
                        "Keine Speicherangaben verfügbar.",
                        "Space information unavailable.",
                    ));
                }
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.add_enabled(
                        !self.vm.is_busy(),
                        egui::Button::new(RichText::new(lang.strings().scan).color(pal.on_accent))
                            .fill(pal.accent)
                            .min_size(Vec2::new(92.0, 28.0)),
                    )
                    .on_hover_text(path.as_ref())
                    .clicked()
                })
                .inner
            })
            .inner
    }
}
