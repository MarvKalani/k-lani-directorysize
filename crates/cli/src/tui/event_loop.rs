use super::*;

pub fn run_tui(
    path: PathBuf,
    backend: BackendKind,
    threads: usize,
    one_file_system: bool,
) -> Result<(), String> {
    let prefs = load_tui_prefs();
    let mut default_mode = prefs.default_mode;
    let mut lang = prefs.lang;
    let mut heatmap = prefs.heatmap;
    let mut ctrl_c_copy = prefs.ctrl_c_copy;
    let mut editor_line_numbers = prefs.editor_line_numbers;
    let mut editor_word_wrap = prefs.editor_word_wrap;
    let mut audit_log_enabled = prefs.audit_log_enabled;
    // Aus = nur diese Sitzung: Log + Rückgängig im Speicher, keine actions.log.
    ActionLog::set_persistent(audit_log_enabled);
    let mut default_sort = prefs.default_sort;
    let mut start_split = prefs.start_split;
    let mut mc_features = prefs.mc_features;
    let mut move_targets = prefs.move_targets;
    let mut active_move_target = prefs.active_move_target;
    let mut bookmarks = prefs.bookmarks;
    let mut internal_clipboard = String::new();
    let scan_opts = ScanOptions {
        one_file_system,
        skip_pseudo_fs: true,
        threads,
        backend,
        estimated_nodes: 32_768,
        // Dieselbe Ausschlussliste wie die Desktop-App (settings.conf).
        exclude: std::sync::Arc::new(dirsize_core::exclude::ExcludeSet::new(
            &dirsize_core::exclude::load_from_settings(),
        )),
    };

    let mut panes: [Option<PaneState>; 2] = [
        Some(PaneState::scan(path.clone(), &scan_opts, default_sort)?),
        None,
    ];
    let mut dual_pane = false; // Standard: schlanke Einzel-Ansicht; per F9 / w bei Bedarf einblendbar!
                               // Einstellung "Mit Split-Ansicht starten": rechtes Panel wie bei F9 anlegen.
    if start_split {
        let right_start = move_targets
            .get(active_move_target)
            .map(|mt| mt.path.clone())
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| path.clone());
        if let Ok(rp) = PaneState::scan(right_start, &scan_opts, default_sort) {
            panes[1] = Some(rp);
            dual_pane = true;
        }
    }
    let mut active_pane: usize = 0;
    let mut split_mode = SplitOrientation::Auto; // Links|Rechts ab 100 Spalten, sonst Oben/Unten!

    let guard = RawTerminalGuard::enter()?;

    let mut show_help = false;
    let mut confirm: Option<ConfirmMode> = None;
    let mut target_prompt: Option<TargetPrompt> = None;
    let mut settings_overlay: Option<SettingsOverlay> = None;
    let mut preview_overlay: Option<PreviewOverlay> = None;
    let mut editor_overlay: Option<EditorOverlay> = None;
    let mut search_overlay: Option<SearchOverlay> = None;
    let mut bookmarks_overlay: Option<BookmarksOverlay> = None;
    let mut status_msg = panes[0]
        .as_ref()
        .and_then(|p| p.space_hint(lang))
        .unwrap_or_default();

    let mut frame = String::with_capacity(32 * 1024);
    // Bytes moved to the trash or deleted in this session (minus undone trash moves), for the
    // thank-you line on exit.
    let mut session_cleaned: u64 = 0;

    loop {
        let (cols, rows) = terminal_size();
        let side_by_side = split_mode.is_side_by_side(cols);
        let single_list_h = rows.saturating_sub(6).max(4);
        let (pane0_h, pane1_h) = if dual_pane && !side_by_side {
            let avail = rows.saturating_sub(4).max(8);
            let top_h = (avail / 2).saturating_sub(2).max(2);
            let bot_h = (avail.saturating_sub(top_h + 2)).saturating_sub(2).max(2);
            (top_h, bot_h)
        } else {
            (single_list_h, single_list_h)
        };
        let active_list_h = if active_pane == 0 { pane0_h } else { pane1_h };

        // 1. Eingebauter Notepad-Editor (`e` / `F4`) mit Strg+C/V/X/S/Z/F + Alt+↑/↓ Multi-Zeilen!
        if let Some(ed) = &mut editor_overlay {
            let text_h = rows.saturating_sub(4).max(4);
            if ed.doc.cursor_row < ed.scroll_row {
                ed.scroll_row = ed.doc.cursor_row;
            } else if ed.doc.cursor_row >= ed.scroll_row + text_h {
                ed.scroll_row = ed.doc.cursor_row + 1 - text_h;
            }
            let gutter_w = if editor_line_numbers { 7 } else { 0 };
            let text_w = cols.saturating_sub(gutter_w).max(20);
            if editor_word_wrap {
                // Umbruch: kein horizontales Scrollen; vertikal so weit scrollen, bis
                // das Cursor-Segment auf dem Bildschirm liegt.
                ed.scroll_col = 0;
                loop {
                    let vis = editor_visual_rows(ed, text_w, text_h, true);
                    let cur_r = ed.doc.cursor_row;
                    let cur_c = ed.doc.cursor_col.min(ed.doc.line_char_len(cur_r));
                    let visible = vis
                        .iter()
                        .any(|&(r, s, e, last)| r == cur_r && cur_c >= s && (cur_c < e || last));
                    if visible || ed.scroll_row >= cur_r {
                        break;
                    }
                    ed.scroll_row += 1;
                }
            } else if ed.doc.cursor_col < ed.scroll_col {
                ed.scroll_col = ed.doc.cursor_col;
            } else if ed.doc.cursor_col >= ed.scroll_col + text_w {
                ed.scroll_col = ed.doc.cursor_col + 1 - text_w;
            }

            draw_editor_frame(
                &mut frame,
                ed,
                cols,
                rows,
                lang,
                editor_line_numbers,
                editor_word_wrap,
            );
            let mut out = io::stdout().lock();
            let _ = out.write_all(frame.as_bytes());
            let _ = out.flush();
            drop(out);

            let Some(ev) = read_event() else {
                return Ok(());
            };

            if ed.confirm_quit {
                match ev {
                    InputEvent::Char('s')
                    | InputEvent::Char('S')
                    | InputEvent::Char('y')
                    | InputEvent::Char('j') => match ed.doc.save() {
                        Ok(()) => {
                            let saved_path = ed.doc.path.clone();
                            let refresh_parent = ed.parent_dir_id;
                            status_msg = if lang == Lang::De {
                                format!("Gespeichert: {}", saved_path.display())
                            } else {
                                format!("Saved: {}", saved_path.display())
                            };
                            editor_overlay = None;
                            if let Some(pid) = refresh_parent {
                                if let Some(p) = panes[active_pane].as_mut() {
                                    let _ = p.vm.dispatch(Command::RefreshSubtree {
                                        id: pid,
                                        options: scan_opts.clone(),
                                    });
                                }
                            }
                            if let Some(par) = saved_path.parent() {
                                if let Some(other) = panes[1 - active_pane].as_mut() {
                                    other.refresh_dir_if_in_tree(par, &scan_opts);
                                }
                            }
                        }
                        Err(e) => {
                            ed.message = e;
                            ed.confirm_quit = false;
                        }
                    },
                    InputEvent::Char('n') | InputEvent::Char('N') => {
                        editor_overlay = None;
                        status_msg = if lang == Lang::De {
                            "Änderungen verworfen.".into()
                        } else {
                            "Changes discarded.".into()
                        };
                    }
                    InputEvent::Esc => {
                        ed.confirm_quit = false;
                    }
                    _ => {}
                }
                continue;
            }

            if ed.find_mode {
                match ev {
                    InputEvent::Esc => {
                        ed.find_mode = false;
                    }
                    InputEvent::Enter | InputEvent::CtrlF => {
                        let found = ed.doc.find_next(&ed.find_query);
                        ed.message = if found {
                            if lang == Lang::De {
                                format!("Treffer: „{}“", ed.find_query)
                            } else {
                                format!("Found: \"{}\"", ed.find_query)
                            }
                        } else if lang == Lang::De {
                            format!("Nicht gefunden: „{}“", ed.find_query)
                        } else {
                            format!("Not found: \"{}\"", ed.find_query)
                        };
                        if ev == InputEvent::Enter {
                            ed.find_mode = false;
                        }
                    }
                    InputEvent::Backspace => {
                        ed.find_query.pop();
                    }
                    InputEvent::Char(ch) => {
                        ed.find_query.push(ch);
                    }
                    InputEvent::Paste(s) => {
                        ed.find_query.push_str(s.lines().next().unwrap_or(""));
                    }
                    _ => {}
                }
                continue;
            }

            ed.message.clear();
            match ev {
                InputEvent::Esc => {
                    if ed.doc.is_multi_cursor() {
                        ed.doc.clear_multi_cursor();
                    } else if ed.doc.selection.is_some() {
                        ed.doc.selection = None;
                    } else if ed.doc.dirty {
                        ed.confirm_quit = true;
                    } else {
                        let refresh_parent = ed.parent_dir_id;
                        let saved_path = ed.doc.path.clone();
                        editor_overlay = None;
                        if let Some(pid) = refresh_parent {
                            if let Some(p) = panes[active_pane].as_mut() {
                                let _ = p.vm.dispatch(Command::RefreshSubtree {
                                    id: pid,
                                    options: scan_opts.clone(),
                                });
                            }
                        }
                        if let Some(par) = saved_path.parent() {
                            if let Some(other) = panes[1 - active_pane].as_mut() {
                                other.refresh_dir_if_in_tree(par, &scan_opts);
                            }
                        }
                    }
                }
                InputEvent::CtrlQ | InputEvent::F10 => {
                    if ed.doc.dirty {
                        ed.confirm_quit = true;
                    } else {
                        let refresh_parent = ed.parent_dir_id;
                        editor_overlay = None;
                        if let Some(pid) = refresh_parent {
                            if let Some(p) = panes[active_pane].as_mut() {
                                let _ = p.vm.dispatch(Command::RefreshSubtree {
                                    id: pid,
                                    options: scan_opts.clone(),
                                });
                            }
                        }
                    }
                }
                InputEvent::CtrlS => match ed.doc.save() {
                    Ok(()) => {
                        ed.message = if lang == Lang::De {
                            "Gespeichert!".into()
                        } else {
                            "Saved!".into()
                        };
                    }
                    Err(e) => ed.message = e,
                },
                InputEvent::CtrlC => {
                    let copied = ed.doc.copy_text();
                    clipboard_copy(&copied, &mut internal_clipboard);
                    ed.message = if lang == Lang::De {
                        format!("Kopiert ({} Zeichen)", copied.chars().count())
                    } else {
                        format!("Copied ({} chars)", copied.chars().count())
                    };
                }
                InputEvent::CtrlX => {
                    if let Some(cut) = ed.doc.cut_text() {
                        clipboard_copy(&cut, &mut internal_clipboard);
                        ed.message = if lang == Lang::De {
                            "Ausgeschnitten".into()
                        } else {
                            "Cut".into()
                        };
                    }
                }
                InputEvent::CtrlV => {
                    let txt = clipboard_paste(&internal_clipboard);
                    if !txt.is_empty() {
                        ed.doc.insert_str(&txt);
                    }
                }
                InputEvent::Paste(txt) => {
                    ed.doc.insert_str(&txt);
                }
                InputEvent::CtrlA => {
                    ed.doc.select_all();
                }
                InputEvent::CtrlZ => {
                    if !ed.doc.undo() {
                        ed.message = if lang == Lang::De {
                            "Nichts rückgängig zu machen.".into()
                        } else {
                            "Nothing to undo.".into()
                        };
                    }
                }
                InputEvent::CtrlY => {
                    if !ed.doc.redo() {
                        ed.message = if lang == Lang::De {
                            "Nichts wiederherzustellen.".into()
                        } else {
                            "Nothing to redo.".into()
                        };
                    }
                }
                InputEvent::CtrlF => {
                    ed.find_mode = true;
                }
                InputEvent::F2 => {
                    editor_line_numbers = !editor_line_numbers;
                    let _ = save_shared_settings_patch(&SharedSettingsPatch {
                        editor_line_numbers: Some(editor_line_numbers),
                        ..Default::default()
                    });
                    ed.message = match (editor_line_numbers, lang) {
                        (true, Lang::De) => "Zeilennummern: An".into(),
                        (false, Lang::De) => "Zeilennummern: Aus".into(),
                        (true, Lang::En) => "Line numbers: On".into(),
                        (false, Lang::En) => "Line numbers: Off".into(),
                    };
                }
                InputEvent::AltUp => ed.doc.extend_multi_cursor_up(),
                InputEvent::AltDown => ed.doc.extend_multi_cursor_down(),
                InputEvent::Up => ed.doc.move_up(false),
                InputEvent::Down => ed.doc.move_down(false),
                InputEvent::Left => ed.doc.move_left(false),
                InputEvent::Right => ed.doc.move_right(false),
                InputEvent::Home => ed.doc.move_home(false),
                InputEvent::End => ed.doc.move_end(false),
                InputEvent::ShiftUp => ed.doc.move_up(true),
                InputEvent::ShiftDown => ed.doc.move_down(true),
                InputEvent::ShiftLeft => ed.doc.move_left(true),
                InputEvent::ShiftRight => ed.doc.move_right(true),
                InputEvent::ShiftHome => ed.doc.move_home(true),
                InputEvent::ShiftEnd => ed.doc.move_end(true),
                InputEvent::PageUp => ed.doc.page_up(text_h.saturating_sub(2), false),
                InputEvent::PageDown => ed.doc.page_down(text_h.saturating_sub(2), false),
                InputEvent::MouseWheelUp => {
                    ed.scroll_row = ed.scroll_row.saturating_sub(3);
                }
                InputEvent::MouseWheelDown => {
                    ed.scroll_row = (ed.scroll_row + 3).min(ed.doc.lines.len().saturating_sub(1));
                }
                InputEvent::F3 => {
                    editor_word_wrap = !editor_word_wrap;
                    let _ = save_shared_settings_patch(&SharedSettingsPatch {
                        editor_word_wrap: Some(editor_word_wrap),
                        ..Default::default()
                    });
                    ed.message = match (editor_word_wrap, lang) {
                        (true, Lang::De) => "Zeilenumbruch: An (F3)".into(),
                        (false, Lang::De) => "Zeilenumbruch: Aus (F3)".into(),
                        (true, Lang::En) => "Word wrap: On (F3)".into(),
                        (false, Lang::En) => "Word wrap: Off (F3)".into(),
                    };
                }
                InputEvent::MouseClick { col, row } => {
                    if row >= 2 && row < 2 + text_h {
                        let vis = editor_visual_rows(ed, text_w, text_h, editor_word_wrap);
                        if let Some(&(target_row, seg_start, seg_end, last)) = vis.get(row - 2) {
                            let mut target_col = seg_start + col.saturating_sub(gutter_w + 1);
                            if !last {
                                target_col = target_col.min(seg_end.saturating_sub(1));
                            }
                            ed.doc.set_cursor(target_row, target_col, false);
                        }
                    }
                }
                InputEvent::Enter => ed.doc.insert_newline(),
                InputEvent::TabKey => ed.doc.insert_char('\t'),
                InputEvent::Backspace => ed.doc.backspace(),
                InputEvent::Delete => ed.doc.delete_forward(),
                InputEvent::Char(ch) => ed.doc.insert_char(ch),
                _ => {}
            }
            continue;
        }

        // 2. TUI-Einstellungen (`F2` / `,`) – inkl. 5 modular abschaltbarer MC-Funktionsgruppen!
        if let Some(set_ov) = &mut settings_overlay {
            if target_prompt.is_none() {
                let item_count = 14 + move_targets.len().max(1);
                if set_ov.cursor >= item_count {
                    set_ov.cursor = item_count.saturating_sub(1);
                }
                let body_h = rows.saturating_sub(3).max(4);
                if set_ov.cursor < set_ov.scroll {
                    set_ov.scroll = set_ov.cursor;
                } else if set_ov.cursor >= set_ov.scroll + body_h {
                    set_ov.scroll = set_ov.cursor + 1 - body_h;
                }
                draw_settings_frame(
                    &mut frame,
                    set_ov,
                    &default_mode,
                    lang,
                    heatmap,
                    ctrl_c_copy,
                    editor_line_numbers,
                    audit_log_enabled,
                    default_sort,
                    start_split,
                    mc_features,
                    &move_targets,
                    active_move_target,
                    &status_msg,
                    cols,
                    rows,
                );
                let mut out = io::stdout().lock();
                let _ = out.write_all(frame.as_bytes());
                let _ = out.flush();
                drop(out);

                let Some(ev) = read_event() else {
                    return Ok(());
                };
                let mut changed = false;
                match ev {
                    InputEvent::Esc | InputEvent::Char('q') | InputEvent::F2 => {
                        settings_overlay = None;
                    }
                    InputEvent::CtrlC if !ctrl_c_copy => break,
                    InputEvent::Up | InputEvent::Char('k') | InputEvent::MouseWheelUp => {
                        set_ov.cursor = set_ov.cursor.saturating_sub(1);
                    }
                    InputEvent::Down | InputEvent::Char('j') | InputEvent::MouseWheelDown => {
                        if set_ov.cursor + 1 < item_count {
                            set_ov.cursor += 1;
                        }
                    }
                    InputEvent::Enter
                    | InputEvent::Right
                    | InputEvent::Left
                    | InputEvent::Char(' ') => {
                        match set_ov.cursor {
                            0 => {
                                default_mode = match default_mode.as_str() {
                                    "auto" => "gui".into(),
                                    "gui" => "tui".into(),
                                    _ => "auto".into(),
                                };
                                changed = true;
                            }
                            1 => {
                                lang = if lang == Lang::De { Lang::En } else { Lang::De };
                                changed = true;
                            }
                            2 => {
                                heatmap = heatmap.next();
                                changed = true;
                            }
                            3 => {
                                ctrl_c_copy = !ctrl_c_copy;
                                changed = true;
                            }
                            4 => {
                                editor_line_numbers = !editor_line_numbers;
                                changed = true;
                            }
                            5 => {
                                audit_log_enabled = !audit_log_enabled;
                                ActionLog::set_persistent(audit_log_enabled);
                                changed = true;
                            }
                            6 => {
                                default_sort = default_sort.next();
                                for p in panes.iter_mut().flatten() {
                                    let _ = p.vm.dispatch(default_sort.command(p.vm.size_mode()));
                                }
                                changed = true;
                            }
                            7 => {
                                start_split = !start_split;
                                changed = true;
                            }
                            8 => {
                                // 1-Klick-Profil: Alle aus (Minimal) <-> Alle 5 an (MC-Profi)
                                mc_features = if mc_features.any_enabled() {
                                    McFeatures::minimal()
                                } else {
                                    McFeatures::all()
                                };
                                changed = true;
                            }
                            9 => {
                                mc_features.file_ops = !mc_features.file_ops;
                                changed = true;
                            }
                            10 => {
                                mc_features.search_filter = !mc_features.search_filter;
                                changed = true;
                            }
                            11 => {
                                mc_features.batch_select = !mc_features.batch_select;
                                changed = true;
                            }
                            12 => {
                                mc_features.shell_tools = !mc_features.shell_tools;
                                changed = true;
                            }
                            13 => {
                                mc_features.pro_extras = !mc_features.pro_extras;
                                changed = true;
                            }
                            idx => {
                                let slot = idx - 14;
                                if slot < move_targets.len() {
                                    active_move_target = slot;
                                    changed = true;
                                } else {
                                    target_prompt = Some(TargetPrompt {
                                        input: path.to_string_lossy().into_owned(),
                                        pending: PendingAfterTarget::AddInSettings,
                                    });
                                }
                            }
                        }
                    }
                    InputEvent::Char('a') | InputEvent::Char('A') => {
                        target_prompt = Some(TargetPrompt {
                            input: path.to_string_lossy().into_owned(),
                            pending: PendingAfterTarget::AddInSettings,
                        });
                    }
                    InputEvent::Char('d') | InputEvent::Delete | InputEvent::Backspace => {
                        if set_ov.cursor == 5 {
                            match ActionLog::clear() {
                                Ok(()) => {
                                    status_msg = if lang == Lang::De {
                                        "Aktions-Protokoll gelöscht.".into()
                                    } else {
                                        "Action log cleared.".into()
                                    };
                                }
                                Err(e) => status_msg = e,
                            }
                        } else if set_ov.cursor >= 14 {
                            let slot = set_ov.cursor - 14;
                            if slot < move_targets.len() {
                                move_targets.remove(slot);
                                if move_targets.is_empty() {
                                    active_move_target = 0;
                                } else if active_move_target >= move_targets.len() {
                                    active_move_target = move_targets.len() - 1;
                                }
                                changed = true;
                            }
                        }
                    }
                    _ => {}
                }
                if changed {
                    let _ = save_shared_settings_patch(&SharedSettingsPatch {
                        default_mode: Some(&default_mode),
                        lang: Some(lang.as_config_str()),
                        heatmap_preset: Some(heatmap.as_config_str()),
                        ctrl_c_copy: Some(ctrl_c_copy),
                        editor_line_numbers: Some(editor_line_numbers),
                        audit_log_enabled: Some(audit_log_enabled),
                        default_sort: Some(default_sort.as_str()),
                        start_split: Some(start_split),
                        mc_features: Some(mc_features),
                        move_targets: Some(&move_targets),
                        active_move_target: Some(active_move_target),
                        ..Default::default()
                    });
                }
                continue;
            }
        }

        // 2b. RAM-Baumsuche Ergebnis-Overlay (`f`)
        if let Some(sov) = &mut search_overlay {
            let view_h = rows.saturating_sub(3).max(4);
            if sov.cursor < sov.scroll {
                sov.scroll = sov.cursor;
            } else if sov.cursor >= sov.scroll + view_h {
                sov.scroll = sov.cursor + 1 - view_h;
            }
            draw_search_frame(&mut frame, sov, cols, rows, lang);
            let mut out = io::stdout().lock();
            let _ = out.write_all(frame.as_bytes());
            let _ = out.flush();
            drop(out);

            let Some(ev) = read_event() else {
                return Ok(());
            };
            match ev {
                InputEvent::Esc | InputEvent::Char('q') => {
                    search_overlay = None;
                }
                InputEvent::CtrlC if !ctrl_c_copy => break,
                InputEvent::Up | InputEvent::Char('k') | InputEvent::MouseWheelUp => {
                    sov.cursor = sov.cursor.saturating_sub(1);
                }
                InputEvent::Down | InputEvent::Char('j') | InputEvent::MouseWheelDown => {
                    if sov.cursor + 1 < sov.results.len() {
                        sov.cursor += 1;
                    }
                }
                InputEvent::PageUp => {
                    sov.cursor = sov.cursor.saturating_sub(view_h.saturating_sub(2));
                }
                InputEvent::PageDown => {
                    sov.cursor = (sov.cursor + view_h.saturating_sub(2))
                        .min(sov.results.len().saturating_sub(1));
                }
                InputEvent::Enter => {
                    if let Some((nid, _, hit_path)) = sov.results.get(sov.cursor).cloned() {
                        if let Some(pane) = panes[active_pane].as_mut() {
                            pane.marked.clear();
                            pane.tab = Tab::Details;
                            let _ = pane.vm.dispatch(Command::RevealNode(nid));
                            if let Some(pos) =
                                pane.vm.visible_rows().iter().position(|r| r.id == nid)
                            {
                                pane.cursor = pos;
                            }
                        }
                        status_msg = format!("-> {}", hit_path.display());
                    }
                    search_overlay = None;
                }
                _ => {}
            }
            continue;
        }

        // 2c. Lesezeichen-Overlay (`b` / `Strg+\`)
        if let Some(bov) = &mut bookmarks_overlay {
            if target_prompt.is_none() {
                if !bookmarks.is_empty() && bov.cursor >= bookmarks.len() {
                    bov.cursor = bookmarks.len() - 1;
                }
                draw_bookmarks_frame(&mut frame, bov, &bookmarks, cols, rows, lang);
                let mut out = io::stdout().lock();
                let _ = out.write_all(frame.as_bytes());
                let _ = out.flush();
                drop(out);

                let Some(ev) = read_event() else {
                    return Ok(());
                };
                match ev {
                    InputEvent::Esc | InputEvent::Char('q') | InputEvent::CtrlBackslash => {
                        bookmarks_overlay = None;
                    }
                    InputEvent::CtrlC if !ctrl_c_copy => break,
                    InputEvent::Up | InputEvent::Char('k') | InputEvent::MouseWheelUp => {
                        bov.cursor = bov.cursor.saturating_sub(1);
                    }
                    InputEvent::Down | InputEvent::Char('j') | InputEvent::MouseWheelDown => {
                        if bov.cursor + 1 < bookmarks.len() {
                            bov.cursor += 1;
                        }
                    }
                    InputEvent::Enter => {
                        if let Some(bm) = bookmarks.get(bov.cursor).cloned() {
                            if bm.path.is_dir() {
                                match PaneState::scan(bm.path.clone(), &scan_opts, default_sort) {
                                    Ok(np) => {
                                        panes[active_pane] = Some(np);
                                        status_msg = format!("-> {}", bm.path.display());
                                    }
                                    Err(e) => {
                                        status_msg = format!(
                                            "{}: {e}",
                                            if lang == Lang::De {
                                                "Scan-Fehler"
                                            } else {
                                                "Scan error"
                                            }
                                        )
                                    }
                                }
                            } else {
                                status_msg = format!(
                                    "{}: {}",
                                    if lang == Lang::De {
                                        "Ordner fehlt"
                                    } else {
                                        "Folder missing"
                                    },
                                    bm.path.display()
                                );
                            }
                            bookmarks_overlay = None;
                        }
                    }
                    InputEvent::Char('a') | InputEvent::Char('A') => {
                        let cur_dir = panes[active_pane].as_mut().unwrap().current_dir_path();
                        if cur_dir.is_dir() {
                            let bm =
                                MoveTarget::new(MoveTarget::default_label_for(&cur_dir), cur_dir);
                            if !bookmarks.iter().any(|x| x.path == bm.path) {
                                bookmarks.push(bm.clone());
                                let _ = save_shared_settings_patch(&SharedSettingsPatch {
                                    bookmarks: Some(&bookmarks),
                                    ..Default::default()
                                });
                                status_msg = if lang == Lang::De {
                                    format!("Lesezeichen gespeichert: {}", bm.label)
                                } else {
                                    format!("Bookmark saved: {}", bm.label)
                                };
                            }
                        }
                    }
                    InputEvent::Char('d') | InputEvent::Delete | InputEvent::Backspace
                        if bov.cursor < bookmarks.len() =>
                    {
                        bookmarks.remove(bov.cursor);
                        let _ = save_shared_settings_patch(&SharedSettingsPatch {
                            bookmarks: Some(&bookmarks),
                            ..Default::default()
                        });
                    }
                    _ => {}
                }
                continue;
            }
        }

        if show_help {
            draw_help_frame(&mut frame, cols, rows, lang, mc_features);
            let mut out = io::stdout().lock();
            let _ = out.write_all(frame.as_bytes());
            let _ = out.flush();
            drop(out);
            let Some(ev) = read_event() else {
                return Ok(());
            };
            if ev == InputEvent::CtrlC && !ctrl_c_copy {
                break;
            }
            show_help = false;
            continue;
        }

        if let Some(ov) = &mut preview_overlay {
            draw_preview_frame(&mut frame, ov, cols, rows, lang, editor_line_numbers);
            let mut out = io::stdout().lock();
            let _ = out.write_all(frame.as_bytes());
            let _ = out.flush();
            drop(out);

            let Some(ev) = read_event() else {
                return Ok(());
            };
            let max_lines = preview_total_lines(&ov.preview);
            let view_h = rows.saturating_sub(4).max(3);
            let max_scroll = max_lines.saturating_sub(view_h);
            match ev {
                InputEvent::CtrlC if !ctrl_c_copy => break,
                InputEvent::Esc
                | InputEvent::F3
                | InputEvent::F10
                | InputEvent::Char('q')
                | InputEvent::Char('Q')
                | InputEvent::Char('v')
                | InputEvent::Char(' ')
                | InputEvent::Enter => {
                    preview_overlay = None;
                }
                InputEvent::F2 => {
                    editor_line_numbers = !editor_line_numbers;
                    let _ = save_shared_settings_patch(&SharedSettingsPatch {
                        editor_line_numbers: Some(editor_line_numbers),
                        ..Default::default()
                    });
                }
                InputEvent::Char('e') | InputEvent::F4 => {
                    let p = ov.preview.path.clone();
                    let pid = panes[active_pane]
                        .as_ref()
                        .and_then(|pane| pane.vm.store())
                        .and_then(|s| p.parent().and_then(|par| s.find_node_by_path(par)));
                    match EditorDoc::open(&p) {
                        Ok(doc) => {
                            preview_overlay = None;
                            editor_overlay = Some(EditorOverlay {
                                doc,
                                scroll_row: 0,
                                scroll_col: 0,
                                parent_dir_id: pid,
                                find_mode: false,
                                find_query: String::new(),
                                confirm_quit: false,
                                message: String::new(),
                            });
                        }
                        Err(e) => {
                            status_msg = e;
                            preview_overlay = None;
                        }
                    }
                }
                InputEvent::Up | InputEvent::Char('k') | InputEvent::MouseWheelUp => {
                    ov.scroll = ov.scroll.saturating_sub(1);
                }
                InputEvent::Down | InputEvent::Char('j') | InputEvent::MouseWheelDown => {
                    ov.scroll = (ov.scroll + 1).min(max_scroll);
                }
                InputEvent::PageUp => {
                    ov.scroll = ov.scroll.saturating_sub(view_h.saturating_sub(2));
                }
                InputEvent::PageDown => {
                    ov.scroll = (ov.scroll + view_h.saturating_sub(2)).min(max_scroll);
                }
                InputEvent::Home | InputEvent::Char('g') => {
                    ov.scroll = 0;
                }
                InputEvent::End | InputEvent::Char('G') => {
                    ov.scroll = max_scroll;
                }
                InputEvent::Char('o') => match open_external_detached(&ov.preview.path) {
                    Ok(()) => {
                        status_msg = if lang == Lang::De {
                            "Extern geöffnet.".into()
                        } else {
                            "Opened externally.".into()
                        };
                        preview_overlay = None;
                    }
                    Err(e) => {
                        status_msg = e;
                        preview_overlay = None;
                    }
                },
                _ => {}
            }
            continue;
        }

        if let Some(p0) = panes[0].as_mut() {
            p0.sync_caches();
            p0.clamp_view(pane0_h);
        }
        if dual_pane {
            if let Some(p1) = panes[1].as_mut() {
                p1.sync_caches();
                p1.clamp_view(pane1_h);
            }
        }

        // A confirmation applies only to the same objects the prompt was drawn for.
        let pending_files = confirm.as_ref().and_then(|mode| {
            let ids = match mode {
                ConfirmMode::Trash(ids)
                | ConfirmMode::Permanent(ids)
                | ConfirmMode::Move(ids, _)
                | ConfirmMode::Copy(ids, _) => ids,
            };
            let store = panes[active_pane].as_ref()?.vm.store()?;
            ids.iter()
                .map(|&id| {
                    let path = store.full_path(id);
                    let stamp = dirsize_core::snapshot::stamp(&path).ok()?;
                    Some((path, stamp))
                })
                .collect::<Option<Vec<_>>>()
        });

        if dual_pane && panes[1].is_some() {
            let (left_slice, right_slice) = panes.split_at_mut(1);
            let left_p = left_slice[0].as_mut().unwrap();
            let right_p = right_slice[0].as_mut().unwrap();
            draw_dual_frame(
                &mut frame,
                left_p,
                right_p,
                active_pane,
                side_by_side,
                cols,
                pane0_h,
                pane1_h,
                lang,
                heatmap,
                mc_features,
                confirm.as_ref(),
                target_prompt.as_ref(),
                &status_msg,
            );
        } else {
            let pane = panes[0].as_mut().unwrap();
            draw_frame(
                &mut frame,
                pane,
                cols,
                single_list_h,
                lang,
                heatmap,
                mc_features,
                confirm.as_ref(),
                target_prompt.as_ref(),
                &move_targets,
                active_move_target,
                &status_msg,
            );
        }

        let mut out = io::stdout().lock();
        let _ = out.write_all(frame.as_bytes());
        let _ = out.flush();
        drop(out);

        let Some(ev) = read_event() else {
            return Ok(());
        };

        // Direkt-Eingabe für Zielverzeichnis (`z`), Neuer Ordner (`F7` Mkdir) oder Verzeichniswechsel (`p`)
        if let Some(tp) = &mut target_prompt {
            match ev {
                InputEvent::Esc => {
                    target_prompt = None;
                    status_msg = if lang == Lang::De {
                        "Eingabe abgebrochen.".into()
                    } else {
                        "Input cancelled.".into()
                    };
                }
                InputEvent::Backspace => {
                    tp.input.pop();
                }
                InputEvent::Char(ch) => {
                    tp.input.push(ch);
                }
                InputEvent::Paste(s) => {
                    tp.input.push_str(s.lines().next().unwrap_or("").trim());
                }
                InputEvent::CtrlV => {
                    let txt = clipboard_paste(&internal_clipboard);
                    tp.input.push_str(txt.lines().next().unwrap_or("").trim());
                }
                InputEvent::Enter => {
                    let raw = tp.input.trim().to_string();
                    let pending = tp.pending.clone();

                    if matches!(
                        pending,
                        PendingAfterTarget::TopExport | PendingAfterTarget::TopFilter
                    ) {
                        let pane = panes[active_pane].as_mut().unwrap();
                        let result = if matches!(pending, PendingAfterTarget::TopFilter) {
                            pane.set_top_filter(raw.clone())
                                .map(|_| format!("Top · {} · {}", pane.top_files_cache.len(), raw))
                        } else if raw.is_empty() {
                            Ok(String::new())
                        } else {
                            pane.export_top(&expand_tilde_path(&raw), lang)
                                .map(|_| format!("Export · {raw}"))
                        };
                        match result {
                            Ok(msg) => {
                                status_msg = msg;
                                target_prompt = None;
                            }
                            Err(e) => {
                                status_msg = e;
                                target_prompt = None;
                            }
                        }
                        continue;
                    }
                    // Live-Filter erlaubt auch leere Eingabe (= Filter zurücksetzen!)
                    if matches!(pending, PendingAfterTarget::Filter) {
                        target_prompt = None;
                        if let Some(pane) = panes[active_pane].as_mut() {
                            let _ = pane.vm.dispatch(Command::SetFilter(raw.clone()));
                            pane.cursor = 0;
                            pane.scroll = 0;
                        }
                        status_msg = if raw.is_empty() {
                            if lang == Lang::De {
                                "Filter zurückgesetzt.".into()
                            } else {
                                "Filter cleared.".into()
                            }
                        } else {
                            format!(
                                "Filter: {raw} ({})",
                                if lang == Lang::De {
                                    "Esc = Aus"
                                } else {
                                    "Esc = off"
                                }
                            )
                        };
                        continue;
                    }

                    if raw.is_empty() {
                        target_prompt = None;
                        continue;
                    }

                    match pending {
                        PendingAfterTarget::Mkdir(parent_dir) => {
                            let new_dir = if std::path::Path::new(&raw).is_absolute() {
                                PathBuf::from(&raw)
                            } else {
                                parent_dir.join(&raw)
                            };
                            let existed = new_dir.exists();
                            match std::fs::create_dir_all(&new_dir) {
                                Ok(()) => {
                                    target_prompt = None;
                                    if !existed {
                                        let _ = ActionLog::append(&ActionLogEntry::now(
                                            ActionKind::Mkdir,
                                            0,
                                            1,
                                            new_dir.clone(),
                                            None,
                                        ));
                                    }
                                    if let Some(pane) = panes[active_pane].as_mut() {
                                        pane.refresh_dir_if_in_tree(&parent_dir, &scan_opts);
                                        if let Some(nid) = pane
                                            .vm
                                            .store()
                                            .and_then(|s| s.find_node_by_path(&new_dir))
                                        {
                                            let _ = pane.vm.dispatch(Command::RevealNode(nid));
                                            if let Some(pos) = pane
                                                .vm
                                                .visible_rows()
                                                .iter()
                                                .position(|r| r.id == nid)
                                            {
                                                pane.cursor = pos;
                                            }
                                        }
                                    }
                                    if dual_pane {
                                        if let Some(other) = panes[1 - active_pane].as_mut() {
                                            other.refresh_dir_if_in_tree(&parent_dir, &scan_opts);
                                        }
                                    }
                                    status_msg = if lang == Lang::De {
                                        format!("Ordner angelegt: {}", new_dir.display())
                                    } else {
                                        format!("Folder created: {}", new_dir.display())
                                    };
                                }
                                Err(e) => {
                                    status_msg = format!(
                                        "{}: {e}",
                                        if lang == Lang::De {
                                            "Mkdir-Fehler"
                                        } else {
                                            "Mkdir error"
                                        }
                                    )
                                }
                            }
                            continue;
                        }
                        PendingAfterTarget::Rename(src_path) => {
                            match rename_entry(&src_path, &raw) {
                                Ok(new_path) => {
                                    target_prompt = None;
                                    let _ = ActionLog::append(&ActionLogEntry::now(
                                        ActionKind::Rename,
                                        0,
                                        1,
                                        src_path.clone(),
                                        Some(new_path.clone()),
                                    ));
                                    if let Some(par) = src_path.parent() {
                                        if let Some(pane) = panes[active_pane].as_mut() {
                                            pane.refresh_dir_if_in_tree(par, &scan_opts);
                                            if let Some(nid) = pane
                                                .vm
                                                .store()
                                                .and_then(|s| s.find_node_by_path(&new_path))
                                            {
                                                let _ = pane.vm.dispatch(Command::RevealNode(nid));
                                                if let Some(pos) = pane
                                                    .vm
                                                    .visible_rows()
                                                    .iter()
                                                    .position(|r| r.id == nid)
                                                {
                                                    pane.cursor = pos;
                                                }
                                            }
                                        }
                                        if dual_pane {
                                            if let Some(other) = panes[1 - active_pane].as_mut() {
                                                other.refresh_dir_if_in_tree(par, &scan_opts);
                                            }
                                        }
                                    }
                                    status_msg = if lang == Lang::De {
                                        format!("Umbenannt -> {}", new_path.display())
                                    } else {
                                        format!("Renamed -> {}", new_path.display())
                                    };
                                }
                                Err(e) => status_msg = e,
                            }
                            continue;
                        }
                        PendingAfterTarget::NewFile(parent_dir) => {
                            let target_file = if std::path::Path::new(&raw).is_absolute() {
                                PathBuf::from(&raw)
                            } else {
                                parent_dir.join(&raw)
                            };
                            target_prompt = None;
                            if !target_file.exists() {
                                if let Some(par) = target_file.parent() {
                                    let _ = std::fs::create_dir_all(par);
                                }
                                if let Err(e) = std::fs::File::create_new(&target_file) {
                                    status_msg = format!(
                                        "{}: {e}",
                                        if lang == Lang::De {
                                            "Datei-Fehler"
                                        } else {
                                            "File error"
                                        }
                                    );
                                    continue;
                                }
                            }
                            let pid = panes[active_pane].as_mut().and_then(|p| {
                                if let Some(par) = target_file.parent() {
                                    p.refresh_dir_if_in_tree(par, &scan_opts);
                                }
                                target_file.parent().and_then(|par| {
                                    p.vm.store().and_then(|s| s.find_node_by_path(par))
                                })
                            });
                            match EditorDoc::open(&target_file) {
                                Ok(doc) => {
                                    editor_overlay = Some(EditorOverlay {
                                        doc,
                                        scroll_row: 0,
                                        scroll_col: 0,
                                        parent_dir_id: pid,
                                        find_mode: false,
                                        find_query: String::new(),
                                        confirm_quit: false,
                                        message: String::new(),
                                    });
                                }
                                Err(e) => status_msg = e,
                            }
                            continue;
                        }
                        PendingAfterTarget::TreeSearch => {
                            target_prompt = None;
                            let hits: Vec<(NodeId, u64, PathBuf)> = panes[active_pane]
                                .as_ref()
                                .and_then(|p| p.vm.store())
                                .map(|store| {
                                    search_store(store, &raw, 300)
                                        .into_iter()
                                        .filter_map(|id| {
                                            let sz = store.get(id)?.allocated_size;
                                            Some((id, sz, store.full_path(id)))
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            if hits.is_empty() {
                                status_msg = if lang == Lang::De {
                                    format!("Keine Treffer für „{raw}“.")
                                } else {
                                    format!("No matches for \"{raw}\".")
                                };
                            } else {
                                search_overlay = Some(SearchOverlay {
                                    query: raw,
                                    results: hits,
                                    cursor: 0,
                                    scroll: 0,
                                });
                            }
                            continue;
                        }
                        PendingAfterTarget::SelectPattern(select_on) => {
                            target_prompt = None;
                            let mut count = 0usize;
                            if let Some(pane) = panes[active_pane].as_mut() {
                                let rows_snap = pane.vm.visible_rows().to_vec();
                                if let Some(store) = pane.vm.store() {
                                    for r in rows_snap {
                                        if r.id == NodeId::ROOT {
                                            continue;
                                        }
                                        let nm = store.name_lossy(r.id);
                                        if wildcard_match(&raw, &nm) {
                                            if select_on {
                                                if pane.marked.insert(r.id) {
                                                    count += 1;
                                                }
                                            } else if pane.marked.remove(&r.id) {
                                                count += 1;
                                            }
                                        }
                                    }
                                }
                            }
                            status_msg = match (select_on, lang) {
                                (true, Lang::De) => {
                                    format!("Muster „{raw}“: {count} markiert.")
                                }
                                (false, Lang::De) => {
                                    format!("Muster „{raw}“: {count} abgewählt.")
                                }
                                (true, Lang::En) => {
                                    format!("Pattern \"{raw}\": {count} marked.")
                                }
                                (false, Lang::En) => {
                                    format!("Pattern \"{raw}\": {count} unmarked.")
                                }
                            };
                            continue;
                        }
                        PendingAfterTarget::ShellCmd(work_dir) => {
                            target_prompt = None;
                            let cmd_str = raw.clone();
                            let is_de = lang == Lang::De;
                            guard.suspend_and_run(|| {
                                #[cfg(windows)]
                                let _ = ProcessCommand::new("cmd")
                                    .arg("/C")
                                    .arg(&cmd_str)
                                    .current_dir(&work_dir)
                                    .status();
                                #[cfg(not(windows))]
                                let _ = ProcessCommand::new("sh")
                                    .arg("-c")
                                    .arg(&cmd_str)
                                    .current_dir(&work_dir)
                                    .status();
                                if is_de {
                                    eprint!("\n--- Enter drücken für Rückkehr zu k-dirsize ---");
                                } else {
                                    eprint!("\n--- Press Enter to return to k-dirsize ---");
                                }
                                let _ = io::stderr().flush();
                                let mut dummy = String::new();
                                let _ = io::stdin().read_line(&mut dummy);
                            });
                            if let Some(pane) = panes[active_pane].as_mut() {
                                pane.refresh_dir_if_in_tree(&work_dir, &scan_opts);
                            }
                            if dual_pane {
                                if let Some(other) = panes[1 - active_pane].as_mut() {
                                    other.refresh_dir_if_in_tree(&work_dir, &scan_opts);
                                }
                            }
                            status_msg = format!("$ {raw}");
                            continue;
                        }
                        PendingAfterTarget::Chmod(target_path) => {
                            target_prompt = None;
                            match apply_chmod(&target_path, &raw) {
                                Ok((mode, rwx)) => {
                                    status_msg = format!(
                                        "chmod {:04o} ({rwx}): {}",
                                        mode,
                                        target_path.display()
                                    );
                                }
                                Err(e) => status_msg = e,
                            }
                            continue;
                        }
                        PendingAfterTarget::ExtractArchive(arc_path) => {
                            target_prompt = None;
                            let dest_dir = expand_tilde_path(&raw);
                            match extract_archive(&arc_path, &dest_dir) {
                                Ok(()) => {
                                    for p in panes.iter_mut().flatten() {
                                        p.refresh_dir_if_in_tree(&dest_dir, &scan_opts);
                                        if let Some(par) = dest_dir.parent() {
                                            p.refresh_dir_if_in_tree(par, &scan_opts);
                                        }
                                    }
                                    status_msg = if lang == Lang::De {
                                        format!("Entpackt -> {}", dest_dir.display())
                                    } else {
                                        format!("Extracted -> {}", dest_dir.display())
                                    };
                                }
                                Err(e) => status_msg = e,
                            }
                            continue;
                        }
                        PendingAfterTarget::CreateArchive {
                            base_dir,
                            rel_names,
                        } => {
                            target_prompt = None;
                            let dest_arc = if std::path::Path::new(&raw).is_absolute() {
                                PathBuf::from(&raw)
                            } else {
                                base_dir.join(&raw)
                            };
                            match create_archive(&base_dir, &rel_names, &dest_arc) {
                                Ok(()) => {
                                    if let Some(par) = dest_arc.parent() {
                                        for p in panes.iter_mut().flatten() {
                                            p.refresh_dir_if_in_tree(par, &scan_opts);
                                        }
                                    }
                                    status_msg = if lang == Lang::De {
                                        format!("Archiv erstellt: {}", dest_arc.display())
                                    } else {
                                        format!("Archive created: {}", dest_arc.display())
                                    };
                                }
                                Err(e) => status_msg = e,
                            }
                            continue;
                        }
                        PendingAfterTarget::Filter => unreachable!(),
                        _ => {}
                    }

                    let expanded = expand_tilde_path(&raw);
                    if !expanded.is_dir() {
                        status_msg = if lang == Lang::De {
                            format!("Kein existierender Ordner: {}", expanded.display())
                        } else {
                            format!("Not an existing directory: {}", expanded.display())
                        };
                        continue;
                    }
                    if matches!(pending, PendingAfterTarget::ChdirActive) {
                        match PaneState::scan(expanded.clone(), &scan_opts, default_sort) {
                            Ok(new_pane) => {
                                panes[active_pane] = Some(new_pane);
                                target_prompt = None;
                                status_msg = format!("-> {}", expanded.display());
                            }
                            Err(e) => {
                                status_msg = format!(
                                    "{}: {e}",
                                    if lang == Lang::De {
                                        "Scan-Fehler"
                                    } else {
                                        "Scan error"
                                    }
                                );
                            }
                        }
                        continue;
                    }

                    let mt = MoveTarget::new(MoveTarget::default_label_for(&expanded), expanded);
                    if let Some(pos) = move_targets.iter().position(|t| t.path == mt.path) {
                        active_move_target = pos;
                    } else if matches!(pending, PendingAfterTarget::AddInSettings)
                        || !move_targets.is_empty()
                    {
                        move_targets.push(mt.clone());
                        active_move_target = move_targets.len() - 1;
                    } else {
                        move_targets.push(mt.clone());
                        active_move_target = 0;
                    }
                    let _ = save_shared_settings_patch(&SharedSettingsPatch {
                        move_targets: Some(&move_targets),
                        active_move_target: Some(active_move_target),
                        ..Default::default()
                    });
                    target_prompt = None;
                    match pending {
                        PendingAfterTarget::Move(ids) => {
                            confirm = Some(ConfirmMode::Move(ids, mt));
                        }
                        PendingAfterTarget::Copy(ids) => {
                            confirm = Some(ConfirmMode::Copy(ids, mt));
                        }
                        _ => {
                            status_msg = if lang == Lang::De {
                                format!("Ziel gespeichert: {}", mt.path.display())
                            } else {
                                format!("Target saved: {}", mt.path.display())
                            };
                        }
                    }
                }
                _ => {}
            }
            continue;
        }

        // Bestätigungs-Prompt (y/n) – unterstützt Einzel- und Batch-Auswahl + Dual-Pane-Sync!
        if let Some(mode) = confirm.clone() {
            match ev {
                InputEvent::Char('y')
                | InputEvent::Char('Y')
                | InputEvent::Char('j')
                | InputEvent::Char('J') => {
                    confirm = None;
                    if !pending_files.is_some_and(|targets| {
                        targets.iter().all(|(path, expected)| {
                            dirsize_core::snapshot::stamp(path).as_ref().ok() == Some(expected)
                        })
                    }) {
                        status_msg = if lang == Lang::De {
                            "Auswahl geändert. Bitte neu einlesen."
                        } else {
                            "Selection changed. Rescan before retrying."
                        }
                        .into();
                        continue;
                    }
                    let is_trash = matches!(mode, ConfirmMode::Trash(_));
                    let mut other_refresh_dir: Option<PathBuf> = None;
                    {
                        let pane = panes[active_pane].as_mut().unwrap();
                        match mode {
                            ConfirmMode::Trash(ids) | ConfirmMode::Permanent(ids) => {
                                let anchor = capture_cursor_anchor(
                                    &mut pane.vm,
                                    pane.tab,
                                    pane.cursor,
                                    pane.scroll,
                                    ids!(pane),
                                    &ids,
                                    false,
                                );
                                let first_parent = ids.first().and_then(|&id| {
                                    pane.vm.store().and_then(|s| {
                                        s.full_path(id).parent().map(|p| p.to_path_buf())
                                    })
                                });
                                let del_mode = if is_trash {
                                    DeleteMode::Trash
                                } else {
                                    DeleteMode::Permanent
                                };
                                let mut ok_count = 0usize;
                                let mut total_freed = 0u64;
                                let mut total_removed = 0u32;
                                let mut total_os = Duration::ZERO;
                                let mut total_tree = Duration::ZERO;
                                let mut last_err = None;
                                for id in ids {
                                    match pane
                                        .vm
                                        .dispatch(Command::DeleteNode { id, mode: del_mode })
                                    {
                                        Ok(CommandOutcome::Deleted {
                                            delta,
                                            os_elapsed,
                                            tree_elapsed,
                                            ..
                                        }) => {
                                            ok_count += 1;
                                            total_freed =
                                                total_freed.saturating_add(delta.freed_allocated);
                                            session_cleaned = session_cleaned
                                                .saturating_add(delta.freed_allocated);
                                            total_removed =
                                                total_removed.saturating_add(delta.removed_nodes);
                                            total_os += os_elapsed;
                                            total_tree += tree_elapsed;
                                        }
                                        Ok(_) => {}
                                        Err(e) => last_err = Some(e),
                                    }
                                }
                                pane.marked.clear();
                                restore_cursor_anchor(
                                    &anchor,
                                    &mut pane.vm,
                                    pane.tab,
                                    &mut pane.cursor,
                                    &mut pane.scroll,
                                    active_list_h,
                                    ids!(pane),
                                );
                                if ok_count > 0 {
                                    other_refresh_dir = first_parent;
                                    let action_lbl = match (del_mode, lang) {
                                        (DeleteMode::Trash, Lang::De) => "In Papierkorb",
                                        (DeleteMode::Trash, Lang::En) => "Moved to Trash",
                                        (DeleteMode::Permanent, Lang::De) => "Endgültig gelöscht",
                                        (DeleteMode::Permanent, Lang::En) => "Permanently deleted",
                                    };
                                    let (freed_w, entries_w, err_w) = match lang {
                                        Lang::De => ("frei", "Eintr.", "Fehler"),
                                        Lang::En => ("freed", "entries", "Error"),
                                    };
                                    status_msg = format!(
                                        "{action_lbl} ({ok_count}×): {} {freed_w} ({total_removed} {entries_w}) • OS {:.1} ms, tree update {:.1} µs",
                                        fmt_size(total_freed, lang),
                                        total_os.as_secs_f64() * 1000.0,
                                        total_tree.as_secs_f64() * 1_000_000.0,
                                    );
                                    if let Some(e) = last_err {
                                        status_msg.push_str(&format!(" • {err_w}: {e}"));
                                    }
                                } else if let Some(e) = last_err {
                                    status_msg = match lang {
                                        Lang::De => format!("Fehler: {e}"),
                                        Lang::En => format!("Error: {e}"),
                                    };
                                }
                            }
                            ConfirmMode::Move(ids, target) => {
                                let anchor = capture_cursor_anchor(
                                    &mut pane.vm,
                                    pane.tab,
                                    pane.cursor,
                                    pane.scroll,
                                    ids!(pane),
                                    &ids,
                                    false,
                                );
                                let mut ok_count = 0usize;
                                let mut total_bytes = 0u64;
                                let mut total_os = Duration::ZERO;
                                let mut total_tree = Duration::ZERO;
                                let mut refresh_tid = None;
                                let mut last_dest = None;
                                let mut last_err = None;
                                for id in ids {
                                    match pane.vm.dispatch(Command::MoveNode {
                                        id,
                                        target_dir: target.path.clone(),
                                    }) {
                                        Ok(CommandOutcome::Moved {
                                            destination,
                                            delta,
                                            os_elapsed,
                                            tree_elapsed,
                                            target_dir_node,
                                            ..
                                        }) => {
                                            ok_count += 1;
                                            total_bytes =
                                                total_bytes.saturating_add(delta.freed_allocated);
                                            total_os += os_elapsed;
                                            total_tree += tree_elapsed;
                                            last_dest = Some(destination);
                                            if target_dir_node.is_some() {
                                                refresh_tid = target_dir_node;
                                            }
                                        }
                                        Ok(_) => {}
                                        Err(e) => last_err = Some(e),
                                    }
                                }
                                pane.marked.clear();
                                if let Some(tid) = refresh_tid {
                                    let _ = pane.vm.dispatch(Command::RefreshSubtree {
                                        id: tid,
                                        options: scan_opts.clone(),
                                    });
                                }
                                restore_cursor_anchor(
                                    &anchor,
                                    &mut pane.vm,
                                    pane.tab,
                                    &mut pane.cursor,
                                    &mut pane.scroll,
                                    active_list_h,
                                    ids!(pane),
                                );
                                if ok_count > 0 {
                                    other_refresh_dir = Some(target.path.clone());
                                    let lbl = if lang == Lang::De {
                                        "Verschoben"
                                    } else {
                                        "Moved"
                                    };
                                    let dst_display = if ok_count == 1 {
                                        last_dest
                                            .map(|d| d.display().to_string())
                                            .unwrap_or_else(|| target.path.display().to_string())
                                    } else {
                                        target.path.display().to_string()
                                    };
                                    status_msg = format!(
                                        "{lbl} ({ok_count}×) -> {dst_display} ({}) • OS {:.1} ms (u = Undo)",
                                        fmt_size(total_bytes, lang),
                                        total_os.as_secs_f64() * 1000.0,
                                    );
                                    if let Some(e) = last_err {
                                        status_msg.push_str(&format!(
                                            " • {}: {e}",
                                            if lang == Lang::De { "Fehler" } else { "Error" }
                                        ));
                                    }
                                } else if let Some(e) = last_err {
                                    status_msg = format!(
                                        "{}: {e}",
                                        if lang == Lang::De { "Fehler" } else { "Error" }
                                    );
                                }
                            }
                            ConfirmMode::Copy(ids, target) => {
                                let anchor = capture_cursor_anchor(
                                    &mut pane.vm,
                                    pane.tab,
                                    pane.cursor,
                                    pane.scroll,
                                    ids!(pane),
                                    &[],
                                    true,
                                );
                                let mut ok_count = 0usize;
                                let mut total_bytes = 0u64;
                                let mut total_os = Duration::ZERO;
                                let mut refresh_tid = None;
                                let mut last_dest = None;
                                let mut last_err = None;
                                for id in ids {
                                    match pane.vm.dispatch(Command::CopyNode {
                                        id,
                                        target_dir: target.path.clone(),
                                    }) {
                                        Ok(CommandOutcome::Copied {
                                            destination,
                                            bytes,
                                            os_elapsed,
                                            target_dir_node,
                                            ..
                                        }) => {
                                            ok_count += 1;
                                            total_bytes = total_bytes.saturating_add(bytes);
                                            total_os += os_elapsed;
                                            last_dest = Some(destination);
                                            if target_dir_node.is_some() {
                                                refresh_tid = target_dir_node;
                                            }
                                        }
                                        Ok(_) => {}
                                        Err(e) => last_err = Some(e),
                                    }
                                }
                                pane.marked.clear();
                                if let Some(tid) = refresh_tid {
                                    let _ = pane.vm.dispatch(Command::RefreshSubtree {
                                        id: tid,
                                        options: scan_opts.clone(),
                                    });
                                }
                                restore_cursor_anchor(
                                    &anchor,
                                    &mut pane.vm,
                                    pane.tab,
                                    &mut pane.cursor,
                                    &mut pane.scroll,
                                    active_list_h,
                                    ids!(pane),
                                );
                                if ok_count > 0 {
                                    other_refresh_dir = Some(target.path.clone());
                                    let lbl = if lang == Lang::De {
                                        "Kopiert"
                                    } else {
                                        "Copied"
                                    };
                                    let dst_display = if ok_count == 1 {
                                        last_dest
                                            .map(|d| d.display().to_string())
                                            .unwrap_or_else(|| target.path.display().to_string())
                                    } else {
                                        target.path.display().to_string()
                                    };
                                    status_msg = format!(
                                        "{lbl} ({ok_count}×) -> {dst_display} ({}) • OS {:.1} ms",
                                        fmt_size(total_bytes, lang),
                                        total_os.as_secs_f64() * 1000.0,
                                    );
                                    if let Some(e) = last_err {
                                        status_msg.push_str(&format!(
                                            " • {}: {e}",
                                            if lang == Lang::De { "Fehler" } else { "Error" }
                                        ));
                                    }
                                } else if let Some(e) = last_err {
                                    status_msg = format!(
                                        "{}: {e}",
                                        if lang == Lang::De { "Fehler" } else { "Error" }
                                    );
                                }
                            }
                        }
                    }
                    if dual_pane {
                        if let Some(dir) = other_refresh_dir {
                            if let Some(other) = panes[1 - active_pane].as_mut() {
                                other.refresh_dir_if_in_tree(&dir, &scan_opts);
                            }
                        }
                    }
                }
                InputEvent::Char('n') | InputEvent::Char('N') | InputEvent::Esc => {
                    confirm = None;
                    status_msg = if lang == Lang::De {
                        "Abgebrochen.".into()
                    } else {
                        "Cancelled.".into()
                    };
                }
                InputEvent::CtrlC if !ctrl_c_copy => break,
                _ => {}
            }
            continue;
        }

        // Dual-Pane Zielordner vorab bestimmen (gegenüberliegendes Panel!), falls aktiv
        let other_pane_dir: Option<PathBuf> = if dual_pane {
            panes[1 - active_pane]
                .as_mut()
                .map(|op| op.current_dir_path())
        } else {
            None
        };

        // A message about the previous item is stale once the cursor or the view moves;
        // the drive hint (if any) comes back as the default.
        if matches!(
            ev,
            InputEvent::Up
                | InputEvent::Down
                | InputEvent::Left
                | InputEvent::Right
                | InputEvent::PageUp
                | InputEvent::PageDown
                | InputEvent::Home
                | InputEvent::End
                | InputEvent::Char('t')
        ) {
            status_msg = panes[active_pane]
                .as_ref()
                .and_then(|p| p.space_hint(lang))
                .unwrap_or_default();
        }

        match ev {
            InputEvent::CtrlQ | InputEvent::F10 | InputEvent::Char('q') | InputEvent::Char('Q') => {
                break
            }
            InputEvent::CtrlC => {
                if !ctrl_c_copy {
                    break;
                }
                let pane = panes[active_pane].as_mut().unwrap();
                let paths: Vec<String> = if !pane.marked.is_empty() {
                    let raw: Vec<NodeId> = pane.marked.iter().copied().collect();
                    pane.vm
                        .store()
                        .map(|s| {
                            s.dedup_selection(&raw)
                                .into_iter()
                                .map(|id| s.full_path(id).to_string_lossy().into_owned())
                                .collect()
                        })
                        .unwrap_or_default()
                } else {
                    let single = match pane.tab {
                        Tab::Details => pane.vm.visible_rows().get(pane.cursor).map(|r| r.id),
                        Tab::TopFiles | Tab::Cleanup => ids!(pane).get(pane.cursor).copied(),
                        _ => None,
                    };
                    single
                        .and_then(|id| {
                            pane.vm
                                .store()
                                .map(|s| vec![s.full_path(id).to_string_lossy().into_owned()])
                        })
                        .unwrap_or_default()
                };
                if !paths.is_empty() {
                    clipboard_copy(&paths.join("\n"), &mut internal_clipboard);
                    status_msg = if lang == Lang::De {
                        format!(
                            "Pfad kopiert ({}×) – Beenden mit q/F10 (Strg+C-Modus in F2-Einstellungen)",
                            paths.len()
                        )
                    } else {
                        format!(
                            "Path copied ({}×) – Press q/F10 to quit (toggle Ctrl+C in F2 Settings)",
                            paths.len()
                        )
                    };
                }
            }
            InputEvent::F1 | InputEvent::Char('?') => {
                show_help = true;
            }
            InputEvent::F2 | InputEvent::Char(',') => {
                settings_overlay = Some(SettingsOverlay {
                    cursor: 0,
                    scroll: 0,
                });
            }
            InputEvent::F9 | InputEvent::Char('w') => {
                if dual_pane {
                    dual_pane = false;
                    active_pane = 0;
                    status_msg = if lang == Lang::De {
                        "Einzelansicht aktiv (F9 / w für Doppelansicht).".into()
                    } else {
                        "Single-pane view (press F9 / w for dual-pane).".into()
                    };
                } else {
                    if panes[1].is_none() {
                        let right_start = move_targets
                            .get(active_move_target)
                            .map(|mt| mt.path.clone())
                            .filter(|p| p.is_dir())
                            .unwrap_or_else(|| {
                                panes[0]
                                    .as_ref()
                                    .map(|p| p.root_path.clone())
                                    .unwrap_or_else(|| path.clone())
                            });
                        match PaneState::scan(right_start, &scan_opts, default_sort) {
                            Ok(rp) => panes[1] = Some(rp),
                            Err(e) => {
                                status_msg = format!(
                                    "{}: {e}",
                                    if lang == Lang::De {
                                        "Dual-Pane-Fehler"
                                    } else {
                                        "Dual-pane error"
                                    }
                                );
                                continue;
                            }
                        }
                    }
                    dual_pane = true;
                    let layout_lbl = if split_mode.is_side_by_side(cols) {
                        if lang == Lang::De {
                            "Links|Rechts"
                        } else {
                            "Left|Right"
                        }
                    } else if lang == Lang::De {
                        "Oben/Unten"
                    } else {
                        "Top/Bottom"
                    };
                    status_msg = if lang == Lang::De {
                        format!("Doppelansicht ({layout_lbl}) – Tab: Panel wechseln | W: Ausrichtung | F5 Copy | F6 Move")
                    } else {
                        format!("Dual-pane ({layout_lbl}) – Tab: switch pane | W: orientation | F5 Copy | F6 Move")
                    };
                }
            }
            InputEvent::Char('W') => {
                split_mode = split_mode.next();
                if !dual_pane {
                    if panes[1].is_none() {
                        let right_start = move_targets
                            .get(active_move_target)
                            .map(|mt| mt.path.clone())
                            .filter(|p| p.is_dir())
                            .unwrap_or_else(|| panes[0].as_ref().unwrap().root_path.clone());
                        if let Ok(rp) = PaneState::scan(right_start, &scan_opts, default_sort) {
                            panes[1] = Some(rp);
                            dual_pane = true;
                        }
                    } else {
                        dual_pane = true;
                    }
                }
                status_msg = if lang == Lang::De {
                    format!("Split-Layout: {}", split_mode.label(lang))
                } else {
                    format!("Split layout: {}", split_mode.label(lang))
                };
            }
            InputEvent::TabKey => {
                if dual_pane && panes[1].is_some() {
                    active_pane = 1 - active_pane;
                } else {
                    let pane = panes[active_pane].as_mut().unwrap();
                    pane.marked.clear();
                    pane.tab = match pane.tab {
                        Tab::Details => Tab::TopFiles,
                        Tab::TopFiles => Tab::Cleanup,
                        Tab::Cleanup => Tab::Extensions,
                        Tab::Extensions => Tab::Details,
                        Tab::Errors => Tab::Details,
                    };
                    pane.cursor = 0;
                    pane.scroll = 0;
                }
            }
            InputEvent::Char('t') => {
                let pane = panes[active_pane].as_mut().unwrap();
                pane.marked.clear();
                pane.tab = match pane.tab {
                    Tab::Details => Tab::TopFiles,
                    Tab::TopFiles => Tab::Cleanup,
                    Tab::Cleanup => Tab::Extensions,
                    Tab::Extensions => Tab::Details,
                    Tab::Errors => Tab::Details,
                };
                pane.cursor = 0;
                pane.scroll = 0;
            }
            InputEvent::F7 => {
                let cur_dir = panes[active_pane].as_mut().unwrap().current_dir_path();
                target_prompt = Some(TargetPrompt {
                    input: String::new(),
                    pending: PendingAfterTarget::Mkdir(cur_dir),
                });
            }
            InputEvent::Char('p') => {
                let cur_root = panes[active_pane].as_ref().unwrap().root_path.clone();
                target_prompt = Some(TargetPrompt {
                    input: cur_root.to_string_lossy().into_owned(),
                    pending: PendingAfterTarget::ChdirActive,
                });
            }
            InputEvent::Char('>') => {
                let next_dir = {
                    let pane = panes[active_pane].as_mut().unwrap();
                    if pane.tab == Tab::Details {
                        pane.vm
                            .visible_rows()
                            .get(pane.cursor)
                            .copied()
                            .filter(|r| r.is_dir && r.id != NodeId::ROOT)
                            .and_then(|r| pane.vm.store().map(|s| s.full_path(r.id)))
                    } else {
                        None
                    }
                };
                if let Some(dir) = next_dir {
                    match PaneState::scan(dir.clone(), &scan_opts, default_sort) {
                        Ok(new_pane) => {
                            panes[active_pane] = Some(new_pane);
                            status_msg = format!("-> {}", dir.display());
                        }
                        Err(e) => {
                            status_msg = format!(
                                "{}: {e}",
                                if lang == Lang::De {
                                    "Scan-Fehler"
                                } else {
                                    "Scan error"
                                }
                            )
                        }
                    }
                }
            }
            InputEvent::Backspace => {
                let cur_root = panes[active_pane].as_ref().unwrap().root_path.clone();
                if let Some(parent) = cur_root.parent().map(|p| p.to_path_buf()) {
                    if parent != cur_root {
                        match PaneState::scan(parent.clone(), &scan_opts, default_sort) {
                            Ok(mut new_pane) => {
                                // Cursor direkt auf den Ordner setzen, aus dem wir hochgegangen sind!
                                if let Some(prev_id) = new_pane
                                    .vm
                                    .store()
                                    .and_then(|s| s.find_node_by_path(&cur_root))
                                {
                                    if let Some(pos) = new_pane
                                        .vm
                                        .visible_rows()
                                        .iter()
                                        .position(|r| r.id == prev_id)
                                    {
                                        new_pane.cursor = pos;
                                    }
                                }
                                panes[active_pane] = Some(new_pane);
                                status_msg = format!("<- {}", parent.display());
                            }
                            Err(e) => {
                                status_msg = format!(
                                    "{}: {e}",
                                    if lang == Lang::De {
                                        "Scan-Fehler"
                                    } else {
                                        "Scan error"
                                    }
                                )
                            }
                        }
                    }
                }
            }
            InputEvent::Char('z') => {
                let default_dir = panes[active_pane].as_mut().unwrap().current_dir_path();
                target_prompt = Some(TargetPrompt {
                    input: default_dir.to_string_lossy().into_owned(),
                    pending: PendingAfterTarget::None,
                });
            }
            InputEvent::Char('Z') => {
                let dir = panes[active_pane].as_mut().unwrap().current_dir_path();
                if dir.is_dir() {
                    let mt = MoveTarget::new(MoveTarget::default_label_for(&dir), dir);
                    if let Some(pos) = move_targets.iter().position(|t| t.path == mt.path) {
                        active_move_target = pos;
                    } else {
                        move_targets.push(mt.clone());
                        active_move_target = move_targets.len() - 1;
                    }
                    let _ = save_shared_settings_patch(&SharedSettingsPatch {
                        move_targets: Some(&move_targets),
                        active_move_target: Some(active_move_target),
                        ..Default::default()
                    });
                    status_msg = if lang == Lang::De {
                        format!("Ziel gesetzt: {}", mt.path.display())
                    } else {
                        format!("Target set: {}", mt.path.display())
                    };
                }
            }
            InputEvent::Char('x') => {
                let pane = panes[active_pane].as_mut().unwrap();
                if !pane.marked.is_empty() {
                    pane.marked.clear();
                    status_msg = if lang == Lang::De {
                        "Auswahl geleert.".into()
                    } else {
                        "Selection cleared.".into()
                    };
                }
            }
            InputEvent::Esc => {
                let pane = panes[active_pane].as_mut().unwrap();
                if !pane.marked.is_empty() {
                    pane.marked.clear();
                    status_msg = if lang == Lang::De {
                        "Auswahl geleert.".into()
                    } else {
                        "Selection cleared.".into()
                    };
                } else if pane.tab == Tab::TopFiles && !pane.top_filter.is_empty() {
                    let _ = pane.set_top_filter(String::new());
                    status_msg.clear();
                } else if !pane.vm.filter().is_empty() {
                    let _ = pane.vm.dispatch(Command::SetFilter(String::new()));
                    pane.cursor = 0;
                    pane.scroll = 0;
                    status_msg = if lang == Lang::De {
                        "Filter zurückgesetzt.".into()
                    } else {
                        "Filter cleared.".into()
                    };
                } else if pane.tab != Tab::Details {
                    pane.marked.clear();
                    pane.tab = Tab::Details;
                    pane.cursor = 0;
                    pane.scroll = 0;
                }
            }
            // --- Modul 1: Datei-Grundfunktionen (Umbenennen & Neue Datei) ---
            InputEvent::ShiftF6 | InputEvent::Char('R') if mc_features.file_ops => {
                let cur_path = {
                    let pane = panes[active_pane].as_mut().unwrap();
                    let nid = match pane.tab {
                        Tab::Details => pane.vm.visible_rows().get(pane.cursor).map(|r| r.id),
                        Tab::TopFiles | Tab::Cleanup => ids!(pane).get(pane.cursor).copied(),
                        _ => None,
                    };
                    nid.filter(|&id| id != NodeId::ROOT)
                        .and_then(|id| pane.vm.store().map(|s| s.full_path(id)))
                };
                if let Some(p) = cur_path {
                    let cur_name = p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    target_prompt = Some(TargetPrompt {
                        input: cur_name,
                        pending: PendingAfterTarget::Rename(p),
                    });
                }
            }
            InputEvent::ShiftF4 | InputEvent::Char('n') if mc_features.file_ops => {
                let cur_dir = panes[active_pane].as_mut().unwrap().current_dir_path();
                target_prompt = Some(TargetPrompt {
                    input: String::new(),
                    pending: PendingAfterTarget::NewFile(cur_dir),
                });
            }
            // --- Modul 2: Suche, Filter & Versteckte Dateien ---
            InputEvent::Char('X')
                if panes[active_pane]
                    .as_ref()
                    .is_some_and(|p| p.tab == Tab::TopFiles) =>
            {
                target_prompt = Some(TargetPrompt {
                    input: String::new(),
                    pending: PendingAfterTarget::TopExport,
                });
            }
            InputEvent::Char('/')
                if mc_features.search_filter
                    && panes[active_pane]
                        .as_ref()
                        .is_some_and(|p| p.tab == Tab::TopFiles) =>
            {
                target_prompt = Some(TargetPrompt {
                    input: panes[active_pane].as_ref().unwrap().top_filter.clone(),
                    pending: PendingAfterTarget::TopFilter,
                });
            }
            InputEvent::Char('/') if mc_features.search_filter => {
                let cur_f = panes[active_pane].as_ref().unwrap().vm.filter().to_string();
                target_prompt = Some(TargetPrompt {
                    input: cur_f,
                    pending: PendingAfterTarget::Filter,
                });
            }
            InputEvent::Char('f') if mc_features.search_filter => {
                target_prompt = Some(TargetPrompt {
                    input: String::new(),
                    pending: PendingAfterTarget::TreeSearch,
                });
            }
            InputEvent::Char('.') if mc_features.search_filter => {
                let pane = panes[active_pane].as_mut().unwrap();
                let next = !pane.vm.show_hidden();
                let _ = pane.vm.dispatch(Command::SetShowHidden(next));
                status_msg = match (next, lang) {
                    (true, Lang::De) => "Versteckte Dateien (.dotfiles): An".into(),
                    (false, Lang::De) => "Versteckte Dateien (.dotfiles): Aus".into(),
                    (true, Lang::En) => "Hidden files (.dotfiles): On".into(),
                    (false, Lang::En) => "Hidden files (.dotfiles): Off".into(),
                };
            }
            // --- Modul 3: Muster-Auswahl & Split-Ordnervergleich ---
            InputEvent::Char('+') if mc_features.batch_select => {
                target_prompt = Some(TargetPrompt {
                    input: "*".into(),
                    pending: PendingAfterTarget::SelectPattern(true),
                });
            }
            InputEvent::Char('-') if mc_features.batch_select => {
                target_prompt = Some(TargetPrompt {
                    input: "*".into(),
                    pending: PendingAfterTarget::SelectPattern(false),
                });
            }
            InputEvent::Char('*') if mc_features.batch_select => {
                let pane = panes[active_pane].as_mut().unwrap();
                let rows_snap = pane.vm.visible_rows().to_vec();
                for r in rows_snap {
                    if r.id == NodeId::ROOT {
                        continue;
                    }
                    if !pane.marked.remove(&r.id) {
                        pane.marked.insert(r.id);
                    }
                }
                status_msg = if lang == Lang::De {
                    format!("Auswahl invertiert ({} markiert).", pane.marked.len())
                } else {
                    format!("Selection inverted ({} marked).", pane.marked.len())
                };
            }
            InputEvent::Char('=') if mc_features.batch_select => {
                if !dual_pane || panes[1].is_none() {
                    status_msg = if lang == Lang::De {
                        "Ordner-Vergleich (=) benötigt Doppelansicht (F9 / w).".into()
                    } else {
                        "Folder compare (=) requires dual-pane view (F9 / w).".into()
                    };
                } else {
                    let other_idx = 1 - active_pane;
                    let other_map: std::collections::HashMap<String, (u64, i64)> = {
                        let op = panes[other_idx].as_mut().unwrap();
                        let odir = op.current_dir_path();
                        let mut map = std::collections::HashMap::new();
                        if let Some(store) = op.vm.store() {
                            if let Some(dir_id) = store.find_node_by_path(&odir) {
                                for cid in store.children(dir_id) {
                                    if let Some(n) = store.get(cid) {
                                        if !n.is_deleted() {
                                            map.insert(
                                                store.name_lossy(cid).into_owned(),
                                                (n.logical_size, n.mtime_secs),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        map
                    };
                    let pane = panes[active_pane].as_mut().unwrap();
                    let adir = pane.current_dir_path();
                    pane.marked.clear();
                    let mut diff_cnt = 0usize;
                    if let Some(store) = pane.vm.store() {
                        if let Some(dir_id) = store.find_node_by_path(&adir) {
                            for cid in store.children(dir_id) {
                                if let Some(n) = store.get(cid) {
                                    if n.is_deleted() || cid == NodeId::ROOT {
                                        continue;
                                    }
                                    let nm = store.name_lossy(cid);
                                    let differs = match other_map.get(nm.as_ref()) {
                                        None => true,
                                        Some(&(o_sz, o_mt)) => {
                                            !n.is_dir()
                                                && (n.logical_size != o_sz || n.mtime_secs > o_mt)
                                        }
                                    };
                                    if differs {
                                        pane.marked.insert(cid);
                                        diff_cnt += 1;
                                    }
                                }
                            }
                        }
                    }
                    status_msg = if lang == Lang::De {
                        format!("Vergleich: {diff_cnt} fehlende/neuere Einträge markiert (F5 zum Kopieren).")
                    } else {
                        format!("Compare: {diff_cnt} missing/newer items marked (F5 to copy).")
                    };
                }
            }
            // --- Modul 4: Shell-Befehl & Interaktive Subshell ---
            InputEvent::Char('!') if mc_features.shell_tools => {
                let cur_dir = panes[active_pane].as_mut().unwrap().current_dir_path();
                target_prompt = Some(TargetPrompt {
                    input: String::new(),
                    pending: PendingAfterTarget::ShellCmd(cur_dir),
                });
            }
            InputEvent::CtrlO if mc_features.shell_tools => {
                let cur_dir = panes[active_pane].as_mut().unwrap().current_dir_path();
                let shell = if cfg!(windows) {
                    std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
                } else {
                    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
                };
                let is_de = lang == Lang::De;
                guard.suspend_and_run(|| {
                    if is_de {
                        eprintln!(
                            "--- k-dirsize Subshell in {} (beenden mit 'exit' oder Strg+D) ---",
                            cur_dir.display()
                        );
                    } else {
                        eprintln!(
                            "--- k-dirsize Subshell in {} (type 'exit' or Ctrl+D to return) ---",
                            cur_dir.display()
                        );
                    }
                    let _ = ProcessCommand::new(&shell).current_dir(&cur_dir).status();
                });
                for p in panes.iter_mut().flatten() {
                    p.refresh_dir_if_in_tree(&cur_dir, &scan_opts);
                }
                status_msg = if lang == Lang::De {
                    "Aus Subshell zurückgekehrt.".into()
                } else {
                    "Returned from subshell.".into()
                };
            }
            // --- Modul 5: Profi-Extras (chmod, Symlink, Archive, Lesezeichen) ---
            InputEvent::Char('a') if mc_features.pro_extras => {
                let cur_path = {
                    let pane = panes[active_pane].as_mut().unwrap();
                    let nid = match pane.tab {
                        Tab::Details => pane.vm.visible_rows().get(pane.cursor).map(|r| r.id),
                        Tab::TopFiles | Tab::Cleanup => ids!(pane).get(pane.cursor).copied(),
                        _ => None,
                    };
                    nid.and_then(|id| pane.vm.store().map(|s| s.full_path(id)))
                };
                if let Some(p) = cur_path {
                    let pre = format_unix_mode(&p)
                        .map(|(m, _)| format!("{m:03o}"))
                        .unwrap_or_else(|_| "+x".into());
                    target_prompt = Some(TargetPrompt {
                        input: pre,
                        pending: PendingAfterTarget::Chmod(p),
                    });
                }
            }
            InputEvent::Char('L') if mc_features.pro_extras => {
                let src_path = {
                    let pane = panes[active_pane].as_mut().unwrap();
                    let nid = match pane.tab {
                        Tab::Details => pane.vm.visible_rows().get(pane.cursor).map(|r| r.id),
                        Tab::TopFiles | Tab::Cleanup => ids!(pane).get(pane.cursor).copied(),
                        _ => None,
                    };
                    nid.filter(|&id| id != NodeId::ROOT)
                        .and_then(|id| pane.vm.store().map(|s| s.full_path(id)))
                };
                let dst_dir = other_pane_dir
                    .clone()
                    .or_else(|| move_targets.get(active_move_target).map(|m| m.path.clone()));
                match (src_path, dst_dir) {
                    (Some(src), Some(dst)) => match create_symlink_in_dir(&src, &dst) {
                        Ok(link_path) => {
                            for p in panes.iter_mut().flatten() {
                                p.refresh_dir_if_in_tree(&dst, &scan_opts);
                            }
                            status_msg = format!("Symlink -> {}", link_path.display());
                        }
                        Err(e) => status_msg = e,
                    },
                    (_, None) => {
                        status_msg = if lang == Lang::De {
                            "Für Symlink (L) Zielordner setzen (z) oder Split öffnen (F9).".into()
                        } else {
                            "Set a target folder (z) or open split (F9) to create a symlink.".into()
                        };
                    }
                    _ => {}
                }
            }
            InputEvent::Char('A') if mc_features.pro_extras => {
                let (single_path, targets) = {
                    let pane = panes[active_pane].as_mut().unwrap();
                    let t = pane.resolve_targets();
                    let sp = if t.len() == 1 {
                        pane.vm.store().map(|s| s.full_path(t[0]))
                    } else {
                        None
                    };
                    (sp, t)
                };
                if let Some(p) = single_path.filter(|p| p.is_file() && is_supported_archive(p)) {
                    let default_dest = other_pane_dir.clone().unwrap_or_else(|| {
                        let stem = p
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("extracted");
                        p.parent().unwrap_or(&p).join(stem)
                    });
                    target_prompt = Some(TargetPrompt {
                        input: default_dest.to_string_lossy().into_owned(),
                        pending: PendingAfterTarget::ExtractArchive(p),
                    });
                } else if !targets.is_empty() {
                    let (base_dir, rel_names) = {
                        let pane = panes[active_pane].as_ref().unwrap();
                        let store = pane.vm.store().unwrap();
                        let first_path = store.full_path(targets[0]);
                        let base = first_path
                            .parent()
                            .map(|p| p.to_path_buf())
                            .unwrap_or_else(|| pane.root_path.clone());
                        let names: Vec<String> = targets
                            .iter()
                            .filter_map(|&id| {
                                let fp = store.full_path(id);
                                fp.strip_prefix(&base)
                                    .ok()
                                    .map(|r| r.to_string_lossy().into_owned())
                            })
                            .collect();
                        (base, names)
                    };
                    if rel_names.len() != targets.len()
                        || rel_names
                            .iter()
                            .any(|n| n.contains(std::path::MAIN_SEPARATOR))
                    {
                        status_msg = if lang == Lang::De {
                            "Archiv: Alle markierten Einträge müssen im selben Ordner liegen."
                                .into()
                        } else {
                            "Archive: all marked items must be in the same folder.".into()
                        };
                        continue;
                    }
                    let default_name = if rel_names.len() == 1 {
                        format!("{}.tar.gz", rel_names[0])
                    } else {
                        "archive.tar.gz".to_string()
                    };
                    target_prompt = Some(TargetPrompt {
                        input: default_name,
                        pending: PendingAfterTarget::CreateArchive {
                            base_dir,
                            rel_names,
                        },
                    });
                }
            }
            InputEvent::Char('b') | InputEvent::CtrlBackslash if mc_features.pro_extras => {
                bookmarks_overlay = Some(BookmarksOverlay { cursor: 0 });
            }
            InputEvent::Up | InputEvent::Char('k') | InputEvent::MouseWheelUp => {
                let pane = panes[active_pane].as_mut().unwrap();
                pane.cursor = pane.cursor.saturating_sub(1);
            }
            InputEvent::Down | InputEvent::Char('j') | InputEvent::MouseWheelDown => {
                let pane = panes[active_pane].as_mut().unwrap();
                let total = pane.total_items();
                if pane.cursor + 1 < total {
                    pane.cursor += 1;
                }
            }
            InputEvent::PageUp => {
                let pane = panes[active_pane].as_mut().unwrap();
                pane.cursor = pane.cursor.saturating_sub(active_list_h.saturating_sub(2));
            }
            InputEvent::PageDown => {
                let pane = panes[active_pane].as_mut().unwrap();
                let total = pane.total_items();
                pane.cursor =
                    (pane.cursor + active_list_h.saturating_sub(2)).min(total.saturating_sub(1));
            }
            InputEvent::Home | InputEvent::Char('g') => {
                panes[active_pane].as_mut().unwrap().cursor = 0;
            }
            InputEvent::End | InputEvent::Char('G') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let total = pane.total_items();
                pane.cursor = total.saturating_sub(1);
            }
            InputEvent::MouseClick { col, row } => {
                let mut target_pane = active_pane;
                let mut list_row_offset: Option<usize> = None;

                if dual_pane && panes[1].is_some() {
                    if side_by_side {
                        let left_w = cols / 2;
                        target_pane = if col <= left_w { 0 } else { 1 };
                        if row >= 3 && row < 3 + pane0_h {
                            list_row_offset = Some(row - 3);
                        }
                    } else {
                        let p1_hdr_row = 3 + pane0_h;
                        if row >= 1 && row < p1_hdr_row {
                            target_pane = 0;
                            if row >= 3 {
                                list_row_offset = Some(row - 3);
                            }
                        } else if row >= p1_hdr_row && row < p1_hdr_row + 2 + pane1_h {
                            target_pane = 1;
                            if row >= p1_hdr_row + 2 {
                                list_row_offset = Some(row - (p1_hdr_row + 2));
                            }
                        }
                    }
                } else if row >= 3 && row < 3 + single_list_h {
                    list_row_offset = Some(row - 3);
                }

                let switched_pane = target_pane != active_pane;
                active_pane = target_pane;
                if let Some(rel_row) = list_row_offset {
                    let pane = panes[active_pane].as_mut().unwrap();
                    let total = pane.total_items();
                    let clicked_idx = pane.scroll + rel_row;
                    if clicked_idx < total {
                        if !switched_pane && clicked_idx == pane.cursor {
                            if pane.tab == Tab::Details {
                                if let Some(r) = pane.vm.visible_rows().get(pane.cursor).copied() {
                                    if r.is_dir && r.has_children {
                                        let _ = pane.vm.dispatch(Command::ToggleExpand(r.id));
                                    } else if !r.is_dir {
                                        if let Some(p) = pane.vm.store().map(|s| s.full_path(r.id))
                                        {
                                            match read_file_preview(&p, 64 * 1024) {
                                                Ok(prev) => {
                                                    preview_overlay = Some(PreviewOverlay {
                                                        preview: prev,
                                                        scroll: 0,
                                                    });
                                                }
                                                Err(e) => status_msg = e,
                                            }
                                        }
                                    }
                                }
                            } else if matches!(pane.tab, Tab::TopFiles | Tab::Cleanup) {
                                if let Some(&fid) = ids!(pane).get(pane.cursor) {
                                    if let Some(p) = pane.vm.store().map(|s| s.full_path(fid)) {
                                        match read_file_preview(&p, 64 * 1024) {
                                            Ok(prev) => {
                                                preview_overlay = Some(PreviewOverlay {
                                                    preview: prev,
                                                    scroll: 0,
                                                });
                                            }
                                            Err(e) => status_msg = e,
                                        }
                                    }
                                }
                            }
                        } else {
                            pane.cursor = clicked_idx;
                        }
                    }
                }
            }
            InputEvent::Char(' ') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let total = pane.total_items();
                let cur_id = match pane.tab {
                    Tab::Details => pane.vm.visible_rows().get(pane.cursor).map(|r| r.id),
                    Tab::TopFiles | Tab::Cleanup => ids!(pane).get(pane.cursor).copied(),
                    _ => None,
                };
                if let Some(id) = cur_id {
                    if id == NodeId::ROOT {
                        status_msg = if lang == Lang::De {
                            "Wurzelordner kann nicht markiert werden.".into()
                        } else {
                            "Root directory cannot be marked.".into()
                        };
                    } else {
                        if !pane.marked.remove(&id) {
                            pane.marked.insert(id);
                        }
                        if pane.cursor + 1 < total {
                            pane.cursor += 1;
                        }
                    }
                }
            }
            InputEvent::Right | InputEvent::Enter => {
                let pane = panes[active_pane].as_mut().unwrap();
                if pane.tab == Tab::Details {
                    if let Some(row) = pane.vm.visible_rows().get(pane.cursor).copied() {
                        if row.is_dir && row.has_children {
                            let _ = pane.vm.dispatch(Command::ToggleExpand(row.id));
                        } else if !row.is_dir {
                            if let Some(p) = pane.vm.store().map(|s| s.full_path(row.id)) {
                                match read_file_preview(&p, 64 * 1024) {
                                    Ok(prev) => {
                                        preview_overlay = Some(PreviewOverlay {
                                            preview: prev,
                                            scroll: 0,
                                        });
                                    }
                                    Err(e) => status_msg = e,
                                }
                            }
                        }
                    }
                } else if matches!(pane.tab, Tab::TopFiles | Tab::Cleanup) {
                    if let Some(&fid) = ids!(pane).get(pane.cursor) {
                        let _ = pane.vm.dispatch(Command::RevealNode(fid));
                        pane.marked.clear();
                        pane.tab = Tab::Details;
                        if let Some(pos) = pane.vm.visible_rows().iter().position(|r| r.id == fid) {
                            pane.cursor = pos;
                        }
                    }
                }
            }
            InputEvent::F3 | InputEvent::Char('v') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let file_path = match pane.tab {
                    Tab::Details => pane
                        .vm
                        .visible_rows()
                        .get(pane.cursor)
                        .copied()
                        .filter(|r| !r.is_dir)
                        .and_then(|r| pane.vm.store().map(|s| s.full_path(r.id))),
                    Tab::TopFiles | Tab::Cleanup => ids!(pane)
                        .get(pane.cursor)
                        .copied()
                        .and_then(|fid| pane.vm.store().map(|s| s.full_path(fid))),
                    _ => None,
                };
                if let Some(p) = file_path {
                    match read_file_preview(&p, 64 * 1024) {
                        Ok(prev) => {
                            preview_overlay = Some(PreviewOverlay {
                                preview: prev,
                                scroll: 0,
                            });
                        }
                        Err(e) => status_msg = e,
                    }
                } else {
                    status_msg = if lang == Lang::De {
                        "Vorschau (F3/v) nur für Dateien verfügbar.".into()
                    } else {
                        "Preview (F3/v) is available for files only.".into()
                    };
                }
            }
            InputEvent::Char('o') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let target_path = match pane.tab {
                    Tab::Details => pane
                        .vm
                        .visible_rows()
                        .get(pane.cursor)
                        .copied()
                        .and_then(|r| pane.vm.store().map(|s| s.full_path(r.id))),
                    Tab::TopFiles | Tab::Cleanup => ids!(pane)
                        .get(pane.cursor)
                        .copied()
                        .and_then(|fid| pane.vm.store().map(|s| s.full_path(fid))),
                    _ => None,
                };
                if let Some(p) = target_path {
                    match open_external_detached(&p) {
                        Ok(()) => {
                            status_msg = if lang == Lang::De {
                                format!("Extern geöffnet: {}", p.display())
                            } else {
                                format!("Opened externally: {}", p.display())
                            };
                        }
                        Err(e) => status_msg = e,
                    }
                }
            }
            InputEvent::F6 | InputEvent::Char('m') | InputEvent::Char('M') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let targets = pane.resolve_targets();
                if targets.is_empty() {
                    status_msg = if lang == Lang::De {
                        "Wurzelordner kann nicht verschoben werden.".into()
                    } else {
                        "Cannot move root directory.".into()
                    };
                } else if let Some(odir) = other_pane_dir {
                    let mt = MoveTarget::new(MoveTarget::default_label_for(&odir), odir);
                    confirm = Some(ConfirmMode::Move(targets, mt));
                } else if let Some(mt) = move_targets.get(active_move_target).cloned() {
                    confirm = Some(ConfirmMode::Move(targets, mt));
                } else {
                    let default_dir = pane.current_dir_path();
                    target_prompt = Some(TargetPrompt {
                        input: default_dir.to_string_lossy().into_owned(),
                        pending: PendingAfterTarget::Move(targets),
                    });
                }
            }
            InputEvent::F5 | InputEvent::Char('c') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let targets = pane.resolve_targets();
                if targets.is_empty() {
                    status_msg = if lang == Lang::De {
                        "Wurzelordner kann nicht kopiert werden.".into()
                    } else {
                        "Cannot copy root directory.".into()
                    };
                } else if let Some(odir) = other_pane_dir {
                    let mt = MoveTarget::new(MoveTarget::default_label_for(&odir), odir);
                    confirm = Some(ConfirmMode::Copy(targets, mt));
                } else if let Some(mt) = move_targets.get(active_move_target).cloned() {
                    confirm = Some(ConfirmMode::Copy(targets, mt));
                } else {
                    let default_dir = pane.current_dir_path();
                    target_prompt = Some(TargetPrompt {
                        input: default_dir.to_string_lossy().into_owned(),
                        pending: PendingAfterTarget::Copy(targets),
                    });
                }
            }
            InputEvent::Char('e') | InputEvent::F4 => {
                let pane = panes[active_pane].as_mut().unwrap();
                let file_info = match pane.tab {
                    Tab::Details => pane
                        .vm
                        .visible_rows()
                        .get(pane.cursor)
                        .copied()
                        .filter(|r| !r.is_dir)
                        .and_then(|r| {
                            pane.vm.store().map(|s| {
                                let pid = s.get(r.id).map(|n| n.parent).filter(|p| p.is_some());
                                (s.full_path(r.id), pid)
                            })
                        }),
                    Tab::TopFiles | Tab::Cleanup => {
                        ids!(pane).get(pane.cursor).copied().and_then(|fid| {
                            pane.vm.store().map(|s| {
                                let pid = s.get(fid).map(|n| n.parent).filter(|p| p.is_some());
                                (s.full_path(fid), pid)
                            })
                        })
                    }
                    _ => None,
                };
                if let Some((p, pid)) = file_info {
                    match EditorDoc::open(&p) {
                        Ok(doc) => {
                            editor_overlay = Some(EditorOverlay {
                                doc,
                                scroll_row: 0,
                                scroll_col: 0,
                                parent_dir_id: pid,
                                find_mode: false,
                                find_query: String::new(),
                                confirm_quit: false,
                                message: String::new(),
                            });
                        }
                        Err(e) => status_msg = e,
                    }
                } else {
                    status_msg = if lang == Lang::De {
                        "Editor (e/F4) ist für Textdateien verfügbar.".into()
                    } else {
                        "Editor (e/F4) is available for text files.".into()
                    };
                }
            }
            InputEvent::Char(']') => {
                if move_targets.len() > 1 {
                    active_move_target = (active_move_target + 1) % move_targets.len();
                    let mt = &move_targets[active_move_target];
                    status_msg = format!(
                        "{} {}: {} ({})",
                        if lang == Lang::De { "Ziel" } else { "Target" },
                        active_move_target + 1,
                        mt.label,
                        mt.path.display()
                    );
                }
            }
            InputEvent::Char('[') => {
                if move_targets.len() > 1 {
                    active_move_target = if active_move_target == 0 {
                        move_targets.len() - 1
                    } else {
                        active_move_target - 1
                    };
                    let mt = &move_targets[active_move_target];
                    status_msg = format!(
                        "{} {}: {} ({})",
                        if lang == Lang::De { "Ziel" } else { "Target" },
                        active_move_target + 1,
                        mt.label,
                        mt.path.display()
                    );
                }
            }
            InputEvent::Char('u') => {
                let recent = ActionLog::read_recent(30);
                let reversible = recent.into_iter().find(ActionLogEntry::can_undo);
                if let Some(entry) = reversible {
                    let undo_cleaned = if entry.kind == ActionKind::Trash {
                        entry.bytes
                    } else {
                        0
                    };
                    let pane = panes[active_pane].as_mut().unwrap();
                    let mut anchor = capture_cursor_anchor(
                        &mut pane.vm,
                        pane.tab,
                        pane.cursor,
                        pane.scroll,
                        ids!(pane),
                        &[],
                        true,
                    );
                    match pane.vm.dispatch(Command::UndoLogEntry(entry)) {
                        Ok(CommandOutcome::Undone {
                            restored_path,
                            refresh_dirs,
                        }) => {
                            anchor.candidate_paths.insert(0, restored_path.clone());
                            session_cleaned = session_cleaned.saturating_sub(undo_cleaned);
                            for rid in refresh_dirs {
                                let _ = pane.vm.dispatch(Command::RefreshSubtree {
                                    id: rid,
                                    options: scan_opts.clone(),
                                });
                            }
                            restore_cursor_anchor(
                                &anchor,
                                &mut pane.vm,
                                pane.tab,
                                &mut pane.cursor,
                                &mut pane.scroll,
                                active_list_h,
                                ids!(pane),
                            );
                            status_msg = if lang == Lang::De {
                                format!("Rückgängig: {}", restored_path.display())
                            } else {
                                format!("Undone: {}", restored_path.display())
                            };
                        }
                        Ok(_) => {}
                        Err(e) => {
                            status_msg = format!(
                                "{}: {e}",
                                if lang == Lang::De {
                                    "Undo-Fehler"
                                } else {
                                    "Undo error"
                                }
                            )
                        }
                    }
                } else {
                    status_msg = if lang == Lang::De {
                        "Keine rückgängig machbare Aktion gefunden.".into()
                    } else {
                        "No reversible action found.".into()
                    };
                }
            }
            InputEvent::Left | InputEvent::Char('h') => {
                let pane = panes[active_pane].as_mut().unwrap();
                if pane.tab == Tab::Details {
                    if let Some(row) = pane.vm.visible_rows().get(pane.cursor).copied() {
                        if row.is_dir && row.is_expanded && row.id != NodeId::ROOT {
                            let _ = pane.vm.dispatch(Command::ToggleExpand(row.id));
                        } else if row.id != NodeId::ROOT {
                            if let Some(parent_id) = pane
                                .vm
                                .store()
                                .and_then(|s| s.get(row.id))
                                .map(|n| n.parent)
                            {
                                if let Some(pos) = pane
                                    .vm
                                    .visible_rows()
                                    .iter()
                                    .position(|r| r.id == parent_id)
                                {
                                    pane.cursor = pos;
                                }
                            }
                        }
                    }
                }
            }
            InputEvent::Char('r') | InputEvent::CtrlR => {
                let pane = panes[active_pane].as_mut().unwrap();
                if pane.tab == Tab::Details {
                    let target = pane
                        .vm
                        .visible_rows()
                        .get(pane.cursor)
                        .copied()
                        .and_then(|row| {
                            if row.is_dir {
                                Some(row.id)
                            } else {
                                pane.vm
                                    .store()
                                    .and_then(|s| s.get(row.id))
                                    .map(|n| n.parent)
                                    .filter(|p| p.is_some())
                            }
                        });
                    if let Some(dir_id) = target {
                        let anchor = capture_cursor_anchor(
                            &mut pane.vm,
                            pane.tab,
                            pane.cursor,
                            pane.scroll,
                            ids!(pane),
                            &[],
                            true,
                        );
                        match pane.vm.dispatch(Command::RefreshSubtree {
                            id: dir_id,
                            options: scan_opts.clone(),
                        }) {
                            Ok(CommandOutcome::Refreshed {
                                delta,
                                scan_elapsed: se,
                                merge_elapsed: me,
                                ..
                            }) => {
                                restore_cursor_anchor(
                                    &anchor,
                                    &mut pane.vm,
                                    pane.tab,
                                    &mut pane.cursor,
                                    &mut pane.scroll,
                                    active_list_h,
                                    ids!(pane),
                                );
                                let sign = if delta.delta_allocated >= 0 { "+" } else { "-" };
                                status_msg = format!(
                                    "Refresh OK: {:.2} ms (Merge {:.2} ms) • Delta {sign}{}",
                                    (se + me).as_secs_f64() * 1000.0,
                                    me.as_secs_f64() * 1000.0,
                                    fmt_size(delta.delta_allocated.unsigned_abs(), lang),
                                );
                            }
                            Ok(_) => {}
                            Err(e) => {
                                status_msg = format!(
                                    "{}: {e}",
                                    if lang == Lang::De {
                                        "Refresh-Fehler"
                                    } else {
                                        "Refresh error"
                                    }
                                )
                            }
                        }
                    }
                }
            }
            InputEvent::F8 | InputEvent::Char('d') | InputEvent::Delete => {
                let targets = panes[active_pane].as_mut().unwrap().resolve_targets();
                if targets.is_empty() {
                    status_msg = if lang == Lang::De {
                        "Wurzelordner kann nicht gelöscht werden.".into()
                    } else {
                        "Cannot delete root directory.".into()
                    };
                } else {
                    confirm = Some(ConfirmMode::Trash(targets));
                }
            }
            InputEvent::ShiftF8 | InputEvent::Char('D') => {
                let targets = panes[active_pane].as_mut().unwrap().resolve_targets();
                if !targets.is_empty() {
                    confirm = Some(ConfirmMode::Permanent(targets));
                }
            }
            InputEvent::Char('s') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let (next_sort, desc) = match (pane.vm.sort_key(), pane.vm.sort_desc()) {
                    (SortKey::Allocated, _) => (SortKey::Logical, true),
                    (SortKey::Logical, _) => (SortKey::Files, true),
                    (SortKey::Files, _) => (SortKey::Dirs, true),
                    (SortKey::Dirs, _) => (SortKey::Modified, true),
                    (SortKey::Modified, _) => (SortKey::Name, false),
                    (SortKey::Name, false) => (SortKey::Name, true),
                    (SortKey::Name, true) => (SortKey::Allocated, true),
                };
                let _ = pane.vm.dispatch(Command::SetSort {
                    key: next_sort,
                    descending: desc,
                });
                let arrow = if desc { "▼" } else { "▲" };
                status_msg = format!(
                    "Sort: {} {arrow}  (S: ▲/▼)",
                    sort_key_label(next_sort, lang)
                );
            }
            InputEvent::Char('S') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let key = pane.vm.sort_key();
                let desc = !pane.vm.sort_desc();
                let _ = pane.vm.dispatch(Command::SetSort {
                    key,
                    descending: desc,
                });
                let arrow = if desc { "▼" } else { "▲" };
                status_msg = format!("Sort: {} {arrow}  (s: Spalte)", sort_key_label(key, lang));
            }
            InputEvent::Char('E') => {
                let pane = panes[active_pane].as_mut().unwrap();
                pane.marked.clear();
                pane.tab = if pane.tab == Tab::Errors {
                    Tab::Details
                } else {
                    Tab::Errors
                };
                pane.cursor = 0;
                pane.scroll = 0;
            }
            InputEvent::Char('l') => {
                lang = if lang == Lang::De { Lang::En } else { Lang::De };
                let _ = save_shared_settings_patch(&SharedSettingsPatch {
                    lang: Some(lang.as_config_str()),
                    ..Default::default()
                });
            }
            InputEvent::Char('i') => {
                // "What is this, can it go?" – how to free the space.
                let pane = panes[active_pane].as_mut().unwrap();
                status_msg = match pane
                    .cursor_node()
                    .and_then(|id| pane.explain_node(id, lang))
                {
                    Some(e) => format!(
                        "{}: {}",
                        e.verdict.label(lang == Lang::De),
                        e.how.replace('`', "")
                    ),
                    None => if lang == Lang::De {
                        "Zu diesem Eintrag ist nichts Besonderes bekannt."
                    } else {
                        "Nothing special is known about this entry."
                    }
                    .to_string(),
                };
            }
            InputEvent::Char('C') => {
                heatmap = heatmap.next();
                let _ = save_shared_settings_patch(&SharedSettingsPatch {
                    heatmap_preset: Some(heatmap.as_config_str()),
                    ..Default::default()
                });
                status_msg = format!("Heatmap: {}", heatmap.label(lang));
            }
            InputEvent::Char('1') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let _ = pane.vm.dispatch(Command::ExpandToDepth(1));
                pane.cursor = 0;
            }
            InputEvent::Char('2') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let _ = pane.vm.dispatch(Command::ExpandToDepth(2));
                pane.cursor = 0;
            }
            InputEvent::Char('3') => {
                let pane = panes[active_pane].as_mut().unwrap();
                let _ = pane.vm.dispatch(Command::ExpandToDepth(3));
                pane.cursor = 0;
            }
            _ => {}
        }
    }

    drop(guard);
    if session_cleaned > 0 {
        let size = fmt_size(session_cleaned, lang);
        if lang == Lang::De {
            println!(
                "k-dirsize: {size} aufgeräumt. Wenn es geholfen hat: ♥ {}",
                dirsize_core::KO_FI_URL
            );
        } else {
            println!(
                "k-dirsize: {size} cleaned up. If it helped: ♥ {}",
                dirsize_core::KO_FI_URL
            );
        }
    }
    Ok(())
}
