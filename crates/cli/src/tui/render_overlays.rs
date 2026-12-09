use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_settings_frame(
    buf: &mut String,
    ov: &SettingsOverlay,
    default_mode: &str,
    lang: Lang,
    heatmap: Heatmap,
    ctrl_c_copy: bool,
    editor_line_numbers: bool,
    audit_log_enabled: bool,
    default_sort: DefaultSort,
    start_split: bool,
    mc_features: McFeatures,
    move_targets: &[MoveTarget],
    active_move_target: usize,
    status_msg: &str,
    cols: usize,
    rows: usize,
) {
    use std::fmt::Write;
    buf.clear();
    buf.push_str("\x1b[H");

    let title = if lang == Lang::De {
        " k-dirsize Einstellungen (speichert automatisch in ~/.config/k-dirsize/settings.conf)"
    } else {
        " k-dirsize Settings (auto-saved to ~/.config/k-dirsize/settings.conf)"
    };
    let _ = writeln!(
        buf,
        "\x1b[48;2;24;32;48m\x1b[38;2;56;189;248m\x1b[1m{}\x1b[0m\x1b[K\r",
        truncate_chars(title, cols)
    );

    let ctrl_c_lbl = match (ctrl_c_copy, lang) {
        (true, Lang::De) => "Kopieren (Windows/Notepad-Modus, q = Beenden)",
        (false, Lang::De) => "Beenden (klassisches Linux-Terminal)",
        (true, Lang::En) => "Copy (Windows/Notepad mode, q = Quit)",
        (false, Lang::En) => "Quit (classic Linux terminal)",
    };
    let ln_lbl = match (editor_line_numbers, lang) {
        (true, Lang::De) => "An (links sichtbar, im Viewer & Editor mit F2)",
        (false, Lang::De) => "Aus (reiner Text, im Viewer & Editor mit F2)",
        (true, Lang::En) => "On (left gutter, toggle with F2 in Viewer/Editor)",
        (false, Lang::En) => "Off (clean text, toggle with F2 in Viewer/Editor)",
    };
    let log_lbl = match (audit_log_enabled, lang) {
        (true, Lang::De) => "Speichern (actions.log – d/Entf löscht Log)",
        (false, Lang::De) => "Nur diese Sitzung (u geht trotzdem – d/Entf löscht)",
        (true, Lang::En) => "Save (actions.log – d/Del clears log)",
        (false, Lang::En) => "This session only (u still works – d/Del clears)",
    };
    let on_off = |b: bool| -> &'static str {
        match (b, lang) {
            (true, Lang::De) => "An ",
            (false, Lang::De) => "Aus",
            (true, Lang::En) => "On ",
            (false, Lang::En) => "Off",
        }
    };
    let profile_lbl = match (mc_features.enabled_count(), lang) {
        (5, Lang::De) => "MC-Profi (alle 5 Module an – Enter schaltet alle aus)".to_string(),
        (0, Lang::De) => "Minimal (alle 5 Module aus – Enter schaltet alle an)".to_string(),
        (n, Lang::De) => format!("Benutzerdefiniert ({n}/5 aktiv – Enter schaltet alle aus)"),
        (5, Lang::En) => "MC Pro (all 5 modules on – Enter disables all)".to_string(),
        (0, Lang::En) => "Minimal (all 5 modules off – Enter enables all)".to_string(),
        (n, Lang::En) => format!("Custom ({n}/5 active – Enter disables all)"),
    };

    let mut lines: Vec<String> = vec![
        format!(
            "{:<28} [ {default_mode} ]",
            if lang == Lang::De {
                "Start-Modus (k-dirsize):"
            } else {
                "Default launch mode:"
            }
        ),
        format!(
            "{:<28} [ {} ]",
            if lang == Lang::De {
                "Sprache:"
            } else {
                "Language:"
            },
            if lang == Lang::De {
                "Deutsch"
            } else {
                "English"
            }
        ),
        format!(
            "{:<28} [ {} ]",
            if lang == Lang::De {
                "Heatmap-Farbschema:"
            } else {
                "Heatmap palette:"
            },
            heatmap.label(lang)
        ),
        format!(
            "{:<28} [ {ctrl_c_lbl} ]",
            if lang == Lang::De {
                "Strg+C im Terminal:"
            } else {
                "Ctrl+C in terminal:"
            }
        ),
        format!(
            "{:<28} [ {ln_lbl} ]",
            if lang == Lang::De {
                "Zeilennummern (View/Edit):"
            } else {
                "Line numbers (View/Edit):"
            }
        ),
        format!(
            "{:<28} [ {log_lbl} ]",
            if lang == Lang::De {
                "Aktions-Protokoll:"
            } else {
                "Action log:"
            }
        ),
        format!(
            "{:<28} [ {} ]",
            if lang == Lang::De {
                "Sortierung beim Start:"
            } else {
                "Sort on start:"
            },
            match (default_sort, lang) {
                (DefaultSort::Size, Lang::De) => "Größe (größte zuerst)",
                (DefaultSort::Name, Lang::De) => "Name (Ordner zuerst, A–Z)",
                (DefaultSort::Modified, Lang::De) => "Geändert (neueste zuerst)",
                (DefaultSort::Size, Lang::En) => "Size (largest first)",
                (DefaultSort::Name, Lang::En) => "Name (folders first, A–Z)",
                (DefaultSort::Modified, Lang::En) => "Modified (newest first)",
            }
        ),
        format!(
            "{:<28} [ {} ]",
            if lang == Lang::De {
                "Mit Split-Ansicht starten:"
            } else {
                "Start in split view:"
            },
            on_off(start_split)
        ),
        format!(
            "{:<28} [ {profile_lbl} ]",
            if lang == Lang::De {
                "MC-Zusatzmodule Profil:"
            } else {
                "MC Extra Modules Profile:"
            }
        ),
        format!(
            "{:<28} [ {} ] {}",
            if lang == Lang::De {
                "  1. Datei-Basics:"
            } else {
                "  1. File basics:"
            },
            on_off(mc_features.file_ops),
            if lang == Lang::De {
                "Umbenennen (Shift+F6/R) & Neue Datei (Shift+F4/n)"
            } else {
                "Rename (Shift+F6/R) & New File (Shift+F4/n)"
            }
        ),
        format!(
            "{:<28} [ {} ] {}",
            if lang == Lang::De {
                "  2. Suche & Filter:"
            } else {
                "  2. Search & Filter:"
            },
            on_off(mc_features.search_filter),
            if lang == Lang::De {
                "Live-Filter (/), Baum-Suche (f) & Versteckte (.)"
            } else {
                "Live Filter (/), Tree Search (f) & Hidden (.)"
            }
        ),
        format!(
            "{:<28} [ {} ] {}",
            if lang == Lang::De {
                "  3. Auswahl & Vergleich:"
            } else {
                "  3. Select & Compare:"
            },
            on_off(mc_features.batch_select),
            if lang == Lang::De {
                "Muster (+ / - / *) & Split-Ordnervergleich (=)"
            } else {
                "Pattern (+ / - / *) & Split Compare (=)"
            }
        ),
        format!(
            "{:<28} [ {} ] {}",
            if lang == Lang::De {
                "  4. Shell-Tools:"
            } else {
                "  4. Shell tools:"
            },
            on_off(mc_features.shell_tools),
            if lang == Lang::De {
                "Befehl ausführen (!) & Subshell (Strg+O)"
            } else {
                "Run command (!) & Subshell (Ctrl+O)"
            }
        ),
        format!(
            "{:<28} [ {} ] {}",
            if lang == Lang::De {
                "  5. Profi-Extras:"
            } else {
                "  5. Pro extras:"
            },
            on_off(mc_features.pro_extras),
            if lang == Lang::De {
                "chmod (a), Symlink (L), Archive (A), Lesezeichen (b)"
            } else {
                "chmod (a), Symlink (L), Archives (A), Bookmarks (b)"
            }
        ),
    ];

    if move_targets.is_empty() {
        lines.push(if lang == Lang::De {
            "Zielverzeichnisse:           (keine – drücke 'a' oder Enter zum Hinzufügen)".into()
        } else {
            "Target folders:              (none – press 'a' or Enter to add)".into()
        });
    } else {
        for (idx, mt) in move_targets.iter().enumerate() {
            let mark = if idx == active_move_target {
                "●"
            } else {
                " "
            };
            lines.push(format!(
                "Ziel {} [{mark}]: {:<16} {}",
                idx + 1,
                mt.label,
                mt.path.display()
            ));
        }
    }

    let body_h = rows.saturating_sub(3).max(4);
    for screen_r in 0..body_h {
        let row_idx = ov.scroll + screen_r;
        if let Some(text) = lines.get(row_idx) {
            let is_sel = row_idx == ov.cursor;
            let marker = if is_sel { "▶ " } else { "  " };
            if is_sel {
                buf.push_str("\x1b[48;2;34;64;104m\x1b[38;2;245;250;255m\x1b[1m");
            } else {
                buf.push_str("\x1b[38;2;226;232;240m");
            }
            buf.push_str(&truncate_chars(&format!(" {marker}{text}"), cols));
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }

    if !status_msg.is_empty() {
        let _ = writeln!(
            buf,
            "\x1b[38;2;52;211;153m {}\x1b[0m\x1b[K\r",
            truncate_chars(status_msg, cols.saturating_sub(1))
        );
    } else {
        buf.push_str("\x1b[38;2;58;68;88m");
        for _ in 0..cols {
            buf.push('─');
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }

    let foot = if lang == Lang::De {
        " ↑↓: Wählen | Enter/←→: Ändern | a: Neues Ziel | d/Entf: Löschen (Log/Ziel) | Esc/F2: Zurück"
    } else {
        " ↑↓: Select | Enter/←→: Toggle | a: Add target | d/Del: Clear/Remove | Esc/F2: Back"
    };
    let _ = write!(
        buf,
        "\x1b[48;2;20;24;33m\x1b[38;2;148;163;184m{}\x1b[0m\x1b[K",
        truncate_chars(foot, cols)
    );
}

/// Visuelle Bildschirmzeilen des Editors als `(Zeile, Segment-Start, Segment-Ende, letztes Segment)`.
/// Ohne Umbruch entspricht jede Zeile genau einer Bildschirmzeile ab `scroll_col`.
pub(super) fn editor_visual_rows(
    ed: &EditorOverlay,
    text_w: usize,
    text_h: usize,
    word_wrap: bool,
) -> Vec<(usize, usize, usize, bool)> {
    let mut out = Vec::with_capacity(text_h);
    let mut line_idx = ed.scroll_row;
    while out.len() < text_h && line_idx < ed.doc.lines.len() {
        let line = &ed.doc.lines[line_idx];
        if word_wrap {
            let len = line.chars().count();
            let segs = dirsize_core::editor::wrap_segments(line, text_w);
            for (i, &st) in segs.iter().enumerate() {
                if out.len() >= text_h {
                    break;
                }
                let next = segs.get(i + 1).copied();
                out.push((line_idx, st, next.unwrap_or(len), next.is_none()));
            }
        } else {
            out.push((line_idx, ed.scroll_col, usize::MAX, true));
        }
        line_idx += 1;
    }
    out
}

pub(super) fn draw_editor_frame(
    buf: &mut String,
    ed: &EditorOverlay,
    cols: usize,
    rows: usize,
    lang: Lang,
    show_line_numbers: bool,
    word_wrap: bool,
) {
    use std::fmt::Write;
    buf.clear();
    buf.push_str("\x1b[H");

    let dirty_mark = if ed.doc.dirty { " [●]" } else { "" };
    let multi_badge = if ed.doc.is_multi_cursor() {
        if lang == Lang::De {
            format!(" | MULTI-CURSOR: {} Zeilen", ed.doc.multi_cursor_count())
        } else {
            format!(" | MULTI-CURSOR: {} lines", ed.doc.multi_cursor_count())
        }
    } else {
        String::new()
    };
    let hdr = format!(
        " Notepad | {}{dirty_mark} | {}:{} / {} {multi_badge}",
        ed.doc.path.display(),
        ed.doc.cursor_row + 1,
        ed.doc.cursor_col + 1,
        ed.doc.lines.len(),
    );
    let _ = writeln!(
        buf,
        "\x1b[48;2;24;32;48m\x1b[38;2;56;189;248m\x1b[1m{}\x1b[0m\x1b[K\r",
        truncate_chars(&hdr, cols)
    );

    let text_h = rows.saturating_sub(4).max(4);
    let gutter_w = if show_line_numbers { 7 } else { 0 };
    let text_w = cols.saturating_sub(gutter_w).max(20);
    let sel_bounds = ed.doc.selection_bounds();
    let active_rows = ed.doc.active_rows();
    let is_multi = ed.doc.is_multi_cursor();

    let vis_rows = editor_visual_rows(ed, text_w, text_h, word_wrap);
    for screen_r in 0..text_h {
        if let Some(&(line_idx, seg_start, seg_end, is_last_seg)) = vis_rows.get(screen_r) {
            let line = &ed.doc.lines[line_idx];
            let row_has_cursor = active_rows.contains(&line_idx);
            // Optionaler Zeilennummer-Gutter (per F2 oder in den Einstellungen abschaltbar!)
            if show_line_numbers && word_wrap && seg_start > 0 {
                // Fortsetzungszeile eines umgebrochenen Absatzes
                buf.push_str("\x1b[38;2;100;116;139m   ↪ │\x1b[0m ");
            } else if show_line_numbers {
                if row_has_cursor {
                    let _ = write!(
                        buf,
                        "\x1b[48;2;28;38;58m\x1b[38;2;250;204;21m{:>4} │\x1b[0m ",
                        line_idx + 1
                    );
                } else {
                    let _ = write!(buf, "\x1b[38;2;100;116;139m{:>4} │\x1b[0m ", line_idx + 1);
                }
            }

            let chars: Vec<char> = line.chars().collect();
            let cur_col_for_row = ed.doc.cursor_col.min(chars.len());
            for vis_c in 0..text_w {
                let col = seg_start + vis_c;
                if !is_last_seg && col >= seg_end {
                    break;
                }
                let ch = chars.get(col).copied().unwrap_or(' ');
                let display_ch = if ch == '\t' || ch.is_control() {
                    ' '
                } else {
                    ch
                };

                let in_sel = sel_bounds
                    .map(|((r0, c0), (r1, c1))| {
                        if line_idx < r0 || line_idx > r1 {
                            false
                        } else if r0 == r1 {
                            col >= c0 && col < c1
                        } else if line_idx == r0 {
                            col >= c0
                        } else if line_idx == r1 {
                            col < c1
                        } else {
                            true
                        }
                    })
                    .unwrap_or(false);

                let at_cursor = row_has_cursor && col == cur_col_for_row;
                if at_cursor {
                    if is_multi {
                        // Leuchtender Gold-Cursor bei Multi-Zeilen-Bearbeitung!
                        buf.push_str("\x1b[48;2;250;204;21m\x1b[38;2;12;16;24m\x1b[1m");
                    } else {
                        buf.push_str("\x1b[48;2;56;189;248m\x1b[38;2;12;16;24m\x1b[1m");
                    }
                    buf.push(display_ch);
                    buf.push_str("\x1b[0m");
                } else if in_sel {
                    buf.push_str("\x1b[48;2;37;99;235m\x1b[38;2;255;255;255m");
                    buf.push(display_ch);
                    buf.push_str("\x1b[0m");
                } else if col < chars.len() {
                    buf.push_str("\x1b[38;2;226;232;240m");
                    buf.push(display_ch);
                } else {
                    break;
                }
            }
        } else if show_line_numbers {
            buf.push_str("\x1b[38;2;64;74;94m   ~ │\x1b[0m");
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }

    if ed.confirm_quit {
        let prompt = if lang == Lang::De {
            " Ungespeicherte Änderungen! [s] Speichern & Schließen | [n] Verwerfen | [Esc] Weiter"
        } else {
            " Unsaved changes! [s] Save & Close | [n] Discard | [Esc] Keep editing"
        };
        let _ = writeln!(
            buf,
            "\x1b[48;2;150;36;36m\x1b[38;2;255;255;255m\x1b[1m{}\x1b[0m\x1b[K\r",
            truncate_chars(prompt, cols)
        );
    } else if ed.find_mode {
        let prompt = if lang == Lang::De {
            format!(
                " Suchen (Enter = Weiter, Esc = Abbruch): {}_",
                ed.find_query
            )
        } else {
            format!(" Find (Enter = Next, Esc = Cancel): {}_", ed.find_query)
        };
        let _ = writeln!(
            buf,
            "\x1b[48;2;24;68;112m\x1b[38;2;255;255;255m\x1b[1m{}\x1b[0m\x1b[K\r",
            truncate_chars(&prompt, cols)
        );
    } else if !ed.message.is_empty() {
        let _ = writeln!(
            buf,
            "\x1b[38;2;52;211;153m {}\x1b[0m\x1b[K\r",
            truncate_chars(&ed.message, cols.saturating_sub(1))
        );
    } else {
        buf.push_str("\x1b[38;2;58;68;88m");
        for _ in 0..cols {
            buf.push('─');
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }

    let (f1, f2) = if lang == Lang::De {
        (
            " Strg+S: Speichern | Strg+C/X/V: Kopieren/Einfügen | Strg+Z/Y: Undo | F2: Zeilen-Nr. | F3: Umbruch",
            " Alt+↑↓: Multi-Zeilen | Shift+Pfeile: Markieren | Strg+F: Suchen | Esc: Schließen",
        )
    } else {
        (
            " Ctrl+S: Save | Ctrl+C/X/V: Copy/Cut/Paste | Ctrl+Z/Y: Undo | F2: Line # | F3: Wrap",
            " Alt+↑↓: Multi-line | Shift+Arrows: Select | Ctrl+F: Find | Esc: Close",
        )
    };
    let _ = writeln!(
        buf,
        "\x1b[48;2;20;24;33m\x1b[38;2;164;176;198m{}\x1b[0m\x1b[K\r",
        truncate_chars(f1, cols)
    );
    let _ = write!(
        buf,
        "\x1b[48;2;20;24;33m\x1b[38;2;148;163;184m{}\x1b[0m\x1b[K",
        truncate_chars(f2, cols)
    );
}

pub(super) fn draw_search_frame(
    buf: &mut String,
    ov: &SearchOverlay,
    cols: usize,
    rows: usize,
    lang: Lang,
) {
    use std::fmt::Write;
    buf.clear();
    buf.push_str("\x1b[H");
    let title = if lang == Lang::De {
        format!(
            " RAM-Baumsuche: „{}“ ({} Treffer – Enter springt hin, Esc schließt)",
            ov.query,
            ov.results.len()
        )
    } else {
        format!(
            " RAM Tree Search: \"{}\" ({} hits – Enter jumps to item, Esc closes)",
            ov.query,
            ov.results.len()
        )
    };
    let _ = writeln!(
        buf,
        "\x1b[48;2;24;32;48m\x1b[38;2;56;189;248m\x1b[1m{}\x1b[0m\x1b[K\r",
        truncate_chars(&title, cols)
    );
    let view_h = rows.saturating_sub(3).max(4);
    for r in 0..view_h {
        let idx = ov.scroll + r;
        if let Some((_, sz, p)) = ov.results.get(idx) {
            let is_sel = idx == ov.cursor;
            let marker = if is_sel { "▶ " } else { "  " };
            if is_sel {
                buf.push_str("\x1b[48;2;34;64;104m\x1b[38;2;245;250;255m\x1b[1m");
            } else {
                buf.push_str("\x1b[38;2;226;232;240m");
            }
            let line = format!(" {marker}{:>10}  {}", fmt_size(*sz, lang), p.display());
            buf.push_str(&truncate_chars(&line, cols));
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }
    buf.push_str("\x1b[38;2;58;68;88m");
    for _ in 0..cols {
        buf.push('─');
    }
    buf.push_str("\x1b[0m\x1b[K\r\n");
    let foot = if lang == Lang::De {
        " ↑↓: Wählen | Enter: Im Baum anzeigen | Esc: Zurück"
    } else {
        " ↑↓: Select | Enter: Reveal in tree | Esc: Back"
    };
    let _ = write!(
        buf,
        "\x1b[48;2;20;24;33m\x1b[38;2;148;163;184m{}\x1b[0m\x1b[K",
        truncate_chars(foot, cols)
    );
}

pub(super) fn draw_bookmarks_frame(
    buf: &mut String,
    ov: &BookmarksOverlay,
    bookmarks: &[MoveTarget],
    cols: usize,
    rows: usize,
    lang: Lang,
) {
    use std::fmt::Write;
    buf.clear();
    buf.push_str("\x1b[H");
    let title = if lang == Lang::De {
        " Ordner-Lesezeichen (Enter: Öffnen | a: Aktuellen Ordner merken | d: Entfernen | Esc: Zurück)"
    } else {
        " Folder Bookmarks (Enter: Open | a: Bookmark current folder | d: Remove | Esc: Back)"
    };
    let _ = writeln!(
        buf,
        "\x1b[48;2;24;32;48m\x1b[38;2;56;189;248m\x1b[1m{}\x1b[0m\x1b[K\r",
        truncate_chars(title, cols)
    );
    let view_h = rows.saturating_sub(3).max(4);
    for r in 0..view_h {
        if bookmarks.is_empty() && r == 1 {
            let msg = if lang == Lang::De {
                "  Noch keine Lesezeichen gespeichert – drücke 'a', um den aktuellen Ordner hinzuzufügen."
            } else {
                "  No bookmarks saved yet – press 'a' to add the current folder."
            };
            buf.push_str("\x1b[38;2;148;163;184m");
            buf.push_str(&truncate_chars(msg, cols));
        } else if let Some(bm) = bookmarks.get(r) {
            let is_sel = r == ov.cursor;
            let marker = if is_sel { "▶ " } else { "  " };
            if is_sel {
                buf.push_str("\x1b[48;2;34;64;104m\x1b[38;2;245;250;255m\x1b[1m");
            } else {
                buf.push_str("\x1b[38;2;226;232;240m");
            }
            let line = format!(" {marker}{:<18}  {}", bm.label, bm.path.display());
            buf.push_str(&truncate_chars(&line, cols));
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }
    buf.push_str("\x1b[38;2;58;68;88m");
    for _ in 0..cols {
        buf.push('─');
    }
    buf.push_str("\x1b[0m\x1b[K\r\n");
    let foot = if lang == Lang::De {
        " ↑↓: Wählen | Enter: Im Panel öffnen | a: Aktuellen Ordner speichern | d/Entf: Entfernen | Esc: Zurück"
    } else {
        " ↑↓: Select | Enter: Open in pane | a: Bookmark current folder | d/Del: Remove | Esc: Back"
    };
    let _ = write!(
        buf,
        "\x1b[48;2;20;24;33m\x1b[38;2;148;163;184m{}\x1b[0m\x1b[K",
        truncate_chars(foot, cols)
    );
}

pub(super) fn draw_help_frame(
    buf: &mut String,
    cols: usize,
    rows: usize,
    lang: Lang,
    mc: McFeatures,
) {
    use std::fmt::Write;
    buf.clear();
    buf.push_str("\x1b[H");
    let title = if lang == Lang::De {
        format!(
            " k-dirsize Hilfe (MC-Module aktiv: {}/5 – einstellbar unter F2) | Taste zum Schließen",
            mc.enabled_count()
        )
    } else {
        format!(
            " k-dirsize Help (MC modules active: {}/5 – toggle in F2 Settings) | Press any key",
            mc.enabled_count()
        )
    };
    let _ = writeln!(
        buf,
        "\x1b[48;2;24;32;48m\x1b[38;2;56;189;248m\x1b[1m{}\x1b[0m\x1b[K\r",
        truncate_chars(&title, cols)
    );
    let mut items: Vec<(&str, &str)> = if lang == Lang::De {
        vec![
            ("F1 / ?", "Diese Hilfe anzeigen"),
            (
                "F2 / ,",
                "Einstellungen (inkl. 5 MC-Module an/aus; in View/Edit: Zeilen-Nr.)",
            ),
            (
                "F3 / v / Enter",
                "Datei ansehen (Vorschau; F2 schaltet Zeilennummern um)",
            ),
            (
                "F4 / e",
                "Notepad-Editor (Strg+C/V/S/Z/F + Alt+↑↓ Multi-Zeilen)",
            ),
            (
                "F5 / c",
                "Kopieren (im Split: ins andere Panel; sonst ins aktive Ziel)",
            ),
            (
                "F6 / m",
                "Verschieben (im Split: ins andere Panel; sonst ins aktive Ziel)",
            ),
            ("F7", "Neuen Ordner erstellen (Mkdir)"),
            (
                "F8 / d / Entf",
                "In Papierkorb löschen (Shift+F8 / D = Endgültig)",
            ),
            (
                "F9 / w / W",
                "Doppelansicht ein/aus (Auto L|R oder Oben/Unten; W wechselt)",
            ),
            ("F10 / q / Strg+Q", "Beenden"),
            (
                "Tab / > / Backsp / p",
                "Split-Panel wechseln / rein / hoch / Pfad öffnen",
            ),
            (
                "Space / x / Esc",
                "Mehrfachauswahl / Auswahl & Filter leeren",
            ),
            (
                "r / Strg+R / u / s / S",
                "Refresh / Undo / Sortierspalte / Richtung ▲▼",
            ),
            (
                "i  |  E",
                "Was ist das, kann das weg?  |  Wo ist der Rest? + Zugriffsfehler",
            ),
            ("t", "Ansicht: Details → Top-100 → Aufräumen → Dateitypen"),
        ]
    } else {
        vec![
            ("F1 / ?", "Show this help"),
            (
                "F2 / ,",
                "Settings (toggle 5 MC modules; in View/Edit: line numbers)",
            ),
            (
                "F3 / v / Enter",
                "View file preview (F2 toggles line numbers)",
            ),
            (
                "F4 / e",
                "Notepad editor (Ctrl+C/V/S/Z/F + Alt+↑↓ multi-line)",
            ),
            (
                "F5 / c",
                "Copy (in split: to other pane; otherwise active target)",
            ),
            (
                "F6 / m",
                "Move (in split: to other pane; otherwise active target)",
            ),
            ("F7", "Create new folder (Mkdir)"),
            ("F8 / d / Del", "Move to Trash (Shift+F8 / D = Permanent)"),
            (
                "F9 / w / W",
                "Toggle dual-pane (Auto L|R or Top/Bottom; W cycles)",
            ),
            ("F10 / q / Ctrl+Q", "Quit"),
            (
                "Tab / > / Backsp / p",
                "Switch split pane / enter / up / open path",
            ),
            ("Space / x / Esc", "Multi-select / clear selection & filter"),
            (
                "r / Ctrl+R / u / s / S",
                "Refresh / Undo / Sort column / flip ▲▼",
            ),
            (
                "i  |  E",
                "What is this, can it go?  |  Where is the rest? + access errors",
            ),
            ("t", "View: Details → Top 100 → Cleanup → File types"),
        ]
    };
    if mc.file_ops {
        items.push(if lang == Lang::De {
            (
                "Shift+F6 / R  |  Shift+F4 / n",
                "[Modul 1] Umbenennen | Neue Datei im Editor",
            )
        } else {
            (
                "Shift+F6 / R  |  Shift+F4 / n",
                "[Mod 1] Rename | New file in Notepad editor",
            )
        });
    }
    if mc.search_filter {
        items.push(if lang == Lang::De {
            (
                "/  |  f  |  .",
                "[Modul 2] Live-Filter | RAM-Baumsuche | .dotfiles an/aus",
            )
        } else {
            (
                "/  |  f  |  .",
                "[Mod 2] Live filter | RAM tree search | toggle .dotfiles",
            )
        });
    }
    if mc.batch_select {
        items.push(if lang == Lang::De {
            (
                "+  |  -  |  *  |  =",
                "[Modul 3] Muster markieren/abwählen/invertieren | Split-Vergleich",
            )
        } else {
            (
                "+  |  -  |  *  |  =",
                "[Mod 3] Pattern select/unselect/invert | Split folder diff",
            )
        });
    }
    if mc.shell_tools {
        items.push(if lang == Lang::De {
            (
                "!  |  Strg+O",
                "[Modul 4] Shell-Befehl ausführen | Interaktive Subshell",
            )
        } else {
            (
                "!  |  Ctrl+O",
                "[Mod 4] Run shell command | Interactive subshell",
            )
        });
    }
    if mc.pro_extras {
        items.push(if lang == Lang::De {
            (
                "a  |  L  |  A  |  b / Strg+\\",
                "[Modul 5] chmod | Symlink | Archive | Lesezeichen",
            )
        } else {
            (
                "a  |  L  |  A  |  b / Ctrl+\\",
                "[Mod 5] chmod | Symlink | Archives | Bookmarks",
            )
        });
    }

    let body_h = rows.saturating_sub(2).max(4);
    for idx in 0..body_h {
        if let Some((k, desc)) = items.get(idx) {
            let line = format!("  {:<24}  {desc}", k);
            buf.push_str("\x1b[38;2;226;232;240m");
            buf.push_str(&truncate_chars(&line, cols));
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }
    let foot = if lang == Lang::De {
        format!(
            " Beliebige Taste drücken, um zurückzukehren…   ♥ Unterstützen: {}",
            dirsize_core::KO_FI_URL
        )
    } else {
        format!(
            " Press any key to return…   ♥ Support: {}",
            dirsize_core::KO_FI_URL
        )
    };
    let _ = write!(
        buf,
        "\x1b[48;2;20;24;33m\x1b[38;2;148;163;184m{}\x1b[0m\x1b[K",
        truncate_chars(&foot, cols)
    );
}

pub(super) fn preview_total_lines(preview: &FilePreview) -> usize {
    match &preview.kind {
        FilePreviewKind::Text { lines, truncated } => lines.len() + usize::from(*truncated),
        FilePreviewKind::ZipArchive {
            entries, truncated, ..
        } => entries.len() + 2 + usize::from(*truncated),
        FilePreviewKind::Binary { hex_lines, .. } => hex_lines.len() + 2,
    }
}

pub(super) fn draw_preview_frame(
    buf: &mut String,
    ov: &PreviewOverlay,
    cols: usize,
    rows: usize,
    lang: Lang,
    show_line_numbers: bool,
) {
    use std::fmt::Write;
    buf.clear();
    buf.push_str("\x1b[H");

    let kind_badge = match (&ov.preview.kind, lang) {
        (FilePreviewKind::Text { .. }, _) => "Text".to_string(),
        (
            FilePreviewKind::ZipArchive {
                total_entries,
                total_uncompressed,
                ..
            },
            Lang::De,
        ) => format!(
            "ZIP ({total_entries} Einträge, {} unkompr.)",
            fmt_size(*total_uncompressed, lang)
        ),
        (
            FilePreviewKind::ZipArchive {
                total_entries,
                total_uncompressed,
                ..
            },
            Lang::En,
        ) => format!(
            "ZIP ({total_entries} entries, {} uncomp.)",
            fmt_size(*total_uncompressed, lang)
        ),
        (FilePreviewKind::Binary { file_type, .. }, _) => file_type.to_string(),
    };

    let hdr = format!(
        " {} | {} ({}) [{}]",
        if lang == Lang::De {
            "Vorschau"
        } else {
            "Preview"
        },
        ov.preview.path.display(),
        fmt_size(ov.preview.file_size, lang),
        kind_badge,
    );
    let _ = writeln!(
        buf,
        "\x1b[48;2;24;32;48m\x1b[38;2;56;189;248m\x1b[1m{}\x1b[0m\x1b[K\r",
        truncate_chars(&hdr, cols)
    );

    let mut rendered: Vec<String> = Vec::new();
    match &ov.preview.kind {
        FilePreviewKind::Text { lines, truncated } => {
            for (i, line) in lines.iter().enumerate() {
                if show_line_numbers {
                    rendered.push(format!("{:>4} │ {line}", i + 1));
                } else {
                    rendered.push(line.clone());
                }
            }
            if *truncated {
                rendered.push(if lang == Lang::De {
                    " --- Vorschau gekürzt (erste 64 KiB) – drücke 'o' zum vollständigen Öffnen ---"
                        .into()
                } else {
                    " --- Preview truncated (first 64 KiB) – press 'o' to open externally ---"
                        .into()
                });
            }
        }
        FilePreviewKind::ZipArchive {
            entries,
            total_entries,
            total_uncompressed,
            total_compressed,
            truncated,
        } => {
            rendered.push(format!(
                " {:>10}  {:>10}  {}",
                if lang == Lang::De {
                    "Unkompr."
                } else {
                    "Uncomp."
                },
                if lang == Lang::De { "Kompr." } else { "Comp." },
                if lang == Lang::De {
                    "Pfad im Archiv"
                } else {
                    "Archive Path"
                }
            ));
            rendered.push(" ".to_string() + &"─".repeat(cols.saturating_sub(2).min(96)));
            for e in entries {
                let tag = if e.is_dir { "📁 " } else { "   " };
                rendered.push(format!(
                    " {:>10}  {:>10}  {tag}{}",
                    fmt_size(e.uncompressed_size, lang),
                    fmt_size(e.compressed_size, lang),
                    e.name
                ));
            }
            if *truncated {
                rendered.push(format!(
                    " … ({} / {total_entries} Einträge angezeigt • Gesamt: {} → {})",
                    entries.len(),
                    fmt_size(*total_uncompressed, lang),
                    fmt_size(*total_compressed, lang),
                ));
            }
        }
        FilePreviewKind::Binary {
            file_type,
            hex_lines,
        } => {
            rendered.push(format!(
                " {}: {file_type} ({})",
                if lang == Lang::De {
                    "Erkannter Typ"
                } else {
                    "Detected type"
                },
                fmt_size(ov.preview.file_size, lang)
            ));
            rendered.push(if lang == Lang::De {
                " Header-Hexdump (erste 512 Bytes):".into()
            } else {
                " Header hex dump (first 512 bytes):".into()
            });
            for h in hex_lines {
                rendered.push(format!(" {h}"));
            }
        }
    }

    let view_h = rows.saturating_sub(3).max(3);
    for i in 0..view_h {
        if let Some(line) = rendered.get(ov.scroll + i) {
            buf.push_str("\x1b[38;2;226;232;240m");
            buf.push_str(&truncate_chars(line, cols));
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }

    buf.push_str("\x1b[38;2;58;68;88m");
    for _ in 0..cols {
        buf.push('─');
    }
    buf.push_str("\x1b[0m\x1b[K\r\n");

    let foot = if lang == Lang::De {
        format!(
            " Zeile {}/{} | F2: Zeilen-Nr. | F4/e: Edit | o: Extern | F3/Esc: Zurück",
            (ov.scroll + 1).min(rendered.len().max(1)),
            rendered.len().max(1)
        )
    } else {
        format!(
            " Line {}/{} | F2: Line # | F4/e: Edit | o: Open ext | F3/Esc: Close",
            (ov.scroll + 1).min(rendered.len().max(1)),
            rendered.len().max(1)
        )
    };
    let _ = write!(
        buf,
        "\x1b[48;2;20;24;33m\x1b[38;2;148;163;184m{}\x1b[0m\x1b[K",
        truncate_chars(&foot, cols)
    );
}
