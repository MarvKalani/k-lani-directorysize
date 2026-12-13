use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_frame(
    buf: &mut String,
    pane: &mut PaneState,
    cols: usize,
    list_height: usize,
    lang: Lang,
    heatmap: Heatmap,
    mc_features: McFeatures,
    confirm: Option<&ConfirmMode>,
    target_prompt: Option<&TargetPrompt>,
    move_targets: &[MoveTarget],
    active_move_target: usize,
    status_msg: &str,
) {
    buf.clear();
    buf.push_str("\x1b[H");
    draw_full_width_pane(buf, pane, true, cols, list_height, lang, heatmap, false);
    draw_bottom_chrome(
        buf,
        pane,
        cols,
        lang,
        false,
        mc_features,
        confirm,
        target_prompt,
        move_targets,
        active_move_target,
        status_msg,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_dual_frame(
    buf: &mut String,
    left_p: &mut PaneState,
    right_p: &mut PaneState,
    active_pane: usize,
    side_by_side: bool,
    cols: usize,
    pane0_h: usize,
    pane1_h: usize,
    lang: Lang,
    heatmap: Heatmap,
    mc_features: McFeatures,
    confirm: Option<&ConfirmMode>,
    target_prompt: Option<&TargetPrompt>,
    status_msg: &str,
) {
    use std::fmt::Write;
    buf.clear();
    buf.push_str("\x1b[H");

    if !side_by_side {
        // Oben / Unten (bei schmalen Terminals oder per `W` gewählt)
        draw_full_width_pane(
            buf,
            left_p,
            active_pane == 0,
            cols,
            pane0_h,
            lang,
            heatmap,
            true,
        );
        draw_full_width_pane(
            buf,
            right_p,
            active_pane == 1,
            cols,
            pane1_h,
            lang,
            heatmap,
            true,
        );
    } else {
        // Links | Rechts (klassischer Norton Commander / MC Dual-Pane!)
        let left_w = cols / 2;
        let right_w = cols.saturating_sub(left_w + 1);
        let sep = "\x1b[38;2;71;85;105m│\x1b[0m";

        let l_rows = left_p.vm.visible_rows().to_vec();
        let r_rows = right_p.vm.visible_rows().to_vec();
        let l_sort = (left_p.vm.sort_key(), left_p.vm.sort_desc());
        let r_sort = (right_p.vm.sort_key(), right_p.vm.sort_desc());

        // Zeile 1: Beide Panel-Kopfzeilen nebeneinander
        let l_hdr = format_dual_pane_title(left_p, active_pane == 0, left_w, lang);
        let r_hdr = format_dual_pane_title(right_p, active_pane == 1, right_w, lang);
        let _ = writeln!(buf, "{l_hdr}{sep}{r_hdr}\x1b[0m\x1b[K\r");

        // Zeile 2: Beide Spaltenheader nebeneinander (mit Sortier-Pfeil!)
        let l_col = format_dual_col_header(left_p.tab, l_sort.0, l_sort.1, left_w, lang);
        let r_col = format_dual_col_header(right_p.tab, r_sort.0, r_sort.1, right_w, lang);
        let _ = writeln!(buf, "{l_col}{sep}{r_col}\x1b[0m\x1b[K\r");

        // Zeilen 3..: Beide Panels parallel nebeneinander
        for line_idx in 0..pane0_h {
            let l_cell = render_dual_row_cell(
                left_p,
                &l_rows,
                line_idx,
                active_pane == 0,
                left_w,
                lang,
                heatmap,
            );
            let r_cell = render_dual_row_cell(
                right_p,
                &r_rows,
                line_idx,
                active_pane == 1,
                right_w,
                lang,
                heatmap,
            );
            let _ = writeln!(buf, "{l_cell}{sep}{r_cell}\x1b[0m\x1b[K\r");
        }
    }

    let active = if active_pane == 0 { left_p } else { right_p };
    draw_bottom_chrome(
        buf,
        active,
        cols,
        lang,
        true,
        mc_features,
        confirm,
        target_prompt,
        &[],
        0,
        status_msg,
    );
}

fn format_dual_pane_title(pane: &PaneState, is_active: bool, width: usize, lang: Lang) -> String {
    let tab_tag = match (pane.tab, lang) {
        (Tab::Details, _) => "",
        (Tab::TopFiles, Lang::De) => "[Top] ",
        (Tab::TopFiles, Lang::En) => "[Top] ",
        (Tab::Cleanup, Lang::De) => "[Aufr] ",
        (Tab::Cleanup, Lang::En) => "[Clean] ",
        (Tab::Extensions, Lang::De) => "[Typ] ",
        (Tab::Extensions, Lang::En) => "[Ext] ",
        (Tab::Errors, Lang::De) => "[Err] ",
        (Tab::Errors, Lang::En) => "[Err] ",
    };
    let prefix = if is_active { "▶ " } else { "  " };
    let raw = format!("{prefix}{tab_tag}{}", pane.root_path.display());
    let style = if is_active {
        "\x1b[48;2;24;42;68m\x1b[38;2;56;189;248m\x1b[1m"
    } else {
        "\x1b[48;2;20;25;36m\x1b[38;2;148;163;184m"
    };
    format!("{style}{}\x1b[0m", truncate_chars(&raw, width))
}

fn format_dual_col_header(
    tab: Tab,
    sort_key: SortKey,
    sort_desc: bool,
    width: usize,
    lang: Lang,
) -> String {
    let arrow = if sort_desc { "▼" } else { "▲" };
    let base = "\x1b[48;2;18;22;32m\x1b[38;2;164;176;198m\x1b[1m";
    let hi = "\x1b[48;2;18;22;32m\x1b[38;2;56;189;248m\x1b[1m";
    if tab != Tab::Details {
        let lbl = match (tab, lang) {
            (Tab::TopFiles, Lang::De) => "  Größe     Pfad",
            (Tab::TopFiles, Lang::En) => "  Size      Path",
            (Tab::Cleanup, Lang::De) => "  Belegt    Fund",
            (Tab::Cleanup, Lang::En) => "  Alloc     Find",
            (Tab::Extensions, Lang::De) => "  Dateityp        Belegt",
            (Tab::Extensions, Lang::En) => "  Extension       Alloc",
            _ => "  Fehler / Errors",
        };
        return format!("{base}{}\x1b[0m", truncate_chars(lbl, width));
    }
    let show_bar = width >= 54;
    let sz_w = 10usize;
    let bar_w = if show_bar { 7usize } else { 0usize };
    let name_w = width.saturating_sub(2 + sz_w + 1 + bar_w).max(10);
    let name_lbl = if sort_key == SortKey::Name {
        format!("Name {arrow}")
    } else {
        "Name".into()
    };
    let (sz_base, sz_active) = match (sort_key, lang) {
        (SortKey::Logical, Lang::De) => ("Größe", true),
        (SortKey::Logical, Lang::En) => ("Size", true),
        (SortKey::Allocated, Lang::De) => ("Belegt", true),
        (SortKey::Allocated, Lang::En) => ("Alloc", true),
        (SortKey::Files, Lang::De) => ("Dat.", true),
        (SortKey::Files, Lang::En) => ("Files", true),
        (SortKey::Dirs, Lang::De) => ("Verz.", true),
        (SortKey::Dirs, Lang::En) => ("Dirs", true),
        (SortKey::Modified, Lang::De) => ("Zeit", true),
        (SortKey::Modified, Lang::En) => ("Date", true),
        (_, Lang::De) => ("Belegt", false),
        (_, Lang::En) => ("Alloc", false),
    };
    let sz_lbl = if sz_active {
        format!("{sz_base} {arrow}")
    } else {
        sz_base.into()
    };
    let n_cell = truncate_chars(&name_lbl, name_w);
    let n_styled = if sort_key == SortKey::Name {
        format!("{hi}{n_cell}{base}")
    } else {
        n_cell
    };
    let s_cell = format!("{sz_lbl:>sz_w$}");
    let s_styled = if sz_active {
        format!("{hi}{s_cell}{base}")
    } else {
        s_cell
    };
    let tail = if show_bar { "   %   " } else { "" };
    format!("{base}  {n_styled} {s_styled}{tail}\x1b[0m")
}

fn render_dual_row_cell(
    pane: &PaneState,
    rows_snapshot: &[dirsize_viewmodel::VisibleRow],
    line_idx: usize,
    is_active_pane: bool,
    width: usize,
    lang: Lang,
    heatmap: Heatmap,
) -> String {
    let item_idx = pane.scroll + line_idx;
    let is_sel = item_idx == pane.cursor;
    let Some(store) = pane.vm.store() else {
        return " ".repeat(width);
    };
    let row_node_id = match pane.tab {
        Tab::Details => rows_snapshot.get(item_idx).map(|r| r.id),
        Tab::TopFiles | Tab::Cleanup => ids!(pane).get(item_idx).copied(),
        _ => None,
    };
    let is_marked = row_node_id
        .map(|id| pane.marked.contains(&id))
        .unwrap_or(false);
    let marker = match (
        is_sel && is_active_pane,
        is_sel && !is_active_pane,
        is_marked,
    ) {
        (true, _, true) => "▶✓",
        (true, _, false) => "▶ ",
        (false, true, true) => "·✓",
        (false, true, false) => "· ",
        (false, false, true) => " ✓",
        (false, false, false) => "  ",
    };
    let sel_start = if is_sel && is_active_pane {
        "\x1b[48;2;34;64;104m\x1b[38;2;245;250;255m\x1b[1m"
    } else if is_sel {
        "\x1b[48;2;28;34;48m\x1b[38;2;200;212;228m"
    } else if is_marked {
        "\x1b[48;2;54;44;18m\x1b[38;2;250;204;21m\x1b[1m"
    } else {
        ""
    };

    match pane.tab {
        Tab::Details => {
            if let Some(row) = rows_snapshot.get(item_idx) {
                let indent_len = (row.depth as usize * 2).min(14);
                let indent = " ".repeat(indent_len);
                let icon = if row.is_dir {
                    if row.is_expanded {
                        "▾ "
                    } else {
                        "▸ "
                    }
                } else if row.is_symlink {
                    "↪ "
                } else {
                    "  "
                };
                let raw_name = format!("{indent}{icon}{}", store.name_lossy(row.id));
                let show_bar = width >= 54;
                let sz_w = 10usize;
                let bar_w = if show_bar { 7usize } else { 0usize };
                let name_w = width.saturating_sub(2 + sz_w + 1 + bar_w).max(10);
                let name_col = truncate_name_mid(&raw_name, name_w);
                let sz = fmt_size(row.allocated_size, lang);
                if show_bar {
                    let ratio = row.percent_of_parent.clamp(0.0, 1.0);
                    let bar = render_heat_bar(ratio, 6, heatmap, is_sel && is_active_pane);
                    format!("{sel_start}{marker}{name_col} {sz:>sz_w$} {bar}\x1b[0m")
                } else {
                    format!("{sel_start}{marker}{name_col} {sz:>sz_w$}\x1b[0m")
                }
            } else {
                " ".repeat(width)
            }
        }
        Tab::Cleanup => {
            if let Some(f) = pane.cleanup_cache.get(item_idx) {
                let sz = fmt_size(f.bytes, lang);
                let path_w = width.saturating_sub(13).max(8);
                let full = store.full_path(f.node).to_string_lossy().into_owned();
                let shown = truncate_path_left(&full, path_w);
                let pad = path_w.saturating_sub(shown.chars().count());
                format!(
                    "{sel_start}{marker}{sz:>9} {shown}{}\x1b[0m",
                    " ".repeat(pad)
                )
            } else {
                " ".repeat(width)
            }
        }
        Tab::TopFiles => {
            if let Some(&fid) = pane.top_files_cache.get(item_idx) {
                if let Some(n) = store.get(fid) {
                    let sz = fmt_size(n.allocated_size, lang);
                    let path_w = width.saturating_sub(13).max(8);
                    let full = store.full_path(fid).to_string_lossy().into_owned();
                    let shown = truncate_path_left(&full, path_w);
                    let pad = path_w.saturating_sub(shown.chars().count());
                    format!(
                        "{sel_start}{marker}{sz:>9} {shown}{}\x1b[0m",
                        " ".repeat(pad)
                    )
                } else {
                    " ".repeat(width)
                }
            } else {
                " ".repeat(width)
            }
        }
        Tab::Extensions => {
            if let Some((ext, st)) = pane.ext_cache.get(item_idx) {
                let line = format!(
                    "{marker}{:<13} {:>10}",
                    truncate_chars(&dirsize_core::ext_display(ext, lang == Lang::De), 13)
                        .trim_end(),
                    fmt_size(st.allocated_size, lang)
                );
                format!("{sel_start}{}\x1b[0m", truncate_chars(&line, width))
            } else {
                " ".repeat(width)
            }
        }
        Tab::Errors => {
            if let Some(text) = pane.error_tab_lines(lang).get(item_idx) {
                let line = format!("{marker}{text}");
                format!("{sel_start}{}\x1b[0m", truncate_chars(&line, width))
            } else {
                " ".repeat(width)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_full_width_pane(
    buf: &mut String,
    pane: &mut PaneState,
    is_active: bool,
    cols: usize,
    list_height: usize,
    lang: Lang,
    heatmap: Heatmap,
    show_active_indicator: bool,
) {
    use std::fmt::Write;
    let rows_snapshot = pane.vm.visible_rows().to_vec();
    let store = pane.vm.store().unwrap();

    let tab_label = match (pane.tab, lang) {
        (Tab::Details, _) => "[Details]",
        (Tab::TopFiles, Lang::De) => "[Top-100 Dateien]",
        (Tab::TopFiles, Lang::En) => "[Top 100 Files]",
        (Tab::Cleanup, Lang::De) => "[Aufräumen]",
        (Tab::Cleanup, Lang::En) => "[Cleanup]",
        (Tab::Extensions, Lang::De) => "[Dateitypen]",
        (Tab::Extensions, Lang::En) => "[File Types]",
        (Tab::Errors, Lang::De) => "[Fehler]",
        (Tab::Errors, Lang::En) => "[Errors]",
    };
    let lead = if show_active_indicator {
        if is_active {
            " ▶ "
        } else {
            "   "
        }
    } else {
        " "
    };
    let hdr = if pane.total_errors > 0 {
        format!(
            "{lead}k-dirsize {tab_label} | {} | Err: {} (E)",
            pane.root_path.display(),
            pane.total_errors,
        )
    } else {
        format!("{lead}k-dirsize {tab_label} | {}", pane.root_path.display())
    };
    let hdr = if pane.tab == Tab::TopFiles {
        format!(
            "Top · / Filter · X Export · {} | {hdr}",
            dirsize_core::sanitize_terminal_text(&pane.top_filter)
        )
    } else {
        hdr
    };
    let title_style = if is_active {
        "\x1b[48;2;24;32;48m\x1b[38;2;56;189;248m\x1b[1m"
    } else {
        "\x1b[48;2;20;24;34m\x1b[38;2;148;163;184m"
    };
    // Ko-fi on the right of the title, like the button in the desktop app: only in the single
    // pane view and only when the title still fits next to it. The full URL lets terminals link it.
    let kofi = format!("♥ {} ", dirsize_core::KO_FI_URL);
    let gap = cols.saturating_sub(hdr.chars().count() + kofi.chars().count());
    if !show_active_indicator && gap >= 2 {
        let _ = writeln!(
            buf,
            "{title_style}{hdr}{}\x1b[0m\x1b[48;2;24;32;48m\x1b[38;2;244;114;182m{kofi}\x1b[0m\x1b[K\r",
            " ".repeat(gap)
        );
    } else {
        let _ = writeln!(
            buf,
            "{title_style}{}\x1b[0m\x1b[K\r",
            truncate_chars(&hdr, cols)
        );
    }

    let wide = cols >= 106;
    let cur_sort = pane.vm.sort_key();
    let sort_arrow = if pane.vm.sort_desc() { "▼" } else { "▲" };
    let hdr_base = "\x1b[48;2;18;22;32m\x1b[38;2;164;176;198m\x1b[1m";
    let hdr_active = "\x1b[48;2;18;22;32m\x1b[38;2;56;189;248m\x1b[1m";

    match pane.tab {
        Tab::Details => {
            let col_cell = |label: &str, width: usize, right: bool, active: bool| -> String {
                let text = if active {
                    format!("{label} {sort_arrow}")
                } else {
                    label.to_string()
                };
                let padded = if right {
                    format!("{text:>width$}")
                } else {
                    truncate_chars(&text, width)
                };
                if active {
                    format!("{hdr_active}{padded}{hdr_base}")
                } else {
                    padded
                }
            };
            if wide {
                let name_w = cols.saturating_sub(70).max(20);
                let (n, sz, al, fi, di, pc, mt) = if lang == Lang::De {
                    (
                        "Name",
                        "Größe",
                        "Belegt",
                        "Dateien",
                        "Verz.",
                        "% Anteil",
                        "Änderung",
                    )
                } else {
                    (
                        "Name", "Size", "Alloc", "Files", "Dirs", "% Share", "Modified",
                    )
                };
                let c_name = col_cell(n, name_w, false, cur_sort == SortKey::Name);
                let c_sz = col_cell(sz, 9, true, cur_sort == SortKey::Logical);
                let c_al = col_cell(al, 9, true, cur_sort == SortKey::Allocated);
                let c_fi = col_cell(fi, 9, true, cur_sort == SortKey::Files);
                let c_di = col_cell(di, 7, true, cur_sort == SortKey::Dirs);
                let c_mt = col_cell(mt, 10, true, cur_sort == SortKey::Modified);
                let _ = writeln!(
                    buf,
                    "{hdr_base}  {c_name} {c_sz} {c_al} {c_fi} {c_di}  {:^14} {c_mt}\x1b[0m\x1b[K\r",
                    pc
                );
            } else {
                let name_w = cols.saturating_sub(36).max(16);
                let c_name = col_cell("Name", name_w, false, cur_sort == SortKey::Name);
                let (sz_lbl, sz_active) = match (cur_sort, lang) {
                    (SortKey::Logical, Lang::De) => ("Größe", true),
                    (SortKey::Logical, Lang::En) => ("Size", true),
                    (SortKey::Allocated, Lang::De) => ("Belegt", true),
                    (SortKey::Allocated, Lang::En) => ("Alloc", true),
                    (_, Lang::De) => ("Belegt", false),
                    (_, Lang::En) => ("Alloc", false),
                };
                let (f_lbl, f_active) = match (cur_sort, lang) {
                    (SortKey::Files, Lang::De) => ("Dat.", true),
                    (SortKey::Files, Lang::En) => ("File", true),
                    (SortKey::Dirs, Lang::De) => ("Verz", true),
                    (SortKey::Dirs, Lang::En) => ("Dirs", true),
                    (SortKey::Modified, Lang::De) => ("Zeit", true),
                    (SortKey::Modified, Lang::En) => ("Date", true),
                    (_, Lang::De) => ("Dat.", false),
                    (_, Lang::En) => ("File", false),
                };
                let c_sz = col_cell(sz_lbl, 10, true, sz_active);
                let c_fi = col_cell(f_lbl, 6, true, f_active);
                let _ = writeln!(
                    buf,
                    "{hdr_base}  {c_name} {c_sz}  {:^14} {c_fi}\x1b[0m\x1b[K\r",
                    "%"
                );
            }
        }
        Tab::TopFiles => {
            let path_w = cols.saturating_sub(44).max(20);
            let header_line = format!(
                "  {:>3} {:>10}  {:^14} {:>10}  {:<path_w$}",
                "#",
                if lang == Lang::De { "Belegt" } else { "Alloc" },
                "%",
                if lang == Lang::De { "Datum" } else { "Date" },
                if lang == Lang::De { "Pfad" } else { "Path" }
            );
            let _ = writeln!(
                buf,
                "{hdr_base}{}\x1b[0m\x1b[K\r",
                truncate_chars(&header_line, cols)
            );
        }
        Tab::Cleanup => {
            let find_w = pane.cleanup_find_width(cols, lang);
            let header_line = format!(
                "  {:>10}  {:>9}  {:<find_w$} {}",
                if lang == Lang::De { "Belegt" } else { "Alloc" },
                if lang == Lang::De {
                    "Geändert"
                } else {
                    "Changed"
                },
                if lang == Lang::De { "Fund" } else { "Find" },
                if lang == Lang::De { "Pfad" } else { "Path" }
            );
            let _ = writeln!(
                buf,
                "{hdr_base}{}\x1b[0m\x1b[K\r",
                truncate_chars(&header_line, cols)
            );
        }
        Tab::Extensions => {
            let header_line = format!(
                "  {:<18} {:>11}  {:^16} {:>12}",
                if lang == Lang::De {
                    "Dateityp"
                } else {
                    "Extension"
                },
                if lang == Lang::De { "Belegt" } else { "Alloc" },
                "%",
                if lang == Lang::De { "Dateien" } else { "Files" }
            );
            let _ = writeln!(
                buf,
                "{hdr_base}{}\x1b[0m\x1b[K\r",
                truncate_chars(&header_line, cols)
            );
        }
        Tab::Errors => {
            let header_line = if lang == Lang::De {
                "  Laufwerk und übersprungene Pfade"
            } else {
                "  Drive check and skipped paths"
            };
            let _ = writeln!(
                buf,
                "{hdr_base}{}\x1b[0m\x1b[K\r",
                truncate_chars(header_line, cols)
            );
        }
    }

    let error_lines = if pane.tab == Tab::Errors {
        pane.error_tab_lines(lang)
    } else {
        Vec::new()
    };
    for line_idx in 0..list_height {
        let item_idx = pane.scroll + line_idx;
        let is_sel = item_idx == pane.cursor;
        let row_node_id = match pane.tab {
            Tab::Details => rows_snapshot.get(item_idx).map(|r| r.id),
            Tab::TopFiles | Tab::Cleanup => ids!(pane).get(item_idx).copied(),
            _ => None,
        };
        let is_marked = row_node_id
            .map(|id| pane.marked.contains(&id))
            .unwrap_or(false);
        let marker = match (is_sel && is_active, is_sel && !is_active, is_marked) {
            (true, _, true) => "▶✓",
            (true, _, false) => "▶ ",
            (false, true, true) => "·✓",
            (false, true, false) => "· ",
            (false, false, true) => " ✓",
            (false, false, false) => "  ",
        };
        let sel_start = if is_sel && is_active {
            "\x1b[48;2;34;64;104m\x1b[38;2;245;250;255m\x1b[1m"
        } else if is_sel {
            "\x1b[48;2;28;34;48m\x1b[38;2;200;212;228m"
        } else if is_marked {
            "\x1b[48;2;54;44;18m\x1b[38;2;250;204;21m\x1b[1m"
        } else {
            ""
        };

        buf.push_str(sel_start);

        match pane.tab {
            Tab::Details => {
                if let Some(row) = rows_snapshot.get(item_idx) {
                    let indent_len = (row.depth as usize * 2).min(24);
                    let indent = " ".repeat(indent_len);
                    let icon = if row.is_dir {
                        if row.is_expanded {
                            "▾ "
                        } else {
                            "▸ "
                        }
                    } else if row.is_symlink {
                        "↪ "
                    } else {
                        "  "
                    };
                    let raw_name = format!("{indent}{icon}{}", store.name_lossy(row.id));
                    let ratio = row.percent_of_parent.clamp(0.0, 1.0);
                    let pct_str = format!("{:>4.1}%", ratio * 100.0);
                    let bar = render_heat_bar(ratio, 8, heatmap, is_sel && is_active);

                    if wide {
                        let name_w = cols.saturating_sub(71).max(20);
                        let name_col = truncate_name_mid(&raw_name, name_w);
                        let f_cnt = if row.is_dir { row.file_count as u64 } else { 1 };
                        let d_cnt = if row.is_dir { row.dir_count as u64 } else { 0 };
                        let _ = write!(
                            buf,
                            "{marker}{name_col} {:>9} {:>9} {:>9} {:>7}  {bar}{sel_start} {pct_str} {:>10}",
                            fmt_size(row.logical_size, lang),
                            fmt_size(row.allocated_size, lang),
                            fmt_int(f_cnt, lang),
                            fmt_int(d_cnt, lang),
                            fmt_date(row.mtime_secs, lang),
                        );
                    } else {
                        let name_w = cols.saturating_sub(37).max(16);
                        let name_col = truncate_name_mid(&raw_name, name_w);
                        let _ = write!(
                            buf,
                            "{marker}{name_col} {:>10}  {bar}{sel_start} {pct_str} {:>6}",
                            fmt_size(row.allocated_size, lang),
                            if row.is_dir { row.file_count } else { 1 },
                        );
                    }
                }
            }
            Tab::Cleanup => {
                if let Some(f) = pane.cleanup_cache.get(item_idx) {
                    let de = lang == Lang::De;
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    let days = f.age_days(now);
                    let age = match (days, de) {
                        (0, true) => "heute".to_string(),
                        (0, false) => "today".to_string(),
                        (d, true) => format!("vor {d} T"),
                        (d, false) => format!("{d} d ago"),
                    };
                    let rule = &pane.cleanup_rules[f.rule];
                    let find_w = pane.cleanup_find_width(cols, lang);
                    let what = truncate_chars(
                        &format!("{} · {}", f.risk.label(de), rule.label(de)),
                        find_w,
                    );
                    let path_w = cols.saturating_sub(28 + find_w).max(20);
                    let full = store.full_path(f.node).to_string_lossy().into_owned();
                    let _ = write!(
                        buf,
                        "{marker}{sel_start}{:>10}  {:>9}  {:<find_w$} {}",
                        fmt_size(f.bytes, lang),
                        age,
                        what,
                        truncate_path_left(&full, path_w)
                    );
                }
            }
            Tab::TopFiles => {
                if let Some(&fid) = pane.top_files_cache.get(item_idx) {
                    if let Some(n) = store.get(fid) {
                        let max_sz = pane
                            .top_files_cache
                            .first()
                            .and_then(|&id| store.get(id))
                            .map(|x| x.allocated_size)
                            .unwrap_or(1)
                            .max(1);
                        let root_sz = store.root().allocated_size.max(1);
                        let rel = (n.allocated_size as f64 / max_sz as f64) as f32;
                        let share = (n.allocated_size as f64 / root_sz as f64) as f32;
                        let bar = render_heat_bar(rel, 8, heatmap, is_sel && is_active);
                        let path_w = cols.saturating_sub(45).max(20);
                        let full = store.full_path(fid).to_string_lossy().into_owned();
                        let _ = write!(
                            buf,
                            "{marker}{:>3} {:>10}  {bar}{sel_start} {:>4.1}% {:>10}  {}",
                            item_idx + 1,
                            fmt_size(n.allocated_size, lang),
                            share * 100.0,
                            fmt_date(n.mtime_secs, lang),
                            truncate_path_left(&full, path_w),
                        );
                    }
                }
            }
            Tab::Extensions => {
                if let Some((ext, st)) = pane.ext_cache.get(item_idx) {
                    let total_ext: u64 = pane
                        .ext_cache
                        .iter()
                        .map(|(_, s)| s.allocated_size)
                        .sum::<u64>()
                        .max(1);
                    let ratio = (st.allocated_size as f64 / total_ext as f64) as f32;
                    let bar = render_heat_bar(ratio, 10, heatmap, is_sel && is_active);
                    let _ = write!(
                        buf,
                        "{marker}{:<18} {:>11}  {bar}{sel_start} {:>4.1}% {:>12}",
                        truncate_chars(&dirsize_core::ext_display(ext, lang == Lang::De), 18)
                            .trim_end(),
                        fmt_size(st.allocated_size, lang),
                        ratio * 100.0,
                        fmt_int(st.file_count, lang),
                    );
                }
            }
            Tab::Errors => {
                if let Some(text) = error_lines.get(item_idx) {
                    let line = format!("{marker}{text}");
                    buf.push_str(&truncate_chars(&line, cols));
                }
            }
        }
        buf.push_str("\x1b[0m\x1b[K\r\n");
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_bottom_chrome(
    buf: &mut String,
    pane: &mut PaneState,
    cols: usize,
    lang: Lang,
    dual_pane: bool,
    mc_features: McFeatures,
    confirm: Option<&ConfirmMode>,
    target_prompt: Option<&TargetPrompt>,
    move_targets: &[MoveTarget],
    active_move_target: usize,
    status_msg: &str,
) {
    use std::fmt::Write;
    let rows_snapshot = pane.vm.visible_rows().to_vec();
    let store = pane.vm.store().unwrap();
    let mem = store.memory_stats();

    buf.push_str("\x1b[38;2;58;68;88m");
    for _ in 0..cols {
        buf.push('─');
    }
    buf.push_str("\x1b[0m\x1b[K\r\n");

    if let Some(tp) = target_prompt {
        let prompt_lbl = match (&tp.pending, lang) {
            (PendingAfterTarget::Mkdir(par), Lang::De) => {
                format!(
                    "Neuer Ordner in {}/ (Enter = Anlegen, Esc = Abbruch): ",
                    par.display()
                )
            }
            (PendingAfterTarget::Mkdir(par), Lang::En) => {
                format!(
                    "New folder in {}/ (Enter = Create, Esc = Cancel): ",
                    par.display()
                )
            }
            (PendingAfterTarget::Rename(_), Lang::De) => {
                "Umbenennen in (Enter = OK, Esc = Abbruch): ".to_string()
            }
            (PendingAfterTarget::Rename(_), Lang::En) => {
                "Rename to (Enter = OK, Esc = Cancel): ".to_string()
            }
            (PendingAfterTarget::NewFile(par), Lang::De) => {
                format!("Neue Datei in {}/ (öffnet Editor): ", par.display())
            }
            (PendingAfterTarget::NewFile(par), Lang::En) => {
                format!("New file in {}/ (opens editor): ", par.display())
            }
            (PendingAfterTarget::TopFilter, Lang::De) => {
                "Typ MiB Tage (z.B. *.jpg 10 30, * = alle): ".into()
            }
            (PendingAfterTarget::TopFilter, Lang::En) => {
                "Type MiB days (e.g. *.jpg 10 30, * = all): ".into()
            }
            (PendingAfterTarget::TopExport, _) => "Export · CSV / HTML / XLSX / PDF → ".into(),
            (PendingAfterTarget::Filter, Lang::De) => {
                "Live-Filter (leer = zurücksetzen): ".to_string()
            }
            (PendingAfterTarget::Filter, Lang::En) => "Live filter (empty = clear): ".to_string(),
            (PendingAfterTarget::TreeSearch, Lang::De) => {
                "Baum-Suche (Name oder Muster wie *.log): ".to_string()
            }
            (PendingAfterTarget::TreeSearch, Lang::En) => {
                "Tree search (name or pattern e.g. *.log): ".to_string()
            }
            (PendingAfterTarget::SelectPattern(true), Lang::De) => {
                "Muster markieren (z.B. *.log): ".to_string()
            }
            (PendingAfterTarget::SelectPattern(true), Lang::En) => {
                "Select pattern (e.g. *.log): ".to_string()
            }
            (PendingAfterTarget::SelectPattern(false), Lang::De) => {
                "Muster abwählen (z.B. *.log): ".to_string()
            }
            (PendingAfterTarget::SelectPattern(false), Lang::En) => {
                "Unselect pattern (e.g. *.log): ".to_string()
            }
            (PendingAfterTarget::ShellCmd(dir), Lang::De) => {
                format!("Shell-Befehl in {}: $ ", dir.display())
            }
            (PendingAfterTarget::ShellCmd(dir), Lang::En) => {
                format!("Shell command in {}: $ ", dir.display())
            }
            (PendingAfterTarget::Chmod(p), Lang::De) => {
                let cur = format_unix_mode(p)
                    .map(|(m, r)| format!("{m:04o} {r}"))
                    .unwrap_or_default();
                format!("Rechte ({cur}) -> z.B. +x, -x, 755, 644: ")
            }
            (PendingAfterTarget::Chmod(p), Lang::En) => {
                let cur = format_unix_mode(p)
                    .map(|(m, r)| format!("{m:04o} {r}"))
                    .unwrap_or_default();
                format!("Permissions ({cur}) -> e.g. +x, -x, 755, 644: ")
            }
            (PendingAfterTarget::ExtractArchive(_), Lang::De) => {
                "Archiv entpacken nach: ".to_string()
            }
            (PendingAfterTarget::ExtractArchive(_), Lang::En) => "Extract archive to: ".to_string(),
            (PendingAfterTarget::CreateArchive { .. }, Lang::De) => {
                "Archiv erstellen (.tar.gz / .zip): ".to_string()
            }
            (PendingAfterTarget::CreateArchive { .. }, Lang::En) => {
                "Create archive (.tar.gz / .zip): ".to_string()
            }
            (PendingAfterTarget::ChdirActive, Lang::De) => {
                "Ordner öffnen (Enter = OK, Esc = Abbruch): ".to_string()
            }
            (PendingAfterTarget::ChdirActive, Lang::En) => {
                "Open directory (Enter = OK, Esc = Cancel): ".to_string()
            }
            (_, Lang::De) => "Zielordner (Enter = OK, Esc = Abbruch): ".to_string(),
            (_, Lang::En) => "Target folder (Enter = OK, Esc = Cancel): ".to_string(),
        };
        let line = format!(" {prompt_lbl}{}_", tp.input);
        let _ = writeln!(
            buf,
            "\x1b[48;2;24;68;112m\x1b[38;2;255;255;255m\x1b[1m{}\x1b[0m\x1b[K\r",
            truncate_chars(&line, cols)
        );
    } else if let Some(mode) = confirm {
        let (ids, prompt, bg) = match (mode, lang) {
            (ConfirmMode::Trash(ids), Lang::De) => (
                ids,
                "IN PAPIERKORB verschieben? [y/n] -> ".to_string(),
                "\x1b[48;2;150;36;36m",
            ),
            (ConfirmMode::Trash(ids), Lang::En) => (
                ids,
                "MOVE TO TRASH? [y/n] -> ".to_string(),
                "\x1b[48;2;150;36;36m",
            ),
            (ConfirmMode::Permanent(ids), Lang::De) => (
                ids,
                "ENDGÜLTIG LÖSCHEN (kein Papierkorb!)? [y/n] -> ".to_string(),
                "\x1b[48;2;150;36;36m",
            ),
            (ConfirmMode::Permanent(ids), Lang::En) => (
                ids,
                "PERMANENTLY DELETE (no trash!)? [y/n] -> ".to_string(),
                "\x1b[48;2;150;36;36m",
            ),
            (ConfirmMode::Move(ids, mt), Lang::De) => (
                ids,
                format!(
                    "VERSCHIEBEN nach {} ({})? [y/n] -> ",
                    mt.label,
                    mt.path.display()
                ),
                "\x1b[48;2;24;98;74m",
            ),
            (ConfirmMode::Move(ids, mt), Lang::En) => (
                ids,
                format!("MOVE to {} ({})? [y/n] -> ", mt.label, mt.path.display()),
                "\x1b[48;2;24;98;74m",
            ),
            (ConfirmMode::Copy(ids, mt), Lang::De) => (
                ids,
                format!(
                    "KOPIEREN nach {} ({})? [y/n] -> ",
                    mt.label,
                    mt.path.display()
                ),
                "\x1b[48;2;32;82;140m",
            ),
            (ConfirmMode::Copy(ids, mt), Lang::En) => (
                ids,
                format!("COPY to {} ({})? [y/n] -> ", mt.label, mt.path.display()),
                "\x1b[48;2;32;82;140m",
            ),
        };
        let target_summary = if ids.len() == 1 {
            store.full_path(ids[0]).display().to_string()
        } else {
            let total_b: u64 = ids
                .iter()
                .filter_map(|&id| store.get(id).map(|n| n.allocated_size))
                .sum();
            let names: Vec<String> = ids
                .iter()
                .take(4)
                .map(|&id| store.name_lossy(id).into_owned())
                .collect();
            let suffix = if ids.len() > 4 { ", …" } else { "" };
            format!(
                "{} {} ({}): {}{suffix}",
                ids.len(),
                if lang == Lang::De { "Elem." } else { "items" },
                fmt_size(total_b, lang),
                names.join(", ")
            )
        };
        let line = format!(" {prompt}{target_summary}");
        let _ = writeln!(
            buf,
            "{bg}\x1b[38;2;255;255;255m\x1b[1m{}\x1b[0m\x1b[K\r",
            truncate_chars(&line, cols)
        );
    } else if !pane.marked.is_empty() {
        let raw: Vec<NodeId> = pane.marked.iter().copied().collect();
        let mut deduped = store.dedup_selection(&raw);
        deduped.sort_unstable();
        let total_b: u64 = deduped
            .iter()
            .filter_map(|&id| store.get(id).map(|n| n.allocated_size))
            .sum();
        let names: Vec<String> = deduped
            .iter()
            .take(5)
            .map(|&id| store.name_lossy(id).into_owned())
            .collect();
        let more = if deduped.len() > 5 { ", …" } else { "" };
        let target_note = if dual_pane {
            if lang == Lang::De {
                " | F5 Copy / F6 Move -> anderes Panel".to_string()
            } else {
                " | F5 Copy / F6 Move -> other pane".to_string()
            }
        } else if move_targets.len() == 1 {
            format!(" | Ziel: {}", move_targets[0].label)
        } else if move_targets.len() > 1 {
            format!(
                " | Ziel {}: {}",
                active_move_target + 1,
                move_targets[active_move_target].label
            )
        } else {
            String::new()
        };
        let summary = if lang == Lang::De {
            format!(
                " ✓ {} markiert ({}): {}{more}{target_note}  (x/Esc: leeren)",
                deduped.len(),
                fmt_size(total_b, lang),
                names.join(", "),
            )
        } else {
            format!(
                " ✓ {} marked ({}): {}{more}{target_note}  (x/Esc: clear)",
                deduped.len(),
                fmt_size(total_b, lang),
                names.join(", "),
            )
        };
        let _ = writeln!(
            buf,
            "\x1b[48;2;54;44;18m\x1b[38;2;250;204;21m\x1b[1m{}\x1b[0m\x1b[K\r",
            truncate_chars(&summary, cols)
        );
    } else {
        let cur_node_id = match pane.tab {
            Tab::Details => rows_snapshot.get(pane.cursor).map(|r| r.id),
            Tab::TopFiles | Tab::Cleanup => ids!(pane).get(pane.cursor).copied(),
            _ => None,
        };
        let target_badge = if dual_pane {
            String::new()
        } else if move_targets.len() == 1 {
            let mt = &move_targets[0];
            if lang == Lang::De {
                format!("Ziel: {}  |  ", mt.path.display())
            } else {
                format!("Target: {}  |  ", mt.path.display())
            }
        } else if move_targets.len() > 1 {
            let mut slots = String::new();
            for (i, mt) in move_targets.iter().enumerate() {
                if i > 0 {
                    slots.push(' ');
                }
                if i == active_move_target {
                    slots.push_str(&format!("[●{}:{}]", i + 1, mt.label));
                } else {
                    slots.push_str(&format!("[{}:{}]", i + 1, mt.label));
                }
            }
            format!("{slots}  |  ")
        } else {
            String::new()
        };
        if let Some(nid) = cur_node_id {
            // Vollen Dateinamen IMMER zuerst & gut lesbar anzeigen, damit bei langen Namen
            // (die in der Tabelle/im Split mit `…` gekürzt sind) sofort klar ist, worauf der Cursor steht!
            let name_clean = dirsize_core::sanitize_terminal_text(&store.name_lossy(nid));
            let is_dir = store.get(nid).map(|n| n.is_dir()).unwrap_or(false);
            let name_disp = if is_dir && !name_clean.ends_with('/') {
                format!("{name_clean}/")
            } else {
                name_clean
            };
            let full = store.full_path(nid);
            let parent_str = full
                .parent()
                .map(|p| dirsize_core::sanitize_terminal_text(&p.to_string_lossy()))
                .unwrap_or_default();
            let prefix = format!(" ▶ {name_disp}");
            let prefix_len = prefix.chars().count();
            // The drive hint is only a default: an explanation of the item under the cursor wins.
            let explanation =
                if status_msg.is_empty() || pane.space_hint(lang).as_deref() == Some(status_msg) {
                    pane.explain_node(nid, lang)
                } else {
                    None
                };
            let suffix_color = match explanation.as_ref().map(|e| e.verdict) {
                Some(dirsize_core::explain::Verdict::CanGo) => "\x1b[38;2;34;197;94m",
                Some(
                    dirsize_core::explain::Verdict::Review
                    | dirsize_core::explain::Verdict::UseTool,
                ) => "\x1b[38;2;245;158;11m",
                Some(dirsize_core::explain::Verdict::Keep) => "\x1b[38;2;96;165;250m",
                None => "\x1b[38;2;52;211;153m",
            };
            let suffix_raw = if let Some(e) = &explanation {
                format!(
                    "  ·  {}: {}  (i: {})",
                    e.verdict.label(lang == Lang::De),
                    e.what,
                    if lang == Lang::De { "wie" } else { "how" }
                )
            } else if !status_msg.is_empty() {
                let st = dirsize_core::sanitize_terminal_text(status_msg);
                if target_badge.is_empty() {
                    format!("  |  {st}")
                } else {
                    format!(
                        "  |  {st}  |  {}",
                        dirsize_core::sanitize_terminal_text(
                            target_badge.trim_end_matches("  |  ")
                        )
                    )
                }
            } else if !parent_str.is_empty() {
                if target_badge.is_empty() {
                    format!("  ·  {parent_str}")
                } else {
                    format!(
                        "  ·  {parent_str}  |  {}",
                        dirsize_core::sanitize_terminal_text(
                            target_badge.trim_end_matches("  |  ")
                        )
                    )
                }
            } else if !target_badge.is_empty() {
                format!(
                    "  |  {}",
                    dirsize_core::sanitize_terminal_text(target_badge.trim_end_matches("  |  "))
                )
            } else {
                String::new()
            };
            if prefix_len >= cols {
                let _ = writeln!(
                    buf,
                    "\x1b[38;2;248;250;252m\x1b[1m{}\x1b[0m\x1b[K\r",
                    truncate_chars(&prefix, cols)
                );
            } else {
                let rem = cols.saturating_sub(prefix_len);
                let suffix = if suffix_raw.chars().count() <= rem {
                    suffix_raw
                } else if !status_msg.is_empty() || explanation.is_some() {
                    truncate_chars(&suffix_raw, rem).trim_end().to_string()
                } else if rem > 6 {
                    format!(
                        "  ·  {}",
                        truncate_path_left(&parent_str, rem.saturating_sub(5))
                    )
                } else {
                    String::new()
                };
                let _ = writeln!(
                    buf,
                    "\x1b[38;2;248;250;252m\x1b[1m{prefix}\x1b[0m{suffix_color}{suffix}\x1b[0m\x1b[K\r"
                );
            }
        } else {
            let cur_path = pane.root_path.to_string_lossy().into_owned();
            let info = if status_msg.is_empty() {
                format!(" {target_badge}{cur_path}")
            } else {
                format!(" {status_msg}  |  {target_badge}{cur_path}")
            };
            let _ = writeln!(
                buf,
                "\x1b[38;2;52;211;153m{}\x1b[0m\x1b[K\r",
                truncate_chars(&info, cols)
            );
        }
    }

    // Zeile 1 des Footers: Dynamische Kontext-Shortcuts (nur aktivierte Module!) + dezente Performance-Infos ganz rechts!
    let mut sub_parts: Vec<&str> = Vec::new();
    if dual_pane {
        sub_parts.push(if lang == Lang::De {
            "Tab: Panel"
        } else {
            "Tab: Pane"
        });
        sub_parts.push("W: Layout");
        if mc_features.batch_select {
            sub_parts.push(if lang == Lang::De {
                "=: Vergl."
            } else {
                "=: Diff"
            });
        }
    } else {
        sub_parts.push("Space: Mark");
        sub_parts.push(if lang == Lang::De {
            "z: Ziel"
        } else {
            "z: Target"
        });
    }
    sub_parts.push("s/S: Sort");
    if mc_features.search_filter {
        sub_parts.push("/: Filter");
        sub_parts.push(if lang == Lang::De {
            "f: Suche"
        } else {
            "f: Find"
        });
    }
    if mc_features.file_ops {
        sub_parts.push("R: Rename");
    }
    if mc_features.pro_extras {
        sub_parts.push(if lang == Lang::De {
            "b: Fav"
        } else {
            "b: Bookmarks"
        });
    }
    if mc_features.shell_tools {
        sub_parts.push("!: Shell");
    }
    let sub_keys = format!(" {}", sub_parts.join(" | "));
    let sub_keys = sub_keys.as_str();
    let scan_ms = pane.scan_elapsed.as_secs_f64() * 1000.0;
    let perf_full = format!(
        "{} ({}T) {scan_ms:.1} ms | {:.1} B/Node ",
        pane.backend_name, pane.threads_used, mem.bytes_per_node
    );
    let perf_short = format!(
        "{scan_ms:.1} ms | {} Nodes ",
        fmt_int(mem.live_nodes as u64, lang)
    );
    let perf_tiny = format!("{scan_ms:.0}ms ");
    let left_len = sub_keys.chars().count();
    let perf_pick = if cols >= left_len + 2 + perf_full.chars().count() {
        Some(perf_full)
    } else if cols >= left_len + 2 + perf_short.chars().count() {
        Some(perf_short)
    } else if cols >= left_len + 1 + perf_tiny.chars().count() {
        Some(perf_tiny)
    } else {
        None
    };

    if let Some(perf) = perf_pick {
        let pad = cols.saturating_sub(left_len + perf.chars().count());
        let _ = writeln!(
            buf,
            "\x1b[48;2;20;24;33m\x1b[38;2;148;163;184m{}{}\x1b[38;2;100;116;139m{}\x1b[0m\x1b[K\r",
            sub_keys,
            " ".repeat(pad),
            perf
        );
    } else {
        let _ = writeln!(
            buf,
            "\x1b[48;2;20;24;33m\x1b[38;2;148;163;184m{}\x1b[0m\x1b[K\r",
            truncate_chars(sub_keys, cols)
        );
    }

    // Zeile 2 des Footers: Authentische Norton / Midnight Commander F1..F10 Funktionsleiste!
    let f_keys: &[(&str, &str)] = if lang == Lang::De {
        &[
            ("1", "Hilfe"),
            ("2", "Setup"),
            ("3", "View"),
            ("4", "Edit"),
            ("5", "Copy"),
            ("6", "Move"),
            ("7", "Mkdir"),
            ("8", "Lösch"),
            ("9", if dual_pane { "1Pane" } else { "Split" }),
            ("10", "Ende"),
        ]
    } else {
        &[
            ("1", "Help"),
            ("2", "Setup"),
            ("3", "View"),
            ("4", "Edit"),
            ("5", "Copy"),
            ("6", "Move"),
            ("7", "Mkdir"),
            ("8", "Del"),
            ("9", if dual_pane { "1Pane" } else { "Split" }),
            ("10", "Quit"),
        ]
    };
    let mut used_cols = 0usize;
    for (i, (num, lbl)) in f_keys.iter().enumerate() {
        let seg_len = num.chars().count() + lbl.chars().count() + usize::from(i > 0);
        if used_cols + seg_len > cols {
            break;
        }
        if i > 0 {
            buf.push_str("\x1b[48;2;14;18;26m ");
        }
        let _ = write!(
            buf,
            "\x1b[48;2;14;18;26m\x1b[38;2;241;245;249m\x1b[1m{num}\x1b[48;2;24;68;104m\x1b[38;2;224;242;254m{lbl}"
        );
        used_cols += seg_len;
    }
    buf.push_str("\x1b[0m\x1b[K");
}
