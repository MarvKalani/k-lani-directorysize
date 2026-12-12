use super::*;

impl DirectorySizeApp {
    pub(super) fn show_permanent_delete_modal(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_perm_delete else {
            return;
        };
        let pal = self.palette;
        let tr = self.settings.lang.strings();
        let headline = dirsize_core::sanitize_terminal_text(&pending.headline);
        let warnings = &pending.warnings;
        let mut do_confirm = false;
        let mut do_cancel = ctx.input(|i| i.key_pressed(Key::Escape));
        egui::Modal::new(egui::Id::unique("confirm-permanent-delete")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(200., 600.));
            ui.heading(tr.modal_perm_title);
            ui.label(
                RichText::new(format!("{headline} {}", tr.modal_perm_warning))
                    .color(pal.danger)
                    .strong(),
            );
            ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.43)
                .show(ui, |ui| {
                    for p in &pending.paths {
                        ui.label(
                            RichText::new(
                                dirsize_core::sanitize_terminal_text(&p.to_string_lossy())
                                    .to_string(),
                            )
                            .monospace()
                            .size(12.)
                            .color(pal.text_secondary),
                        );
                    }
                    if !warnings.is_empty() {
                        ui.add_space(8.0);
                        for w in warnings {
                            ui.label(RichText::new(w.as_str()).color(pal.danger).size(12.0));
                        }
                    }
                });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button(tr.modal_cancel).clicked() {
                    do_cancel = true;
                }
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(tr.modal_confirm_delete)
                                .color(Color32::WHITE)
                                .strong(),
                        )
                        .fill(pal.danger),
                    )
                    .clicked()
                {
                    do_confirm = true;
                }
            });
        });

        if do_cancel {
            self.pending_perm_delete = None;
        } else if do_confirm {
            self.confirm_permanent_delete();
        }
    }

    pub(super) fn show_scan_errors_modal(&mut self, ctx: &egui::Context) {
        if !self.show_errors_modal {
            return;
        }
        let Some(scan) = &self.last_scan else {
            self.show_errors_modal = false;
            return;
        };
        let pal = self.palette;
        let is_de = self.settings.lang == Lang::De;
        let title = if is_de {
            format!("Übersprungene Pfade / Zugriffsfehler ({})", scan.errors)
        } else {
            format!("Skipped paths / access errors ({})", scan.errors)
        };
        let mut open = self.show_errors_modal;
        let tr_x = self.settings.lang.strings();
        let mut go_excludes = false;
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([640.0, 340.0])
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(if is_de {
                        "Diese Pfade konnten beim Scannen nicht gelesen werden (meist fehlende Leserechte wie root-Ordner / lost+found):"
                    } else {
                        "These paths could not be read during scanning (usually missing permissions such as root-owned directories / lost+found):"
                    })
                    .size(12.0)
                    .color(pal.text_secondary),
                );
                if scan.denied_dirs.iter().any(|d| d.protected)
                    && ui.button(tr_x.excludes_from_errors).clicked()
                {
                    go_excludes = true;
                }
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    for err in &scan.error_samples {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(err.path.display().to_string())
                                    .monospace()
                                    .size(11.5)
                                    .color(pal.text_primary),
                            );
                            ui.label(
                                RichText::new(format!("-> {}", err.reason))
                                    .size(11.5)
                                    .color(pal.danger),
                            );
                        });
                    }
                });
            });
        self.show_errors_modal = open;
        if go_excludes {
            self.show_errors_modal = false;
            self.open_excludes_page();
        }
    }

    /// Dekodiert Bilder für die Vorschau (verkleinert auf max. 2048 px, Dateien bis 64 MB).
    pub(super) fn preview_texture(
        &mut self,
        ctx: &egui::Context,
        path: &std::path::Path,
        size: u64,
    ) -> Option<Result<(egui::TextureHandle, [u32; 2]), String>> {
        const IMAGE_EXTS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico"];
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if !IMAGE_EXTS.contains(&ext.as_str()) {
            return None;
        }
        if self.preview_image.as_ref().map(|(p, _)| p.as_path()) != Some(path) {
            let loaded = (|| -> Result<(egui::TextureHandle, [u32; 2]), String> {
                if size > 64 * 1024 * 1024 {
                    return Err("> 64 MB".into());
                }
                let img = image::ImageReader::open(path)
                    .map_err(|e| e.to_string())?
                    .with_guessed_format()
                    .map_err(|e| e.to_string())?
                    .decode()
                    .map_err(|e| e.to_string())?;
                let orig = [img.width(), img.height()];
                let img = if img.width() > 2048 || img.height() > 2048 {
                    img.thumbnail(2048, 2048)
                } else {
                    img
                };
                let rgba = img.to_rgba8();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [rgba.width() as usize, rgba.height() as usize],
                    rgba.as_raw(),
                );
                let tex = ctx.load_texture(
                    format!("preview:{}", path.display()),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                Ok((tex, orig))
            })();
            self.preview_image = Some((path.to_path_buf(), loaded));
        }
        self.preview_image.as_ref().map(|(_, r)| r.clone())
    }

    pub(super) fn show_preview_modal(&mut self, ctx: &egui::Context) {
        let Some((prev, parent_dir)) = self.preview_modal.clone() else {
            self.preview_image = None;
            return;
        };
        let image = self.preview_texture(ctx, &prev.path, prev.file_size);
        let pal = self.palette;
        let lang = self.settings.lang;
        let unit_style = self.settings.size_unit_style;
        let is_de = lang == Lang::De;
        let is_text = matches!(prev.kind, FilePreviewKind::Text { .. });

        let file_name = prev
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Datei");
        let title = format!(
            "{}: {file_name} ({})",
            if is_de { "Vorschau" } else { "Preview" },
            format_size_locale(prev.file_size, unit_style, lang),
        );

        let mut open = true;
        let mut open_external = false;
        let mut open_in_editor = false;
        let mut toggle_ln = ctx.input(|i| i.key_pressed(Key::F2));
        let show_line_numbers = self.settings.editor_line_numbers;
        // Feste Fenster-ID: Größe und Lage bleiben über Dateien hinweg erhalten, statt bei jedem
        // Titel neu zu starten. Startgröße richtet sich nach dem Fenster (bisher fix 740×480).
        let screen = ctx.content_rect();
        let size = Vec2::new(
            (screen.width() * 0.8).clamp(480.0, 1400.0),
            (screen.height() * 0.8).clamp(320.0, 1000.0),
        );
        egui::Window::new(title)
            .id(egui::Id::unique("file_preview_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .constrain(true)
            .default_rect(Rect::from_center_size(screen.center(), size))
            .min_size([360.0, 220.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if is_text {
                        if icon_only_button(
                            ui,
                            Icon::Edit,
                            pal.accent,
                            pal,
                            true,
                            if is_de {
                                "Bearbeiten (F4)"
                            } else {
                                "Edit (F4)"
                            },
                        )
                        .clicked()
                        {
                            open_in_editor = true;
                        }
                        let ln_tip = match (is_de, show_line_numbers) {
                            (true, true) => "Zeilennummern: an (F2)",
                            (true, false) => "Zeilennummern: aus (F2)",
                            (false, true) => "Line numbers: on (F2)",
                            (false, false) => "Line numbers: off (F2)",
                        };
                        if icon_toggle_button(ui, Icon::LineNumbers, show_line_numbers, pal, ln_tip)
                            .clicked()
                        {
                            toggle_ln = true;
                        }
                    }
                    if icon_only_button(
                        ui,
                        Icon::OpenExternal,
                        pal.text_primary,
                        pal,
                        true,
                        if is_de {
                            "Mit Standard-App öffnen"
                        } else {
                            "Open with default app"
                        },
                    )
                    .clicked()
                    {
                        open_external = true;
                    }
                    ui.add_space(6.0);
                    // Gekürzt statt umbrochen: ein langer Pfad darf das Fenster nicht verbreitern.
                    ui.add(
                        egui::Label::new(
                            RichText::new(prev.path.display().to_string())
                                .monospace()
                                .size(11.0)
                                .color(pal.text_muted),
                        )
                        .truncate(),
                    );
                });
                ui.separator();

                ScrollArea::both()
                    .id_salt("file_preview_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| match &prev.kind {
                        FilePreviewKind::Text { lines, truncated } => {
                            for (i, line) in lines.iter().enumerate() {
                                let display = if show_line_numbers {
                                    format!("{:>4} | {line}", i + 1)
                                } else {
                                    line.clone()
                                };
                                ui.label(
                                    RichText::new(display)
                                        .monospace()
                                        .size(12.0)
                                        .color(pal.text_primary),
                                );
                            }
                            if *truncated {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(if is_de {
                                        "… Vorschau auf die ersten 64 KiB begrenzt."
                                    } else {
                                        "… Preview truncated to first 64 KiB."
                                    })
                                    .size(11.5)
                                    .color(pal.accent),
                                );
                            }
                        }
                        FilePreviewKind::ZipArchive {
                            entries,
                            total_entries,
                            total_uncompressed,
                            total_compressed,
                            truncated,
                        } => {
                            ui.label(
                                RichText::new(format!(
                                    "ZIP: {} {}  •  {} {} -> {} {}",
                                    format_int_locale(*total_entries as u64, lang),
                                    if is_de { "Einträge" } else { "entries" },
                                    format_size_locale(*total_uncompressed, unit_style, lang),
                                    if is_de { "unkompr." } else { "uncomp." },
                                    format_size_locale(*total_compressed, unit_style, lang),
                                    if is_de { "kompr." } else { "comp." },
                                ))
                                .strong()
                                .size(12.0)
                                .color(pal.accent),
                            );
                            ui.add_space(4.0);
                            for e in entries {
                                let icon = if e.is_dir { "[DIR]" } else { "     " };
                                ui.label(
                                    RichText::new(format!(
                                        "{:>10}  {:>10}  {icon} {}",
                                        format_size_locale(e.uncompressed_size, unit_style, lang),
                                        format_size_locale(e.compressed_size, unit_style, lang),
                                        e.name
                                    ))
                                    .monospace()
                                    .size(12.0)
                                    .color(if e.is_dir {
                                        pal.accent
                                    } else {
                                        pal.text_primary
                                    }),
                                );
                            }
                            if *truncated {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        "… ({} / {} angezeigt)",
                                        entries.len(),
                                        total_entries
                                    ))
                                    .size(11.5)
                                    .color(pal.text_muted),
                                );
                            }
                        }
                        FilePreviewKind::Binary { .. } if matches!(image, Some(Ok(_))) => {
                            if let Some(Ok((tex, [w, h]))) = &image {
                                ui.label(
                                    RichText::new(format!("{w} × {h} px"))
                                        .size(11.5)
                                        .color(pal.text_muted),
                                );
                                ui.add(
                                    egui::Image::new(tex)
                                        .max_size(ui.available_size().max(Vec2::splat(64.0)))
                                        .maintain_aspect_ratio(true),
                                );
                            }
                        }
                        FilePreviewKind::Binary {
                            file_type,
                            hex_lines,
                        } => {
                            if let Some(Err(e)) = &image {
                                ui.label(RichText::new(e).color(pal.danger));
                            }
                            ui.label(
                                RichText::new(format!(
                                    "{}: {file_type}",
                                    if is_de {
                                        "Erkannter Dateityp"
                                    } else {
                                        "Detected file type"
                                    }
                                ))
                                .strong()
                                .size(12.5)
                                .color(pal.accent),
                            );
                            ui.add_space(4.0);
                            for h in hex_lines {
                                ui.label(
                                    RichText::new(h)
                                        .monospace()
                                        .size(11.5)
                                        .color(pal.text_secondary),
                                );
                            }
                        }
                    });
            });

        if toggle_ln {
            self.settings.editor_line_numbers = !self.settings.editor_line_numbers;
            self.save_settings();
        }
        if open_in_editor {
            self.open_editor_path(prev.path, parent_dir);
            return;
        }
        if open_external {
            if let Err(e) = open_path_externally(&prev.path) {
                self.status_toast = Some((e, true));
            }
        }
        if !open {
            self.preview_modal = None;
        }
    }

    pub(super) fn show_prompt_modal(&mut self, ctx: &egui::Context) {
        if self.prompt_modal.is_none() {
            return;
        }
        let is_de = self.settings.lang == Lang::De;
        let mut submit = false;
        let mut cancel = false;

        {
            let pm = self.prompt_modal.as_mut().unwrap();
            egui::Window::new(&pm.title)
                .id(egui::Id::unique("gui_mc_prompt_modal"))
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(&pm.label);
                    let resp = ui.add(TextEdit::singleline(&mut pm.input).desired_width(380.0));
                    // Beim Öffnen direkt tippen können (vorher musste man erst ins Feld klicken)
                    let focus_id = egui::Id::unique("gui_mc_prompt_focus_done");
                    if !ui
                        .ctx()
                        .data(|d| d.get_temp::<bool>(focus_id))
                        .unwrap_or(false)
                    {
                        resp.request_focus();
                        ui.ctx().data_mut(|d| d.insert_temp(focus_id, true));
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    if ui.input(|i| i.key_pressed(Key::Escape)) {
                        cancel = true;
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("OK").clicked() {
                            submit = true;
                        }
                        if ui
                            .button(if is_de { "Abbrechen" } else { "Cancel" })
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });
        }

        if cancel || submit {
            ctx.data_mut(|d| d.insert_temp(egui::Id::unique("gui_mc_prompt_focus_done"), false));
        }
        if cancel {
            self.prompt_modal = None;
            return;
        }
        if !submit {
            return;
        }
        let pm = self.prompt_modal.take().unwrap();
        let raw = pm.input.trim().to_string();
        if raw.is_empty() {
            return;
        }

        match pm.kind {
            GuiPromptKind::Mkdir {
                parent_dir,
                parent_id,
            } => {
                let new_dir = if std::path::Path::new(&raw).is_absolute() {
                    PathBuf::from(&raw)
                } else {
                    parent_dir.join(&raw)
                };
                let existed = new_dir.exists();
                match std::fs::create_dir_all(&new_dir) {
                    Ok(()) => {
                        if !existed {
                            let _ = ActionLog::append(&ActionLogEntry::now(
                                ActionKind::Mkdir,
                                0,
                                1,
                                new_dir.clone(),
                                None,
                            ));
                            self.log_dirty = true;
                        }
                        if let Some(pid) = parent_id {
                            let _ = self
                                .vm
                                .start_refresh_subtree_async(pid, self.scan_options());
                        }
                        self.refresh_secondary_if_open();
                        self.status_toast = Some((
                            format!(
                                "{}: {}",
                                if is_de {
                                    "Ordner angelegt"
                                } else {
                                    "Folder created"
                                },
                                new_dir.display()
                            ),
                            false,
                        ));
                    }
                    Err(e) => self.status_toast = Some((format!("Mkdir: {e}"), true)),
                }
            }
            GuiPromptKind::Rename { src, parent_id } => match rename_entry(&src, &raw) {
                Ok(dst) => {
                    let _ = ActionLog::append(&ActionLogEntry::now(
                        ActionKind::Rename,
                        0,
                        1,
                        src.clone(),
                        Some(dst.clone()),
                    ));
                    self.log_dirty = true;
                    if let Some(pid) = parent_id {
                        let _ = self
                            .vm
                            .start_refresh_subtree_async(pid, self.scan_options());
                    }
                    self.refresh_secondary_if_open();
                    self.status_toast = Some((format!("-> {}", dst.display()), false));
                }
                Err(e) => self.status_toast = Some((e, true)),
            },
            GuiPromptKind::NewFile {
                parent_dir,
                parent_id,
            } => {
                let target = if std::path::Path::new(&raw).is_absolute() {
                    PathBuf::from(&raw)
                } else {
                    parent_dir.join(&raw)
                };
                if !target.exists() {
                    if let Err(e) = std::fs::File::create_new(&target) {
                        self.status_toast = Some((format!("{e}"), true));
                        return;
                    }
                }
                if let Some(pid) = parent_id {
                    let _ = self
                        .vm
                        .start_refresh_subtree_async(pid, self.scan_options());
                }
                self.refresh_secondary_if_open();
                self.open_editor_path(target, parent_id);
            }
            GuiPromptKind::PatternSelect(select_on, true) => {
                let mut cnt = 0usize;
                if let Some(sp) = self.secondary_pane.as_mut() {
                    let rows = sp.vm.children_rows(sp.nav_dir);
                    if let Some(store) = sp.vm.store() {
                        for r in rows.iter().filter(|r| r.id != NodeId::ROOT) {
                            if wildcard_match(&raw, &store.name_lossy(r.id)) {
                                let changed = if select_on {
                                    sp.marked.insert(r.id)
                                } else {
                                    sp.marked.remove(&r.id)
                                };
                                cnt += changed as usize;
                            }
                        }
                    }
                }
                self.status_toast = Some((
                    match (select_on, is_de) {
                        (true, true) => format!("Muster „{raw}“: {cnt} markiert (rechts)."),
                        (false, true) => format!("Muster „{raw}“: {cnt} abgewählt (rechts)."),
                        (true, false) => format!("Pattern \"{raw}\": {cnt} selected (right pane)."),
                        (false, false) => {
                            format!("Pattern \"{raw}\": {cnt} deselected (right pane).")
                        }
                    },
                    false,
                ));
            }
            GuiPromptKind::PatternSelect(select_on, false) => {
                let rows = self.details_rows();
                let mut cnt = 0usize;
                if let Some(store) = self.vm.store() {
                    for r in rows.iter() {
                        if r.id == NodeId::ROOT {
                            continue;
                        }
                        if wildcard_match(&raw, &store.name_lossy(r.id)) {
                            if select_on {
                                if self.multi_selected.insert(r.id) {
                                    cnt += 1;
                                }
                            } else if self.multi_selected.remove(&r.id) {
                                cnt += 1;
                            }
                        }
                    }
                }
                self.status_toast = Some((
                    match (select_on, is_de) {
                        (true, true) => format!("Muster „{raw}“: {cnt} markiert."),
                        (false, true) => format!("Muster „{raw}“: {cnt} abgewählt."),
                        (true, false) => format!("Pattern \"{raw}\": {cnt} selected."),
                        (false, false) => format!("Pattern \"{raw}\": {cnt} deselected."),
                    },
                    false,
                ));
            }
            GuiPromptKind::Chmod(p) => match apply_chmod(&p, &raw) {
                Ok((m, rwx)) => {
                    self.status_toast =
                        Some((format!("chmod {m:04o} ({rwx}): {}", p.display()), false));
                }
                Err(e) => self.status_toast = Some((e, true)),
            },
            GuiPromptKind::ExtractArchive(arc) => {
                let dst = {
                    let p = PathBuf::from(&raw);
                    if p.is_absolute() {
                        p
                    } else {
                        arc.parent().map(|par| par.join(&p)).unwrap_or(p)
                    }
                };
                match platform::require_destination_access(&dst)
                    .and_then(|_| extract_archive(&arc, &dst))
                {
                    Ok(()) => {
                        if let Some(parent) = dst.parent() {
                            self.select_after_extract = Some(dst.clone());
                            self.refresh_main_for_paths(&[parent.to_path_buf()]);
                        }
                        self.refresh_secondary_if_open();
                        if let Some(sp) = self
                            .secondary_pane
                            .as_mut()
                            .filter(|sp| dst.parent() == Some(sp.current_dir_path().as_path()))
                        {
                            sp.selected = sp.vm.store().and_then(|s| s.find_node_by_path(&dst));
                            sp.marked.clear();
                            sp.scroll_to_sel = true;
                        }
                        self.status_toast = Some((format!("-> {}", dst.display()), false));
                    }
                    Err(e) => self.status_toast = Some((e, true)),
                }
            }
            GuiPromptKind::CreateArchive {
                base_dir,
                rel_names,
            } => {
                let dst = if std::path::Path::new(&raw).is_absolute() {
                    PathBuf::from(&raw)
                } else {
                    base_dir.join(&raw)
                };
                match platform::require_destination_access(&dst)
                    .and_then(|_| create_archive(&base_dir, &rel_names, &dst))
                {
                    Ok(()) => {
                        if let Some(par) = dst.parent() {
                            self.refresh_main_for_paths(&[par.to_path_buf()]);
                        }
                        self.refresh_secondary_if_open();
                        self.status_toast = Some((format!("-> {}", dst.display()), false));
                    }
                    Err(e) => self.status_toast = Some((e, true)),
                }
            }
        }
    }

    pub(super) fn show_search_modal(&mut self, ctx: &egui::Context) {
        if self.search_modal.is_none() {
            return;
        }
        let pal = self.palette;
        let lang = self.settings.lang;
        let is_de = lang == Lang::De;
        let unit_style = self.settings.size_unit_style;
        let mut open = true;
        let mut jump_to: Option<NodeId> = None;
        let mut send = false;

        {
            let sm = self.search_modal.as_mut().unwrap();
            egui::Window::new(if is_de {
                "RAM-Baumsuche (Name oder Muster wie *.log)"
            } else {
                "RAM Tree Search (name or pattern e.g. *.log)"
            })
            .id(egui::Id::unique("gui_ram_search_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([720.0, 440.0])
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        TextEdit::singleline(&mut sm.query)
                            .desired_width(360.0)
                            .hint_text(if is_de {
                                "Suchbegriff oder *.ext..."
                            } else {
                                "Search or *.ext..."
                            }),
                    );
                    if sm.query.is_empty() && sm.results.is_empty() && !resp.has_focus() {
                        resp.request_focus();
                    }
                    if resp.changed() {
                        let store = if sm.right {
                            self.secondary_pane.as_ref().and_then(|p| p.vm.store())
                        } else {
                            self.vm.store()
                        };
                        sm.results = store
                            .map(|store| {
                                search_store(store, &sm.query, usize::MAX)
                                    .into_iter()
                                    .filter_map(|id| {
                                        let sz = store.get(id)?.allocated_size;
                                        Some((id, sz, store.full_path(id)))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                    }
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            sm.results.len(),
                            if is_de { "Treffer" } else { "hits" }
                        ))
                        .size(12.0)
                        .color(pal.text_secondary),
                    );
                });
                if self.dual_pane
                    && !sm.results.is_empty()
                    && ui
                        .button(lang.text(
                            "Alle Treffer im aktiven Panel zeigen",
                            "Show all hits in active pane",
                        ))
                        .clicked()
                {
                    send = true;
                }
                ui.separator();
                ScrollArea::vertical()
                    .id_salt("gui_search_results_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, 23., sm.results.len(), |ui, range| {
                        for (nid, sz, p) in &sm.results[range] {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{:>10}",
                                        format_size_locale(*sz, unit_style, lang)
                                    ))
                                    .monospace()
                                    .size(11.5)
                                    .color(pal.accent),
                                );
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(p.to_string_lossy().as_ref())
                                                .size(12.0)
                                                .color(pal.text_primary),
                                        )
                                        .frame(false)
                                        .truncate(),
                                    )
                                    .on_hover_text(p.display().to_string())
                                    .clicked()
                                {
                                    jump_to = Some(*nid);
                                }
                            });
                        }
                    });
            });
        }

        if send {
            let sm = self.search_modal.take().unwrap();
            let right = sm.right;
            self.panels[usize::from(right)] = ui_transfer::SearchPanel::from_search(sm);
            self.right_active = right;
            return;
        }
        if let Some(nid) = jump_to {
            if self.search_modal.as_ref().is_some_and(|s| s.right) {
                if let Some(sp) = self.secondary_pane.as_mut() {
                    if let Some(node) = sp.vm.store().and_then(|s| s.get(nid)) {
                        let dir = if node.is_dir() { nid } else { node.parent };
                        sp.enter_dir(dir, false);
                        sp.selected = Some(nid);
                        sp.scroll_to_sel = true;
                    }
                }
                self.search_modal = None;
                return;
            }
            if let Some(store) = self.vm.store() {
                if let Some(n) = store.get(nid) {
                    let target_dir = if n.is_dir() { nid } else { n.parent };
                    if target_dir.is_some() {
                        self.navigate_to_dir(target_dir, true);
                    }
                }
            }
            self.select_single(nid);
            self.main_view = MainView::Details;
            self.search_modal = None;
            return;
        }
        if !open || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.search_modal = None;
        }
    }

    pub(super) fn show_bookmarks_modal(&mut self, ctx: &egui::Context) {
        if !self.show_bookmarks_modal {
            return;
        }
        let pal = self.palette;
        let is_de = self.settings.lang == Lang::De;
        let mut open = self.show_bookmarks_modal;
        let mut open_path: Option<PathBuf> = None;
        let mut open_in_split: Option<PathBuf> = None;
        let mut remove_idx: Option<usize> = None;
        let mut add_current = false;

        egui::Window::new(if is_de {
            "Ordner-Lesezeichen"
        } else {
            "Folder Bookmarks"
        })
        .id(egui::Id::unique("gui_bookmarks_modal"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([600.0, 340.0])
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            if ui
                .button(if is_de {
                    "+ Aktuellen Ordner als Lesezeichen speichern"
                } else {
                    "+ Bookmark current folder"
                })
                .clicked()
            {
                add_current = true;
            }
            ui.separator();
            if self.settings.bookmarks.is_empty() {
                ui.label(
                    RichText::new(if is_de {
                        "Noch keine Lesezeichen vorhanden."
                    } else {
                        "No bookmarks yet."
                    })
                    .color(pal.text_muted),
                );
            } else {
                ScrollArea::vertical().show(ui, |ui| {
                    for (idx, bm) in self.settings.bookmarks.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui
                                .button(RichText::new(&bm.label).strong().color(pal.accent))
                                .clicked()
                            {
                                open_path = Some(bm.path.clone());
                            }
                            if self.dual_pane
                                && ui
                                    .small_button(if is_de { "In Split" } else { "To Split" })
                                    .clicked()
                            {
                                open_in_split = Some(bm.path.clone());
                            }
                            ui.label(
                                RichText::new(bm.path.display().to_string())
                                    .monospace()
                                    .size(11.5)
                                    .color(pal.text_secondary),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .small_button(RichText::new("×").color(pal.danger))
                                    .clicked()
                                {
                                    remove_idx = Some(idx);
                                }
                            });
                        });
                    }
                });
            }
        });

        if add_current {
            let cur = self.current_nav_dir_path();
            if cur.is_dir() && !self.settings.bookmarks.iter().any(|b| b.path == cur) {
                let lbl = MoveTarget::default_label_for(&cur);
                self.settings.bookmarks.push(MoveTarget::new(lbl, cur));
                self.save_settings();
            }
        }
        if let Some(rm) = remove_idx {
            self.settings.bookmarks.remove(rm);
            self.save_settings();
        }
        if let Some(p) = open_path {
            self.start_scan(p);
            open = false;
        }
        if let Some(p) = open_in_split {
            let opts = self.scan_options();
            match SecondaryPane::open(p, &opts, self.pane_setup()) {
                Ok(sp) => self.secondary_pane = Some(sp),
                Err(e) => self.status_toast = Some((e, true)),
            }
            open = false;
        }
        self.show_bookmarks_modal = open;
    }
}
