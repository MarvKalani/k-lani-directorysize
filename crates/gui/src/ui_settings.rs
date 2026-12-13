use super::*;

impl DirectorySizeApp {
    /// Öffnet/schließt Einstellungen bzw. Protokoll und merkt sich die Arbeitsansicht.
    pub(super) fn toggle_side_view(&mut self, view: MainView) {
        if self.main_view == view {
            self.main_view = self.prev_view;
            return;
        }
        if !matches!(
            self.main_view,
            MainView::Settings | MainView::Log | MainView::Excludes
        ) {
            self.prev_view = self.main_view;
        }
        if view == MainView::Log {
            self.log_dirty = true;
        }
        self.main_view = view;
    }

    pub(super) fn show_action_log_page(&mut self, ui: &mut egui::Ui) {
        if self.log_dirty {
            self.log_entries = ActionLog::read_recent(300);
            self.log_dirty = false;
        }
        let pal = self.palette;
        let lang = self.settings.lang;
        let tr = lang.strings();
        let unit_style = self.settings.size_unit_style;

        let mut clear_log_now = false;
        let mut toggle_log_changed = false;

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr.log_title)
                    .strong()
                    .size(14.5)
                    .color(pal.text_primary),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if confirm_log_clear(ui, lang, pal) {
                    clear_log_now = true;
                }
                if ui.button(tr.log_open_dir).clicked() {
                    if let Some(p) = ActionLog::default_path() {
                        let dir = p.parent().unwrap_or(&p);
                        let _ = std::fs::create_dir_all(dir);
                        if let Err(e) = open_in_file_manager(dir) {
                            self.status_toast = Some((e, true));
                        }
                    }
                }
                if ui.button(tr.log_reload).clicked() {
                    self.log_dirty = true;
                }
                if let Some(trash) = dirsize_core::app_trash_directory() {
                    if trash.is_dir()
                        && ui
                            .button(if lang == Lang::De {
                                "App-Papierkorb"
                            } else {
                                "App Trash"
                            })
                            .clicked()
                    {
                        if let Err(error) = open_in_file_manager(&trash) {
                            self.status_toast = Some((error, true));
                        }
                    }
                }
                if ui
                    .checkbox(&mut self.settings.audit_log_enabled, tr.log_enabled_toggle)
                    .changed()
                {
                    toggle_log_changed = true;
                }
            });
        });
        if let Some(p) = ActionLog::default_path() {
            ui.label(
                RichText::new(p.display().to_string())
                    .monospace()
                    .size(11.0)
                    .color(pal.text_muted),
            );
        }

        if toggle_log_changed {
            ActionLog::set_persistent(self.settings.audit_log_enabled);
            self.invalidate_link_history();
            self.save_settings();
        }
        if clear_log_now {
            match ActionLog::clear() {
                Ok(()) => {
                    self.log_entries.clear();
                    self.invalidate_link_history();
                    self.log_dirty = false;
                    self.status_toast = Some((tr.toast_log_cleared.into(), false));
                }
                Err(e) => {
                    self.status_toast = Some((e, true));
                }
            }
        }
        ui.separator();

        if !self.settings.audit_log_enabled {
            ui.label(
                RichText::new(tr.log_disabled_hint)
                    .size(12.0)
                    .color(Color32::from_rgb(250, 204, 21)),
            );
            ui.add_space(4.0);
        }

        if self.log_entries.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new(tr.log_empty).color(pal.text_muted));
            return;
        }

        let mut undo_entry: Option<ActionLogEntry> = None;

        ScrollArea::vertical()
            .id_salt("action_log_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in &self.log_entries {
                    let (badge, col) = match entry.kind {
                        ActionKind::Trash => (tr.log_trash, pal.accent),
                        ActionKind::PartialPermanent => (
                            lang.text("Teilweise gelöscht", "Partially deleted"),
                            pal.danger,
                        ),
                        ActionKind::Permanent => (tr.log_permanent, pal.danger),
                        ActionKind::Move => (tr.log_move, pal.success),
                        ActionKind::Copy => (tr.log_copy, Color32::from_rgb(56, 189, 248)),
                        ActionKind::Restore => (tr.log_restore, Color32::from_rgb(168, 85, 247)),
                        ActionKind::Rename => (tr.log_rename, pal.text_secondary),
                        ActionKind::Mkdir => (tr.log_mkdir, pal.text_secondary),
                        ActionKind::Sync => (tr.log_sync, pal.accent),
                        ActionKind::LinkReference => (
                            lang.text("Referenz gespeichert", "Reference saved"),
                            pal.accent,
                        ),
                        ActionKind::LinkChanged => (
                            lang.text("Hardlink verändert", "Hard link changed"),
                            pal.danger,
                        ),
                        ActionKind::Hardlink => ("Hardlink", pal.accent),
                        ActionKind::LinkProtect => (
                            lang.text("Schreibschutz gesetzt", "Write protection enabled"),
                            pal.accent,
                        ),
                        ActionKind::LinkUnprotect => (
                            lang.text("Schreibschutz entfernt", "Write protection removed"),
                            pal.accent,
                        ),
                        ActionKind::Detach => (
                            lang.text("Hardlink getrennt", "Hard link detached"),
                            pal.accent,
                        ),
                    };
                    let can_undo = entry.can_undo();

                    ui.horizontal_wrapped(|ui| {
                        if can_undo
                            && ui
                                .small_button(RichText::new(tr.log_undo).color(pal.accent).strong())
                                .clicked()
                        {
                            undo_entry = Some(entry.clone());
                        }
                        ui.label(
                            RichText::new(&entry.timestamp)
                                .monospace()
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                        ui.label(
                            RichText::new(format!("[{badge}]"))
                                .monospace()
                                .strong()
                                .size(11.5)
                                .color(col),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{:>10}",
                                if entry.kind == ActionKind::PartialPermanent {
                                    format!("{} {}", entry.items, tr.toast_entries)
                                } else {
                                    format_size_locale(entry.bytes, unit_style, lang)
                                }
                            ))
                            .monospace()
                            .size(12.0)
                            .color(pal.text_primary),
                        );
                        ui.label(
                            RichText::new(format!(
                                "({} {})",
                                format_int_locale(entry.items as u64, lang),
                                tr.toast_entries
                            ))
                            .size(11.5)
                            .color(pal.text_secondary),
                        );
                        ui.label(
                            RichText::new(entry.source.display().to_string())
                                .monospace()
                                .size(12.0)
                                .color(pal.text_primary),
                        );
                        if let Some(dst) = &entry.destination {
                            ui.label(
                                RichText::new(format!("-> {}", dst.display()))
                                    .monospace()
                                    .size(11.5)
                                    .color(pal.text_secondary),
                            );
                        }
                    });
                    ui.add_space(2.0);
                }
            });

        if let Some(entry) = undo_entry {
            self.trigger_undo(entry);
        }
    }

    pub(super) fn show_settings_page(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let tr = self.settings.lang.strings();
        let mut changed = false;
        let mut open_excludes = false;
        let mut sort_changed = false;
        let was_tree = self.settings.size_tree;

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(760.0);
                let help = egui::CollapsingHeader::new(if self.settings.lang == Lang::De { "Kommandozeilenhilfe (Deutsch)" } else { "Command-line reference (German)" });
                help.open(self.open_cli_help.then_some(true)).show(ui, |ui| {
                    let mut sections = dirsize_core::CLI_REFERENCE.split("\n## ");
                    if let Some(intro) = sections.next() {
                        ui.label(intro.lines().skip(1).collect::<Vec<_>>().join(" ").replace('`', "").trim());
                    }
                    for section in sections {
                        let Some((title, body)) = section.split_once('\n') else { continue };
                        ui.collapsing(title.trim(), |ui| {
                            let mut code = false;
                            for line in body.lines().filter(|s| !s.is_empty()) {
                                if line.starts_with("```") { code = !code; continue; }
                                if code { ui.monospace(line); } else { ui.label(line.replace('`',"")); }
                            }
                        });
                    }
                });
                self.open_cli_help=false;
                ui.horizontal(|ui| {
                    let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    paint_icon(ui.painter(), ic_r, Icon::Settings, pal.accent);
                    ui.label(
                        RichText::new(tr.set_title)
                            .size(20.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.expert && ui.button(tr.set_back_to_tree).clicked() {
                            self.main_view = self.prev_view;
                        }
                    });
                });
                ui.add_space(10.0);

                let lang=self.settings.lang;
                settings_card(ui,pal,lang.text("Beim Start","On startup"),|ui|{
                    ui.horizontal_wrapped(|ui|{
                        changed|=ui.radio_value(&mut self.settings.expert_start,false,lang.text("Einfache Ansicht","Simple view")).changed();
                        changed|=ui.radio_value(&mut self.settings.expert_start,true,lang.text("Expertenmodus","Expert mode")).changed();
                    });
                    ui.weak(lang.text("Gilt ab dem nächsten Start. Zwischen den Ansichten kannst du jederzeit wechseln.","Applies on the next launch. You can switch views at any time."));
                });
                ui.add_space(10.);
                ui.collapsing(self.settings.lang.text("Diagnose", "Diagnostics"), |ui| {
                    if let Some(mem) = self.vm.memory_stats() {
                        ui.label(format!("{} {} · {:.1} B/Node · {}", format_int_locale(mem.live_nodes as u64, self.settings.lang), self.settings.lang.text("Einträge", "entries"), mem.bytes_per_node, self.fmt_size(mem.total_bytes as u64)));
                        ui.label(format!("{} {:.0} µs", self.settings.lang.text("Projektion", "Projection"), self.vm.last_projection_elapsed().as_secs_f64()*1_000_000.0));
                    }
                    if let Some(scan) = &self.last_scan {
                        let seconds = scan.elapsed.as_secs_f64();
                        ui.label(format!("{} · {} Threads · {:.1} ms · {:.2} M/s", scan.backend, scan.threads, seconds * 1000.0, scan.nodes as f64 / seconds.max(1e-9) / 1e6));
                    }
                });
                settings_card(ui, pal, tr.set_sec_ui, |ui| {
                    let lang = self.settings.lang;
                    ui.label(RichText::new(lang.text("Ergebnisansicht", "Results layout")).strong());
                    ui.horizontal_wrapped(|ui| {
                        changed |= ui.radio_value(&mut self.settings.size_tree, true,
                            lang.text("Größenbaum", "Size tree")).changed();
                        changed |= ui.radio_value(&mut self.settings.size_tree, false,
                            lang.text("Klassisch · Ordnerbaum und Liste", "Classic · folders and list")).changed();
                    });
                    ui.separator();
                    ui.label(RichText::new(format!("{}:", tr.set_launch_mode)).strong());
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .radio_value(
                                &mut self.settings.default_mode,
                                LaunchMode::Auto,
                                tr.set_launch_auto,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.settings.default_mode,
                                LaunchMode::Gui,
                                tr.set_launch_gui,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.settings.default_mode,
                                LaunchMode::Tui,
                                tr.set_launch_tui,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });

                    ui.add_space(4.0);
                    if ui
                        .checkbox(&mut self.settings.ctrl_c_copy, tr.set_ctrl_c_copy)
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.settings.editor_line_numbers,
                            tr.set_editor_line_numbers,
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(&mut self.settings.editor_word_wrap, tr.set_editor_word_wrap)
                        .changed()
                    {
                        changed = true;
                    }
                    changed |= ui.checkbox(&mut self.settings.reduce_motion, self.settings.lang.text("Bewegung reduzieren", "Reduce motion")).changed();
                    let mut name_auto = self.settings.name_col_width.is_none();
                    if ui.checkbox(&mut name_auto, tr.set_name_col_auto).changed() {
                        self.settings.name_col_width = if name_auto { None } else { Some(320.0) };
                        changed = true;
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}:", tr.set_language)).strong());
                        if ui
                            .selectable_label(self.settings.lang == Lang::De, "Deutsch")
                            .clicked()
                        {
                            self.settings.lang = Lang::De;
                            changed = true;
                        }
                        if ui
                            .selectable_label(self.settings.lang == Lang::En, "English")
                            .clicked()
                        {
                            self.settings.lang = Lang::En;
                            changed = true;
                        }
                    });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}:", tr.zoom_label)).strong())
                            .on_hover_text(tr.zoom_tip);
                        if let Some(z) = zoom::controls(
                            ui,
                            self.settings.ui_zoom,
                            tr.zoom_out_tip,
                            tr.zoom_in_tip,
                        ) {
                            let ctx = ui.ctx().clone();
                            self.set_ui_zoom(&ctx, z);
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}:", tr.set_theme)).strong());
                        if ui
                            .selectable_label(self.settings.dark_mode, tr.set_theme_dark)
                            .clicked()
                        {
                            self.settings.dark_mode = true;
                            changed = true;
                        }
                        if ui
                            .selectable_label(!self.settings.dark_mode, tr.set_theme_light)
                            .clicked()
                        {
                            self.settings.dark_mode = false;
                            changed = true;
                        }
                    });

                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("{}:", tr.set_units)).strong());
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .radio_value(
                                &mut self.settings.size_unit_style,
                                SizeUnitStyle::BinaryShort,
                                tr.set_units_short,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.settings.size_unit_style,
                                SizeUnitStyle::BinaryIec,
                                tr.set_units_iec,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.settings.size_unit_style,
                                SizeUnitStyle::DecimalSi,
                                tr.set_units_si,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}:", tr.set_percent_basis)).strong());
                        if ui
                            .selectable_label(
                                self.settings.percent_mode == SizeMode::Allocated,
                                tr.allocated,
                            )
                            .clicked()
                        {
                            self.settings.percent_mode = SizeMode::Allocated;
                            let _ = self.vm.dispatch(Command::SetSizeMode(SizeMode::Allocated));
                            changed = true;
                        }
                        if ui
                            .selectable_label(
                                self.settings.percent_mode == SizeMode::Logical,
                                tr.logical,
                            )
                            .clicked()
                        {
                            self.settings.percent_mode = SizeMode::Logical;
                            let _ = self.vm.dispatch(Command::SetSizeMode(SizeMode::Logical));
                            changed = true;
                        }
                    });

                    ui.add_space(4.0);
                    if ui
                        .checkbox(&mut self.settings.show_name_inline_bar, tr.set_inline_name_bar)
                        .changed()
                    {
                        changed = true;
                    }

                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("{}:", tr.set_heatmap_title)).strong());
                    ui.horizontal_wrapped(|ui| {
                        changed |= ui.radio_value(&mut self.settings.heatmap_preset, HeatmapPreset::Accent,
                            self.settings.lang.text("Akzentfarbe", "Accent color")).changed();
                        if ui
                            .radio_value(
                                &mut self.settings.heatmap_preset,
                                HeatmapPreset::YellowGreen,
                                tr.set_hm_yellow_green,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.settings.heatmap_preset,
                                HeatmapPreset::CyanBlue,
                                tr.set_hm_cyan_blue,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.settings.heatmap_preset,
                                HeatmapPreset::VioletIndigo,
                                tr.set_hm_violet_indigo,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.settings.heatmap_preset,
                                HeatmapPreset::RedGreen,
                                tr.set_hm_red_green,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .radio_value(
                                &mut self.settings.heatmap_preset,
                                HeatmapPreset::Custom,
                                tr.set_hm_custom,
                            )
                            .changed()
                        {
                            changed = true;
                        }
                    });

                    if self.settings.heatmap_preset == HeatmapPreset::Custom {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(tr.set_hm_low);
                            if ui
                                .color_edit_button_srgb(&mut self.settings.heatmap_low)
                                .changed()
                            {
                                changed = true;
                            }
                            ui.add_space(12.0);
                            ui.label(tr.set_hm_high);
                            if ui
                                .color_edit_button_srgb(&mut self.settings.heatmap_high)
                                .changed()
                            {
                                changed = true;
                            }
                        });
                    }

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr.set_hm_preview)
                                .size(12.0)
                                .color(pal.text_secondary),
                        );
                        let (grad_rect, _) =
                            ui.allocate_exact_size(Vec2::new(260.0, 18.0), Sense::hover());
                        let p = ui.painter();
                        let steps = 40usize;
                        let step_w = grad_rect.width() / steps as f32;
                        for s in 0..steps {
                            let t = s as f32 / (steps - 1) as f32;
                            let c = heatmap_color(t, &self.settings);
                            p.rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(grad_rect.left() + s as f32 * step_w, grad_rect.top()),
                                    Vec2::new(step_w + 0.8, grad_rect.height()),
                                ),
                                CornerRadius::ZERO,
                                c,
                            );
                        }
                        p.rect_stroke(
                            grad_rect,
                            CornerRadius::same(4),
                            Stroke::new(1.0, pal.border),
                            egui::StrokeKind::Inside,
                        );
                        p.text(
                            Pos2::new(grad_rect.left() + 6.0, grad_rect.center().y),
                            Align2::LEFT_CENTER,
                            "0%",
                            FontId::monospace(10.5),
                            Color32::from_rgb(12, 16, 24),
                        );
                        p.text(
                            Pos2::new(grad_rect.right() - 6.0, grad_rect.center().y),
                            Align2::RIGHT_CENTER,
                            "100%",
                            FontId::monospace(10.5),
                            Color32::from_rgb(12, 16, 24),
                        );
                    });
                });

                ui.add_space(10.0);

                let is_de_set = self.settings.lang == Lang::De;
                let mc_card_title = if is_de_set {
                    "Commander-Zusatzfunktionen (modular an-/abschaltbar)"
                } else {
                    "Commander Extra Features (modular toggles)"
                };
                settings_card(ui, pal, mc_card_title, |ui| {
                    ui.label(
                        RichText::new(if is_de_set {
                            "Schalte einzelne Funktionsgruppen ab, wenn dir die Oberfläche zu voll wird. Deaktivierte Kürzel und Hilfe-Einträge werden ausgeblendet."
                        } else {
                            "Disable individual feature modules anytime to keep the interface clean. Disabled shortcuts and help entries are hidden."
                        })
                        .size(12.0)
                        .color(pal.text_secondary),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(if is_de_set {
                                "Minimal (alle Zusatzfunktionen aus)"
                            } else {
                                "Minimal (disable all extras)"
                            })
                            .clicked()
                        {
                            self.settings.mc_features = McFeatures::minimal();
                            changed = true;
                        }
                        if ui
                            .button(if is_de_set {
                                "MC-Profi (alle 5 Module an)"
                            } else {
                                "MC Pro (enable all 5 modules)"
                            })
                            .clicked()
                        {
                            self.settings.mc_features = McFeatures::all();
                            changed = true;
                        }
                    });
                    ui.add_space(6.0);
                    if ui
                        .checkbox(
                            &mut self.settings.mc_features.file_ops,
                            if is_de_set {
                                "1. Datei-Grundfunktionen: Umbenennen (Shift+F6 / R) & Neue Datei im Editor (Shift+F4 / n)"
                            } else {
                                "1. File Basics: Rename (Shift+F6 / R) & New File in Editor (Shift+F4 / n)"
                            },
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.settings.mc_features.search_filter,
                            if is_de_set {
                                "2. Suche & Filter: Live-Filter (/), RAM-Baumsuche (f) & Versteckte Dateien (.)"
                            } else {
                                "2. Search & Filter: Live Filter (/), RAM Tree Search (f) & Hidden Files (.)"
                            },
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.settings.mc_features.batch_select,
                            if is_de_set {
                                "3. Auswahl & Vergleich: Muster markieren (+ / - / *) & Split-Ordnervergleich (=)"
                            } else {
                                "3. Batch Select & Diff: Pattern Select (+ / - / *) & Split Folder Compare (=)"
                            },
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if !platform::MAC_APP_STORE
                        && ui.checkbox(
                            &mut self.settings.mc_features.shell_tools,
                            if is_de_set {
                                "4. Shell-Integration: Befehl ausführen (!) & Interaktive Subshell (Strg+O)"
                            } else {
                                "4. Shell Integration: Run Command (!) & Interactive Subshell (Ctrl+O)"
                            },
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.settings.mc_features.pro_extras,
                            if is_de_set {
                                "5. Profi-Extras: Rechte/chmod (a), Symlink (L), Archive (A) & Lesezeichen (b)"
                            } else {
                                "5. Pro Extras: Permissions/chmod (a), Symlink (L), Archives (A) & Bookmarks (b)"
                            },
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });

                ui.add_space(10.0);

                settings_card(ui, pal, tr.set_sec_move, |ui| {
                    ui.label(
                        RichText::new(tr.set_move_hint)
                            .size(12.0)
                            .color(pal.text_secondary),
                    );
                    ui.add_space(6.0);

                    let mut remove_idx: Option<usize> = None;
                    let target_count = self.settings.move_targets.len();
                    for idx in 0..target_count {
                        let is_active = self.settings.active_move_target == idx;
                        ui.horizontal(|ui| {
                            if target_count > 1 {
                                if ui
                                    .radio(is_active, format!("{}.", idx + 1))
                                    .clicked()
                                {
                                    self.settings.active_move_target = idx;
                                    changed = true;
                                }
                            } else {
                                ui.label(RichText::new("1.").strong().color(pal.success));
                            }
                            if ui
                                .add(
                                    TextEdit::singleline(
                                        &mut self.settings.move_targets[idx].label,
                                    )
                                    .desired_width(120.0)
                                    .hint_text(tr.set_move_label_hint),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            let mut path_str = self.settings.move_targets[idx]
                                .path
                                .to_string_lossy()
                                .into_owned();
                            if ui
                                .add(
                                    TextEdit::singleline(&mut path_str)
                                        .desired_width(340.0)
                                        .hint_text(tr.set_move_path_hint),
                                )
                                .changed()
                            {
                                self.settings.move_targets[idx].path = PathBuf::from(path_str);
                                changed = true;
                            }
                            if ui.button(tr.browse_folder).clicked() {
                                if let Some(p) = pick_folder_dialog(None) {
                                    if self.settings.move_targets[idx].label.trim().is_empty() {
                                        self.settings.move_targets[idx].label =
                                            MoveTarget::default_label_for(&p);
                                    }
                                    self.settings.move_targets[idx].path = p;
                                    changed = true;
                                }
                            }
                            if ui
                                .button(RichText::new("×").color(pal.danger).strong())
                                .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    }
                    if let Some(rm) = remove_idx {
                        self.settings.move_targets.remove(rm);
                        if self.settings.move_targets.is_empty() {
                            self.settings.active_move_target = 0;
                        } else if self.settings.active_move_target >= self.settings.move_targets.len()
                        {
                            self.settings.active_move_target = self.settings.move_targets.len() - 1;
                        }
                        changed = true;
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.new_target_label)
                                .desired_width(120.0)
                                .hint_text(tr.set_move_label_hint),
                        );
                        ui.add(
                            TextEdit::singleline(&mut self.new_target_path)
                                .desired_width(340.0)
                                .hint_text(tr.set_move_path_hint),
                        );
                        if ui.button(tr.browse_folder).clicked() {
                            if let Some(p) = pick_folder_dialog(None) {
                                if self.new_target_label.trim().is_empty() {
                                    self.new_target_label = MoveTarget::default_label_for(&p);
                                }
                                self.new_target_path = p.to_string_lossy().into_owned();
                            }
                        }
                        let can_add = !self.new_target_path.trim().is_empty();
                        if ui
                            .add_enabled(can_add, egui::Button::new(tr.set_move_add))
                            .clicked()
                        {
                            let pb = PathBuf::from(self.new_target_path.trim());
                            let mt = MoveTarget::new(self.new_target_label.clone(), pb);
                            self.settings.move_targets.push(mt);
                            self.settings.active_move_target = self.settings.move_targets.len() - 1;
                            self.new_target_label.clear();
                            self.new_target_path.clear();
                            changed = true;
                        }
                    });
                });

                ui.add_space(10.0);

                settings_card(ui, pal, tr.set_sec_columns, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .checkbox(&mut self.settings.show_col_logical, tr.col_size)
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .checkbox(&mut self.settings.show_col_allocated, tr.col_allocated)
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .checkbox(&mut self.settings.show_col_files, tr.col_files)
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .checkbox(&mut self.settings.show_col_dirs, tr.col_dirs)
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .checkbox(&mut self.settings.show_col_percent, tr.col_percent_alloc)
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .checkbox(&mut self.settings.show_col_mtime, tr.col_mtime)
                            .changed()
                        {
                            changed = true;
                        }
                    });
                });

                ui.add_space(10.0);

                settings_card(ui, pal, tr.set_sec_scanner, |ui| {
                    ui.label(RichText::new(format!("{}:", tr.set_backend)).strong());
                    ui.horizontal_wrapped(|ui| {
                        // Nur die Backends anbieten, die es auf diesem System gibt.
                        let auto_label = if cfg!(target_os = "linux") {
                            "Auto (linux-posix-statx)"
                        } else if cfg!(target_os = "macos") {
                            "Auto (macos-posix)"
                        } else if cfg!(windows) {
                            "Auto (Windows / NTFS-MFT)"
                        } else {
                            "Auto (portable-std)"
                        };
                        let mut options = vec![(BackendKind::Auto, auto_label)];
                        if cfg!(target_os = "linux") {
                            options.push((BackendKind::LinuxPosix, "linux-posix-statx"));
                            options.push((BackendKind::LinuxIoUring, "linux-io-uring-statx"));
                        }
                        #[cfg(windows)]
                        {
                            options.push((BackendKind::WindowsDirectory, "windows-nt-directory"));
                            options.push((BackendKind::WindowsFind, "windows-findfirstfileex"));
                        }
                        options.push((BackendKind::Portable, "portable-std"));
                        for (kind, label) in options {
                            if ui
                                .radio_value(&mut self.settings.backend, kind, label)
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });

                    if cfg!(target_os = "linux") {
                        ui.label(
                            RichText::new(format!(
                                "{}: {}",
                                tr.set_iouring_avail,
                                if self.iouring_supported { "OK" } else { "Nein" }
                            ))
                            .size(12.0)
                            .color(if self.iouring_supported {
                                pal.success
                            } else {
                                pal.text_muted
                            }),
                        );
                    }

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}:", tr.set_threads)).strong());
                        let mut t = self.settings.threads;
                        let lbl = if t == 0 {
                            tr.set_threads_auto.to_string()
                        } else {
                            format!("{t}")
                        };
                        if ui
                            .add(egui::Slider::new(&mut t, 0..=dirsize_scanner::max_threads().min(64)).text(lbl))
                            .changed()
                        {
                            self.settings.threads = t;
                            changed = true;
                        }
                    });

                    ui.add_space(4.0);
                    if ui
                        .button(format!(
                            "{} ({}) …",
                            tr.excludes_open,
                            self.settings.scan_excludes.len()
                        ))
                        .clicked()
                    {
                        open_excludes = true;
                    }

                    ui.add_space(4.0);
                    if ui
                        .checkbox(&mut self.settings.one_file_system, tr.set_one_fs)
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(&mut self.settings.skip_pseudo_fs, tr.set_skip_pseudo)
                        .changed()
                    {
                        changed = true;
                    }
                });

                ui.add_space(10.0);

                settings_card(ui, pal, tr.set_sec_start, |ui| {
                    ui.label(RichText::new(tr.set_default_sort).strong());
                    let before = self.settings.default_sort;
                    ui.horizontal_wrapped(|ui| {
                        for (val, lbl) in [
                            (DefaultSort::Size, tr.sort_size),
                            (DefaultSort::Name, tr.sort_name),
                            (DefaultSort::Modified, tr.sort_modified),
                        ] {
                            ui.radio_value(&mut self.settings.default_sort, val, lbl);
                        }
                    });
                    if self.settings.default_sort != before {
                        sort_changed = true;
                        changed = true;
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr.set_start_view).strong());
                    ui.horizontal_wrapped(|ui| {
                        for (val, lbl) in [
                            (StartView::Folders, tr.tab_details),
                            (StartView::Ring,"Ring"),
                            (StartView::TopFiles, tr.tab_top_files),
                            (StartView::FileTypes, tr.tab_extensions),
                            (StartView::Cleanup, tr.tab_cleanup),
                        ] {
                            if ui
                                .radio_value(&mut self.settings.start_view, val, lbl)
                                .changed()
                            {
                                changed = true;
                            }
                        }
                    });
                    if self.settings.start_split && self.settings.start_view != StartView::Folders {
                        ui.label(
                            RichText::new(tr.set_start_view_split_note)
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                    }
                    ui.add_space(4.0);
                    if ui
                        .checkbox(&mut self.settings.start_split, tr.set_start_split)
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(&mut self.settings.show_quick_access, tr.set_show_quick_access)
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .checkbox(&mut self.settings.live_refresh, tr.set_live_refresh)
                        .changed()
                    {
                        changed = true;
                    }
                    if self.update_kind.checks_for_updates()
                        && ui
                            .checkbox(&mut self.settings.update_check, tr.set_update_check)
                            .on_hover_text(tr.set_update_check_tip)
                            .changed()
                    {
                        changed = true;
                        if self.settings.update_check {
                            // Sofort einmal prüfen statt erst beim nächsten Start.
                            self.settings.update_last_check = 0;
                            self.init_updates();
                        } else if matches!(
                            self.update,
                            updater::UpdateState::Checking(_) | updater::UpdateState::Available(_)
                        ) {
                            self.update = updater::UpdateState::Idle;
                        }
                    }
                });

                ui.add_space(10.0);
                if self.show_cleanup_settings_card(ui) {
                    changed = true;
                }
                ui.add_space(10.0);

                let fm = self
                    .fm_status
                    .get_or_insert_with(fm_integration::status)
                    .clone();
                let mut fm_action: Option<bool> = None;
                settings_card(ui, pal, tr.set_sec_fm, |ui| {
                    if !fm.supported {
                        ui.label(RichText::new(tr.set_fm_unsupported).color(pal.text_muted));
                        return;
                    }
                    let mut on = fm.installed;
                    if ui.checkbox(&mut on, tr.set_fm_enable).changed() {
                        fm_action = Some(on);
                    }
                    ui.label(RichText::new(tr.set_fm_hint).size(11.5).color(pal.text_muted));
                    if fm_integration::is_packaged() {
                        ui.label(
                            RichText::new(tr.set_fm_store_hint)
                                .size(11.5)
                                .color(pal.text_muted),
                        );
                    }
                    let current = fm_integration::current_gui_exe();
                    if let (true, Some(reg), Some(cur)) =
                        (fm.installed, fm.registered_exe.as_ref(), current.as_ref())
                    {
                        if reg != cur {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(tr.set_fm_stale).color(pal.danger));
                                ui.monospace(reg.display().to_string());
                                if ui.button(tr.set_fm_update).clicked() {
                                    fm_action = Some(true);
                                }
                            });
                        }
                    }
                });
                if let Some(enable) = fm_action {
                    match fm_integration::set_enabled(enable, tr.fm_menu_label) {
                        Ok(fm_integration::Applied::Done) => {
                            let msg = if enable { tr.toast_fm_on } else { tr.toast_fm_off };
                            self.status_toast = Some((msg.into(), false));
                        }
                        Ok(fm_integration::Applied::RegFile(path)) => {
                            let _ = crate::platform::open_in_file_manager(&path);
                            self.status_toast = Some((
                                format!("{} {}", tr.toast_fm_regfile, path.display()),
                                false,
                            ));
                        }
                        Err(e) => self.status_toast = Some((e, true)),
                    }
                    self.fm_status = Some(fm_integration::status());
                }

                ui.add_space(10.0);

                settings_card(ui, pal, tr.set_sec_config, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .checkbox(
                                &mut self.settings.audit_log_enabled,
                                tr.set_audit_log_enabled,
                            )
                            .changed()
                        {
                            ActionLog::set_persistent(self.settings.audit_log_enabled);
                            self.invalidate_link_history();
                            changed = true;
                        }
                        if confirm_log_clear(ui, self.settings.lang, pal)
                        {
                            match ActionLog::clear() {
                                Ok(()) => {
                                    self.log_entries.clear();
                                    self.invalidate_link_history();
                                    self.log_dirty = false;
                                    self.status_toast =
                                        Some((tr.toast_log_cleared.into(), false));
                                }
                                Err(e) => {
                                    self.status_toast = Some((e, true));
                                }
                            }
                        }
                    });
                    ui.add_space(6.0);
                    if let Some(p) = AppSettings::config_path() {
                        ui.label(
                            RichText::new(format!("{}: {}", tr.set_config_path, p.display()))
                                .monospace()
                                .size(11.5)
                                .color(pal.text_secondary),
                        );
                    }
                    ui.add_space(6.0);
                    if ui.button(tr.set_reset).clicked() {
                        self.settings = AppSettings::default();
                        sort_changed = true;
                        ActionLog::set_persistent(self.settings.audit_log_enabled);
                        self.invalidate_link_history();
                        let _ = self
                            .vm
                            .dispatch(Command::SetSizeMode(self.settings.percent_mode));
                        changed = true;
                    }
                });
                ui.add_space(10.0);
                let is_de = self.settings.lang == Lang::De;
                settings_card(ui, pal, if is_de { "Über & Unterstützen" } else { "About & support" }, |ui| {
                    ui.label(format!("k-dirsize v{} - MIT OR Apache-2.0", env!("CARGO_PKG_VERSION")));
                    ui.add_space(4.0);
                    ui.label(if is_de {
                        "k-dirsize ist kostenlos und Open Source. Wenn es dir Zeit oder Speicherplatz spart, freue ich mich über einen Kaffee:"
                    } else {
                        "k-dirsize is free and open source. If it saves you time or disk space, a coffee is much appreciated:"
                    });
                    ui.horizontal(|ui| {
                        for (text, url, strong) in [
                            (dirsize_core::KO_FI_URL, dirsize_core::KO_FI_URL, true),
                            (dirsize_core::REPO_URL, dirsize_core::REPO_URL, false),
                        ] {
                            let rt = RichText::new(text);
                            if ui
                                .link(if strong { rt.strong() } else { rt })
                                .on_hover_text(url)
                                .clicked()
                            {
                                if let Err(e) = platform::open_url(url) {
                                    self.status_toast = Some((e, true));
                                }
                            }
                        }
                    });
                });
            });

        if was_tree != self.settings.size_tree {
            if let Some(id) = self.vm.selected() {
                if !self.settings.size_tree && id != self.nav_dir {
                    if let Some(parent) = self
                        .vm
                        .store()
                        .and_then(|s| s.get(id))
                        .map(|n| n.parent)
                        .filter(|p| p.is_some())
                    {
                        self.nav_dir = parent;
                        self.nav_dir_path = self.vm.store().map(|s| s.full_path(parent));
                    }
                }
                let _ = self.vm.dispatch(Command::RevealNode(id));
                self.select_single(id);
                self.center_selected = true;
            }
        }
        if sort_changed {
            self.apply_default_sort();
        }
        if open_excludes {
            self.open_excludes_page();
        }
        if changed {
            self.save_settings();
            self.status_toast = Some((
                self.settings.lang.strings().toast_settings_saved.into(),
                false,
            ));
        }
    }
}

pub(super) fn settings_card(
    ui: &mut egui::Ui,
    pal: Palette,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::NONE
        .fill(pal.bg_panel)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(14.0).color(pal.accent));
            ui.add_space(6.0);
            add_contents(ui);
        });
}

fn confirm_log_clear(ui: &mut egui::Ui, lang: Lang, pal: theme::Palette) -> bool {
    let mut confirmed = false;
    ui.menu_button(RichText::new(lang.strings().log_clear).color(pal.danger),|ui|{
        ui.set_max_width(360.);
        ui.label(lang.text("Auch Aufräumverlauf, Hardlink-Referenzen, erkannte Abweichungen und Rückgängig-Einträge werden gelöscht.",
            "This also clears cleanup history, hard-link references, detected changes and undo history."));
        ui.label(lang.text("Schreibschutz bleibt aktiv. Ohne gespeicherte Rechte kann DirectorySize ihn nicht mehr aufheben.",
            "Write protection stays active. Without the saved permissions DirectorySize can no longer remove it."));
        if ui.button(lang.text("Protokoll endgültig löschen","Permanently clear log")).clicked(){
            confirmed=true;
            ui.close();
        }
    });
    confirmed
}
