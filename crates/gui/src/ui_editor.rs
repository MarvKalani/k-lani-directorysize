use super::*;

pub(super) struct GuiEditorModal {
    pub(super) doc: EditorDoc,
    pub(super) parent_dir_id: Option<NodeId>,
    pub(super) find_query: String,
    pub(super) show_find: bool,
    pub(super) confirm_close: bool,
    pub(super) status_msg: Option<(String, bool)>,
    pub(super) internal_clipboard: String,
    pub(super) scroll_to_cursor: bool,
    pub(super) drag_active: bool,
    pub(super) layout: EditorLayoutCache,
}

/// Gecachtes Zeilen-Layout des GUI-Editors (wird nur bei Inhalts- oder Breitenänderung
/// neu berechnet – vorher wurde die längste Zeile in *jedem* Frame über das ganze Dokument gesucht).
#[derive(Default)]
pub(super) struct EditorLayoutCache {
    pub(super) revision: u64,
    pub(super) wrap_cols: usize,
    pub(super) line_count: usize,
    pub(super) valid: bool,
    pub(super) max_cols: usize,
    /// Nur bei Umbruch: visuelle Zeilen als `(logische Zeile, Start-Spalte)`.
    pub(super) vrows: Vec<(u32, u32)>,
    /// Nur bei Umbruch: erste visuelle Zeile je logischer Zeile.
    pub(super) first_vrow: Vec<u32>,
}

impl EditorLayoutCache {
    pub(super) fn update(&mut self, doc: &EditorDoc, wrap_cols: usize) {
        if self.valid
            && self.revision == doc.revision()
            && self.wrap_cols == wrap_cols
            && self.line_count == doc.lines.len()
        {
            return;
        }
        self.revision = doc.revision();
        self.wrap_cols = wrap_cols;
        self.line_count = doc.lines.len();
        self.valid = true;
        self.vrows.clear();
        self.first_vrow.clear();
        if wrap_cols == 0 {
            self.max_cols = doc
                .lines
                .iter()
                .map(|l| l.chars().count())
                .max()
                .unwrap_or(80);
            return;
        }
        self.max_cols = wrap_cols;
        self.first_vrow.reserve(doc.lines.len());
        for (i, line) in doc.lines.iter().enumerate() {
            self.first_vrow.push(self.vrows.len() as u32);
            if line.len() <= wrap_cols {
                // schneller Pfad: Byte-Länge ≥ Zeichen-Länge → passt sicher
                self.vrows.push((i as u32, 0));
            } else {
                for start in dirsize_core::editor::wrap_segments(line, wrap_cols) {
                    self.vrows.push((i as u32, start as u32));
                }
            }
        }
    }

    /// Visuelle Zeile, in der `(row, col)` liegt (nur bei Umbruch sinnvoll).
    pub(super) fn vrow_of(&self, row: usize, col: usize) -> usize {
        let Some(&first) = self.first_vrow.get(row) else {
            return 0;
        };
        let mut v = first as usize;
        while v + 1 < self.vrows.len()
            && self.vrows[v + 1].0 as usize == row
            && (self.vrows[v + 1].1 as usize) <= col
        {
            v += 1;
        }
        v
    }
}

impl DirectorySizeApp {
    pub(super) fn show_editor_modal(&mut self, ctx: &egui::Context) {
        if self.editor_modal.is_none() {
            return;
        }
        let pal = self.palette;
        let is_de = self.settings.lang == Lang::De;
        let mut close_now = false;
        let mut refresh_parent: Option<NodeId> = None;
        let mut saved_toast: Option<String> = None;
        let mut toggle_line_numbers = false;
        let show_line_numbers = self.settings.editor_line_numbers;
        let mut toggle_wrap = false;
        let word_wrap = self.settings.editor_word_wrap;

        {
            let ed = self.editor_modal.as_mut().unwrap();
            let file_name = ed
                .doc
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Datei");
            let dirty_tag = if ed.doc.dirty { " [*]" } else { "" };
            let title = format!("Notepad: {file_name}{dirty_tag}");

            let mut win_open = true;
            let mut find_has_focus = false;

            // Ohne Anker und mit fester Startgröße relativ zum Fenster: verschiebbar, und die
            // Größe bleibt, wie der Nutzer sie zieht.
            let screen = ctx.content_rect();
            let size = Vec2::new(
                (screen.width() * 0.8).clamp(480.0, 1400.0),
                (screen.height() * 0.85).clamp(320.0, 1100.0),
            );
            egui::Window::new(title)
                .id(egui::Id::unique("gui_notepad_editor_window"))
                .open(&mut win_open)
                .collapsible(false)
                .resizable(true)
                .constrain(true)
                .default_rect(Rect::from_center_size(screen.center(), size))
                .min_size([420.0, 260.0])
                .show(ctx, |ui| {
                    // Toolbar: Symbole, Beschriftung samt Kürzel im Tooltip.
                    ui.horizontal_wrapped(|ui| {
                        let save_tip = if is_de {
                            "Speichern (Strg+S)"
                        } else {
                            "Save (Ctrl+S)"
                        };
                        if icon_only_button(
                            ui,
                            Icon::Save,
                            pal.success,
                            pal,
                            ed.doc.dirty,
                            save_tip,
                        )
                        .clicked()
                        {
                            match ed.doc.save() {
                                Ok(()) => {
                                    let msg = if is_de {
                                        "Gespeichert."
                                    } else {
                                        "Saved."
                                    };
                                    ed.status_msg = Some((msg.to_string(), false));
                                    refresh_parent = ed.parent_dir_id;
                                    saved_toast = Some(format!(
                                        "{}: {}",
                                        msg,
                                        ed.doc.path.display()
                                    ));
                                }
                                Err(e) => {
                                    ed.status_msg = Some((e, true));
                                }
                            }
                        }
                        let undo_tip = if is_de {
                            "Rückgängig (Strg+Z)"
                        } else {
                            "Undo (Ctrl+Z)"
                        };
                        if icon_only_button(
                            ui,
                            Icon::Undo,
                            pal.text_primary,
                            pal,
                            ed.doc.can_undo(),
                            undo_tip,
                        )
                        .clicked()
                        {
                            ed.doc.undo();
                            ed.scroll_to_cursor = true;
                        }
                        let redo_tip = if is_de {
                            "Wiederholen (Strg+Y)"
                        } else {
                            "Redo (Ctrl+Y)"
                        };
                        if icon_only_button(
                            ui,
                            Icon::Redo,
                            pal.text_primary,
                            pal,
                            ed.doc.can_redo(),
                            redo_tip,
                        )
                        .clicked()
                        {
                            ed.doc.redo();
                            ed.scroll_to_cursor = true;
                        }
                        ui.separator();
                        let copy_tip = if is_de {
                            "Kopieren (Strg+C)"
                        } else {
                            "Copy (Ctrl+C)"
                        };
                        if icon_only_button(ui, Icon::Copy, pal.text_primary, pal, true, copy_tip)
                            .clicked()
                        {
                            let txt = ed.doc.copy_text();
                            ed.internal_clipboard = txt.clone();
                            ctx.copy_text(txt);
                            ed.status_msg = Some((
                                if is_de {
                                    "Kopiert.".into()
                                } else {
                                    "Copied.".into()
                                },
                                false,
                            ));
                        }
                        let paste_tip = if is_de {
                            "Einfügen (Strg+V für die System-Zwischenablage)"
                        } else {
                            "Paste (Ctrl+V for the system clipboard)"
                        };
                        if icon_only_button(
                            ui,
                            Icon::Paste,
                            pal.text_primary,
                            pal,
                            !ed.internal_clipboard.is_empty(),
                            paste_tip,
                        )
                        .clicked()
                        {
                            let clip = ed.internal_clipboard.clone();
                            ed.doc.insert_str(&clip);
                            ed.scroll_to_cursor = true;
                        }
                        let find_tip = if is_de {
                            "Suchen (Strg+F)"
                        } else {
                            "Find (Ctrl+F)"
                        };
                        if icon_toggle_button(ui, Icon::Search, ed.show_find, pal, find_tip)
                            .clicked()
                        {
                            ed.show_find = !ed.show_find;
                        }
                        ui.separator();
                        let ln_tip = match (is_de, show_line_numbers) {
                            (true, true) => "Zeilennummern: an",
                            (true, false) => "Zeilennummern: aus",
                            (false, true) => "Line numbers: on",
                            (false, false) => "Line numbers: off",
                        };
                        if icon_toggle_button(
                            ui,
                            Icon::LineNumbers,
                            show_line_numbers,
                            pal,
                            ln_tip,
                        )
                        .clicked()
                        {
                            toggle_line_numbers = true;
                        }
                        let wrap_tip = match (is_de, word_wrap) {
                            (true, true) => "Zeilenumbruch: an (Alt+Z)",
                            (true, false) => "Zeilenumbruch: aus (Alt+Z)",
                            (false, true) => "Word wrap: on (Alt+Z)",
                            (false, false) => "Word wrap: off (Alt+Z)",
                        };
                        if icon_toggle_button(ui, Icon::Wrap, word_wrap, pal, wrap_tip).clicked() {
                            toggle_wrap = true;
                        }

                        if ed.doc.is_multi_cursor() {
                            ui.separator();
                            let mc_lbl = if is_de {
                                format!(
                                    "MULTI-CURSOR: {} Zeilen (Esc beendet)",
                                    ed.doc.multi_cursor_count()
                                )
                            } else {
                                format!(
                                    "MULTI-CURSOR: {} lines (Esc to exit)",
                                    ed.doc.multi_cursor_count()
                                )
                            };
                            ui.label(
                                RichText::new(mc_lbl)
                                    .strong()
                                    .size(12.0)
                                    .color(Color32::from_rgb(250, 204, 21)),
                            );
                        }
                    });

                    // Optional Find Bar
                    if ed.show_find {
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            ui.label(if is_de { "Suchen:" } else { "Find:" });
                            let resp = ui.add(
                                TextEdit::singleline(&mut ed.find_query)
                                    .desired_width(240.0)
                                    .hint_text(if is_de {
                                        "Suchbegriff..."
                                    } else {
                                        "Search text..."
                                    }),
                            );
                            find_has_focus = resp.has_focus();
                            let enter_pressed =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                            if enter_pressed
                                || icon_only_button(
                                    ui,
                                    Icon::ArrowRight,
                                    pal.text_primary,
                                    pal,
                                    true,
                                    if is_de {
                                        "Weitersuchen (Enter)"
                                    } else {
                                        "Find next (Enter)"
                                    },
                                )
                                .clicked()
                            {
                                if ed.doc.find_next(&ed.find_query) {
                                    ed.scroll_to_cursor = true;
                                    ed.status_msg = None;
                                } else {
                                    ed.status_msg = Some((
                                        if is_de {
                                            "Nicht gefunden.".into()
                                        } else {
                                            "Not found.".into()
                                        },
                                        true,
                                    ));
                                }
                            }
                            if icon_only_button(
                                ui,
                                Icon::Close,
                                pal.text_primary,
                                pal,
                                true,
                                if is_de {
                                    "Suche schließen (Esc)"
                                } else {
                                    "Close search (Esc)"
                                },
                            )
                            .clicked()
                            {
                                ed.show_find = false;
                            }
                        });
                    }

                    // Unsaved-changes confirmation banner
                    if ed.confirm_close {
                        ui.add_space(4.0);
                        egui::Frame::NONE
                            .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 30))
                            .stroke(Stroke::new(1.0, pal.danger))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(if is_de {
                                            "Ungespeicherte Änderungen!"
                                        } else {
                                            "Unsaved changes!"
                                        })
                                        .strong()
                                        .color(pal.danger),
                                    );
                                    if icon_text_button(
                                        ui,
                                        Icon::Save,
                                        if is_de {
                                            "Speichern & schließen"
                                        } else {
                                            "Save & close"
                                        },
                                        pal.success,
                                        pal.text_primary,
                                        pal.bg_elevated,
                                        pal.border,
                                        None,
                                    )
                                    .clicked()
                                    {
                                        match ed.doc.save() {
                                            Ok(()) => {
                                                refresh_parent = ed.parent_dir_id;
                                                saved_toast = Some(format!(
                                                    "{}: {}",
                                                    if is_de { "Gespeichert" } else { "Saved" },
                                                    ed.doc.path.display()
                                                ));
                                                close_now = true;
                                            }
                                            Err(e) => {
                                                ed.status_msg = Some((e, true));
                                                ed.confirm_close = false;
                                            }
                                        }
                                    }
                                    if icon_text_button(
                                        ui,
                                        Icon::Close,
                                        if is_de {
                                            "Änderungen verwerfen"
                                        } else {
                                            "Discard changes"
                                        },
                                        pal.danger,
                                        pal.danger,
                                        pal.bg_elevated,
                                        pal.border,
                                        None,
                                    )
                                    .clicked()
                                    {
                                        close_now = true;
                                    }
                                    if icon_text_button(
                                        ui,
                                        Icon::Undo,
                                        if is_de {
                                            "Weiter bearbeiten"
                                        } else {
                                            "Keep editing"
                                        },
                                        pal.text_primary,
                                        pal.text_primary,
                                        pal.bg_elevated,
                                        pal.border,
                                        Some("Esc"),
                                    )
                                    .clicked()
                                    {
                                        ed.confirm_close = false;
                                    }
                                });
                            });
                    }

                    ui.separator();

                    // Keyboard event processing (when Find TextEdit is NOT focused)
                    if !find_has_focus {
                        let events = ui.input(|i| i.events.clone());
                        // Nur wenn in diesem Frame tatsächlich Alt+Z (Umbruch-Shortcut) gedrückt
                        // wurde, das begleitende Text-Event verwerfen. Pauschal Alt-Text zu filtern
                        // würde unter macOS Option-Zeichen (@ [ ] { } |) unmöglich machen.
                        let alt_shortcut = events.iter().any(|e| {
                            matches!(
                                e,
                                egui::Event::Key {
                                    key: Key::Z,
                                    pressed: true,
                                    modifiers,
                                    ..
                                } if modifiers.alt && !modifiers.ctrl && !modifiers.command
                            )
                        });
                        for ev in events {
                            match ev {
                                egui::Event::Text(_) if alt_shortcut => {}
                                egui::Event::Text(text) => {
                                    // Filter out control characters (Ctrl+key combos can emit control text on some platforms)
                                    let clean: String = text
                                        .chars()
                                        .filter(|c| !c.is_control())
                                        .collect();
                                    if !clean.is_empty() {
                                        ed.doc.insert_str(&clean);
                                        ed.scroll_to_cursor = true;
                                        ed.confirm_close = false;
                                    }
                                }
                                egui::Event::Paste(text) => {
                                    if !text.is_empty() {
                                        ed.internal_clipboard = text.clone();
                                        ed.doc.insert_str(&text);
                                        ed.scroll_to_cursor = true;
                                        ed.confirm_close = false;
                                    }
                                }
                                egui::Event::Copy => {
                                    let txt = ed.doc.copy_text();
                                    ed.internal_clipboard = txt.clone();
                                    ctx.copy_text(txt);
                                    ed.status_msg = Some((
                                        if is_de {
                                            "Kopiert.".into()
                                        } else {
                                            "Copied.".into()
                                        },
                                        false,
                                    ));
                                }
                                egui::Event::Cut => {
                                    if let Some(txt) = ed.doc.cut_text() {
                                        ed.internal_clipboard = txt.clone();
                                        ctx.copy_text(txt);
                                        ed.scroll_to_cursor = true;
                                        ed.status_msg = Some((
                                            if is_de {
                                                "Ausgeschnitten.".into()
                                            } else {
                                                "Cut.".into()
                                            },
                                            false,
                                        ));
                                    }
                                }
                                egui::Event::Key {
                                    key,
                                    pressed: true,
                                    modifiers,
                                    ..
                                } => {
                                    let ctrl = modifiers.ctrl || modifiers.command;
                                    let shift = modifiers.shift;
                                    let alt = modifiers.alt;
                                    if ctrl && !alt {
                                        match key {
                                            Key::S => match ed.doc.save() {
                                                Ok(()) => {
                                                    let msg = if is_de {
                                                        "Gespeichert."
                                                    } else {
                                                        "Saved."
                                                    };
                                                    ed.status_msg = Some((msg.to_string(), false));
                                                    refresh_parent = ed.parent_dir_id;
                                                    saved_toast = Some(format!(
                                                        "{}: {}",
                                                        msg,
                                                        ed.doc.path.display()
                                                    ));
                                                }
                                                Err(e) => {
                                                    ed.status_msg = Some((e, true));
                                                }
                                            },
                                            Key::Z => {
                                                if shift {
                                                    ed.doc.redo();
                                                } else {
                                                    ed.doc.undo();
                                                }
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::Y => {
                                                ed.doc.redo();
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::A => {
                                                ed.doc.select_all();
                                            }
                                            Key::F => {
                                                ed.show_find = true;
                                            }
                                            Key::Home => {
                                                ed.doc.move_doc_start(shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::End => {
                                                ed.doc.move_doc_end(shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            _ => {}
                                        }
                                    } else if alt && !ctrl {
                                        match key {
                                            Key::ArrowUp => {
                                                ed.doc.extend_multi_cursor_up();
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::ArrowDown => {
                                                ed.doc.extend_multi_cursor_down();
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::Z => {
                                                toggle_wrap = true;
                                            }
                                            _ => {}
                                        }
                                    } else {
                                        match key {
                                            Key::ArrowUp => {
                                                ed.doc.move_up(shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::ArrowDown => {
                                                ed.doc.move_down(shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::ArrowLeft => {
                                                ed.doc.move_left(shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::ArrowRight => {
                                                ed.doc.move_right(shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::Home => {
                                                ed.doc.move_home(shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::End => {
                                                ed.doc.move_end(shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::PageUp => {
                                                ed.doc.page_up(20, shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::PageDown => {
                                                ed.doc.page_down(20, shift);
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::Enter => {
                                                ed.doc.insert_newline();
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::Tab => {
                                                ed.doc.insert_char('\t');
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::Backspace => {
                                                ed.doc.backspace();
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::Delete => {
                                                ed.doc.delete_forward();
                                                ed.scroll_to_cursor = true;
                                            }
                                            Key::Escape => {
                                                if ed.doc.is_multi_cursor() {
                                                    ed.doc.clear_multi_cursor();
                                                } else if ed.show_find {
                                                    ed.show_find = false;
                                                } else if ed.confirm_close {
                                                    ed.confirm_close = false;
                                                } else if ed.doc.dirty {
                                                    ed.confirm_close = true;
                                                } else {
                                                    close_now = true;
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                        ed.show_find = false;
                    }

                    // Editor Canvas (virtualized rows, monospace, multi-cursor + selection)
                    let font = FontId::monospace(13.5);
                    let char_w = ui
                        .painter()
                        .layout_no_wrap("M".to_string(), font.clone(), Color32::WHITE)
                        .size()
                        .x
                        .max(7.5);
                    let line_h = 19.0;
                    let gutter_w = if show_line_numbers { 50.0 } else { 0.0 };
                    // Bei Umbruch: so viele Spalten, wie in den sichtbaren Bereich passen
                    // (abzgl. Gutter, Textabstand und vertikaler Scrollbar).
                    let wrap_cols = if word_wrap {
                        (((ui.available_width() - gutter_w - 6.0 - 18.0) / char_w).floor() as usize)
                            .max(8)
                    } else {
                        0
                    };
                    ed.layout.update(&ed.doc, wrap_cols);
                    let total_lines = if word_wrap {
                        ed.layout.vrows.len()
                    } else {
                        ed.doc.lines.len()
                    };
                    let max_cols = ed.layout.max_cols;
                    let content_w = if word_wrap {
                        ui.available_width()
                    } else {
                        ((max_cols as f32 + 12.0) * char_w + gutter_w).max(ui.available_width())
                    };
                    // Platz für Trennlinie + Statuszeile darunter. War der Vorbehalt zu klein, wuchs
                    // das Fenster jeden Frame ein Stück nach unten.
                    let status_reserve = ui.spacing().interact_size.y.max(20.0)
                        + ui.spacing().item_spacing.y * 3.0
                        + 10.0;
                    let editor_h = (ui.available_height() - status_reserve).max(160.0);

                    let active_rows = ed.doc.active_rows();
                    let is_multi = ed.doc.is_multi_cursor();
                    let sel_bounds = ed.doc.selection_bounds();
                    let cursor_col = ed.doc.cursor_col;

                    let mut click_pos: Option<(usize, usize, bool)> = None;
                    let mut drag_pos: Option<(usize, usize)> = None;
                    let mut drag_stopped = false;

                    let mut scroll = if word_wrap {
                        ScrollArea::vertical()
                    } else {
                        ScrollArea::both()
                    }
                    .id_salt("gui_notepad_scroll")
                    .max_height(editor_h)
                    .auto_shrink([false, false]);
                    if ed.scroll_to_cursor {
                        let cursor_vrow = if word_wrap {
                            ed.layout.vrow_of(ed.doc.cursor_row, ed.doc.cursor_col)
                        } else {
                            ed.doc.cursor_row
                        };
                        let target_y =
                            (cursor_vrow as f32 * line_h - editor_h * 0.4).max(0.0);
                        scroll = scroll.vertical_scroll_offset(target_y);
                        ed.scroll_to_cursor = false;
                    }

                    scroll.show_rows(ui, line_h, total_lines, |ui, row_range| {
                        let shift_now = ui.input(|i| i.modifiers.shift);
                        for vrow in row_range {
                            // Visuelle Zeile → (logische Zeile, Segment [seg_start, seg_end))
                            let (row, seg_start, seg_end, is_last_seg) = if word_wrap {
                                let (r, st) = ed.layout.vrows[vrow];
                                let (r, st) = (r as usize, st as usize);
                                let next = ed
                                    .layout
                                    .vrows
                                    .get(vrow + 1)
                                    .filter(|(nr, _)| *nr as usize == r)
                                    .map(|(_, ns)| *ns as usize);
                                let len = ed.doc.line_char_len(r);
                                (r, st, next.unwrap_or(len), next.is_none())
                            } else {
                                (vrow, 0, usize::MAX, true)
                            };
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(content_w, line_h),
                                Sense::click_and_drag(),
                            );
                            let painter = ui.painter_at(rect);
                            let is_active = active_rows.contains(&row);
                            if is_active {
                                let row_bg = if is_multi {
                                    Color32::from_rgba_unmultiplied(250, 204, 21, 24)
                                } else {
                                    Color32::from_rgba_unmultiplied(56, 189, 248, 18)
                                };
                                painter.rect_filled(rect, CornerRadius::ZERO, row_bg);
                            }

                            // Line number gutter (optional; bei Umbruch nur am ersten Segment)
                            if show_line_numbers && seg_start == 0 {
                                let gutter_rect = Rect::from_min_size(
                                    rect.min,
                                    Vec2::new(gutter_w - 6.0, line_h),
                                );
                                painter.text(
                                    Pos2::new(gutter_rect.right(), rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    format!("{}", row + 1),
                                    FontId::monospace(11.5),
                                    if is_active {
                                        if is_multi {
                                            Color32::from_rgb(250, 204, 21)
                                        } else {
                                            pal.accent
                                        }
                                    } else {
                                        pal.text_muted
                                    },
                                );
                                painter.line_segment(
                                    [
                                        Pos2::new(rect.left() + gutter_w - 2.0, rect.top()),
                                        Pos2::new(rect.left() + gutter_w - 2.0, rect.bottom()),
                                    ],
                                    Stroke::new(1.0, pal.border),
                                );
                            }

                            if show_line_numbers && seg_start > 0 {
                                painter.line_segment(
                                    [
                                        Pos2::new(rect.left() + gutter_w - 2.0, rect.top()),
                                        Pos2::new(rect.left() + gutter_w - 2.0, rect.bottom()),
                                    ],
                                    Stroke::new(1.0, pal.border),
                                );
                                painter.text(
                                    Pos2::new(rect.left() + gutter_w - 8.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    "»",
                                    FontId::monospace(10.5),
                                    pal.text_muted,
                                );
                            }

                            let text_x = rect.left() + gutter_w + 6.0;
                            let line = &ed.doc.lines[row];
                            let line_len = line.chars().count();
                            let seg_end = seg_end.min(line_len);
                            // x-Position einer (logischen) Spalte innerhalb dieses Segments
                            let col_x = |c: usize| text_x + c.saturating_sub(seg_start) as f32 * char_w;

                            // Selection highlight
                            if let Some(((r0, c0), (r1, c1))) = sel_bounds {
                                if row >= r0 && row <= r1 {
                                    let s_col = if row == r0 { c0 } else { 0 };
                                    let e_col = if row == r1 {
                                        c1
                                    } else {
                                        line_len.saturating_add(1)
                                    };
                                    // auf das sichtbare Segment beschneiden
                                    let seg_hi = if is_last_seg {
                                        usize::MAX
                                    } else {
                                        seg_end
                                    };
                                    let s_col = s_col.max(seg_start);
                                    let e_col = e_col.min(seg_hi);
                                    if e_col > s_col {
                                        let sx = col_x(s_col);
                                        let sw = (e_col - s_col) as f32 * char_w;
                                        painter.rect_filled(
                                            Rect::from_min_size(
                                                Pos2::new(sx, rect.top() + 1.0),
                                                Vec2::new(sw, line_h - 2.0),
                                            ),
                                            CornerRadius::same(2),
                                            Color32::from_rgba_unmultiplied(59, 130, 246, 110),
                                        );
                                    }
                                }
                            }

                            // Line text (bei Umbruch nur das Segment)
                            let seg_text: &str = if word_wrap {
                                let b0 = char_to_byte(line, seg_start);
                                let b1 = char_to_byte(line, seg_end);
                                &line[b0..b1]
                            } else {
                                line
                            };
                            painter.text(
                                Pos2::new(text_x, rect.center().y),
                                Align2::LEFT_CENTER,
                                seg_text,
                                font.clone(),
                                pal.text_primary,
                            );

                            // Cursor bar(s)
                            let c_col = cursor_col.min(line_len);
                            let cursor_in_seg = c_col >= seg_start
                                && (c_col < seg_end || (is_last_seg && c_col == seg_end));
                            if is_active && cursor_in_seg {
                                let cx = col_x(c_col);
                                let c_color = if is_multi {
                                    Color32::from_rgb(250, 204, 21)
                                } else {
                                    pal.accent
                                };
                                painter.rect_filled(
                                    Rect::from_min_size(
                                        Pos2::new(cx, rect.top() + 1.0),
                                        Vec2::new(2.0, line_h - 2.0),
                                    ),
                                    CornerRadius::ZERO,
                                    c_color,
                                );
                            }

                            let pos_to_col = |x: f32| -> usize {
                                let c = seg_start
                                    + (((x - text_x) / char_w).round().max(0.0)) as usize;
                                if is_last_seg {
                                    c
                                } else {
                                    c.min(seg_end.saturating_sub(1).max(seg_start))
                                }
                            };
                            if resp.clicked() {
                                if let Some(pos) = resp.interact_pointer_pos() {
                                    click_pos = Some((row, pos_to_col(pos.x), shift_now));
                                }
                            } else if resp.dragged() {
                                if let Some(pos) = resp.interact_pointer_pos() {
                                    drag_pos = Some((row, pos_to_col(pos.x)));
                                }
                            }
                            if resp.drag_stopped() {
                                drag_stopped = true;
                            }
                        }
                    });

                    if let Some((r, c, shift)) = click_pos {
                        ed.doc.set_cursor(r, c, shift);
                        ed.drag_active = false;
                    }
                    if let Some((r, c)) = drag_pos {
                        let extend = ed.drag_active;
                        ed.doc.set_cursor(r, c, extend);
                        ed.drag_active = true;
                    }
                    if drag_stopped {
                        ed.drag_active = false;
                    }

                    // Bottom Editor Status Line
                    ui.separator();
                    ui.horizontal(|ui| {
                        let ln_info = if is_de {
                            format!(
                                "Zeile {}/{}  •  Spalte {}",
                                ed.doc.cursor_row + 1,
                                ed.doc.lines.len(),
                                ed.doc.cursor_col + 1
                            )
                        } else {
                            format!(
                                "Line {}/{}  •  Col {}",
                                ed.doc.cursor_row + 1,
                                ed.doc.lines.len(),
                                ed.doc.cursor_col + 1
                            )
                        };
                        ui.label(
                            RichText::new(ln_info)
                                .monospace()
                                .size(11.5)
                                .color(pal.text_secondary),
                        );
                        ui.separator();
                        if let Some((msg, is_err)) = &ed.status_msg {
                            ui.label(
                                RichText::new(msg)
                                    .size(11.5)
                                    .color(if *is_err { pal.danger } else { pal.success }),
                            );
                        } else {
                            ui.label(
                                RichText::new(if is_de {
                                    "Strg+S Speichern  •  Strg+C/X/V Kopieren/Einfügen  •  Alt+Hoch/Runter Multi-Zeilen  •  Strg+Z Undo  •  Strg+F Suchen"
                                } else {
                                    "Ctrl+S Save  •  Ctrl+C/X/V Copy/Paste  •  Alt+Up/Down Multi-Line  •  Ctrl+Z Undo  •  Ctrl+F Find"
                                })
                                .size(11.0)
                                .color(pal.text_muted),
                            );
                        }
                    });
                });

            if !win_open {
                if ed.doc.dirty && !ed.confirm_close {
                    ed.confirm_close = true;
                } else if !ed.doc.dirty {
                    close_now = true;
                }
            }
        }

        if toggle_line_numbers {
            self.settings.editor_line_numbers = !self.settings.editor_line_numbers;
            self.save_settings();
        }
        if toggle_wrap {
            self.settings.editor_word_wrap = !self.settings.editor_word_wrap;
            if let Some(ed) = self.editor_modal.as_mut() {
                ed.scroll_to_cursor = true;
            }
            self.save_settings();
        }
        if let Some(toast) = saved_toast {
            self.status_toast = Some((toast, false));
        }
        if let Some(pid) = refresh_parent {
            let _ = self
                .vm
                .start_refresh_subtree_async(pid, self.scan_options());
        }
        if close_now {
            self.editor_modal = None;
        }
    }
}

/// Byte-Offset des `char_idx`-ten Zeichens (oder `s.len()`).
pub(super) fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}
