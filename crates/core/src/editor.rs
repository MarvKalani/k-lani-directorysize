use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

const MAX_EDIT_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_UNDO_HISTORY: usize = 128;
/// Speicherbudget für alle Undo-Snapshots zusammen. Jeder Snapshot ist eine Vollkopie des
/// Dokuments – ohne Budget könnten 128 × 16 MiB ≈ 2 GiB RAM belegt werden.
const UNDO_BYTE_BUDGET: usize = 96 * 1024 * 1024;

#[derive(Clone)]
struct EditorSnapshot {
    lines: Vec<String>,
    cursor_row: usize,
    cursor_col: usize,
    multi_row_anchor: Option<usize>,
    selection: Option<(usize, usize)>,
}

/// Berechnet die Start-Spalten (in Zeichen) der visuellen Teilzeilen einer Zeile bei
/// Zeilenumbruch auf `width` Spalten. Umgebrochen wird bevorzugt nach einem Leerzeichen,
/// sonst hart an der Spaltengrenze. Das Ergebnis beginnt immer mit `0`.
/// Gemeinsam genutzt von TUI und GUI, damit beide identisch umbrechen.
pub fn wrap_segments(line: &str, width: usize) -> Vec<usize> {
    let width = width.max(1);
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    let mut out = vec![0usize];
    let mut start = 0usize;
    while n - start > width {
        let hard = start + width;
        // letztes Leerzeichen im Fenster (Umbruch *nach* dem Leerzeichen)
        let soft = (start + 1..=hard)
            .rev()
            .find(|&i| chars[i - 1] == ' ')
            .filter(|&i| i > start);
        let next = soft.unwrap_or(hard);
        out.push(next);
        start = next;
    }
    out
}

/// Schreibt `data` crash-sicher: temporäre Datei im selben Ordner → `fsync` → `rename`.
/// Bei Absturz / vollem Datenträger bleibt so immer entweder die alte oder die neue Fassung
/// vollständig erhalten (statt einer abgeschnittenen Datei wie bei `fs::write`).
///
/// * Symlinks werden aufgelöst – geschrieben wird das Ziel, der Link bleibt erhalten.
/// * Rechte (und unter Unix Besitzer/Gruppe, best effort) werden übernommen.
/// * Der bisherige Inhalt bleibt bei Schreibfehlern erhalten. Bei Hardlinks wird
///   nur der bearbeitete Name ersetzt, damit andere Dateien unverändert bleiben.
fn write_atomic(
    target: &Path,
    data: &[u8],
    expected: Option<&crate::snapshot::Stamp>,
) -> std::io::Result<()> {
    use std::io::Write;
    let meta = fs::metadata(target).ok();
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let base = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "datei".into());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(
        ".{base}.k-dirsize-{}-{nanos}.tmp",
        std::process::id()
    ));

    let mut f = fs::File::create_new(&tmp)?;
    let result = (|| -> std::io::Result<()> {
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        if let Some(m) = &meta {
            fs::set_permissions(&tmp, m.permissions())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let _ = std::os::unix::fs::chown(&tmp, Some(m.uid()), Some(m.gid()));
            }
        }
        if let Some(expected) = expected {
            if crate::snapshot::stamp(target)? != *expected {
                return Err(std::io::Error::other(
                    "File changed since opening. Reload before saving.",
                ));
            }
            fs::rename(&tmp, target)
        } else {
            crate::delete::rename_planned(&tmp, target)
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Zero-Dependency Notepad-Editor-Engine mit echtem Copy/Paste, Undo/Redo, Suchen
/// und `Alt+↑/↓` Multi-Zeilen-Cursor (gemeinsam genutzt von TUI & GUI).
#[derive(Clone)]
pub struct EditorDoc {
    pub path: PathBuf,
    pub lines: Vec<String>,
    pub cursor_row: usize,
    pub cursor_col: usize,
    /// Wenn gesetzt, erstreckt sich der Multi-Zeilen-Cursor über `min(anchor, cursor_row)..=max(anchor, cursor_row)`!
    pub multi_row_anchor: Option<usize>,
    /// Linearer Markierungs-Anker `(row, col)` für Shift+Pfeile & Strg+A.
    pub selection: Option<(usize, usize)>,
    /// Weicht der Text vom zuletzt gelesenen/gespeicherten Stand ab? Wird bei jeder Änderung
    /// gegen diesen Stand verglichen: Tippen und wieder Löschen gilt nicht als Änderung.
    pub dirty: bool,
    /// Zeilen wie zuletzt gelesen oder gespeichert.
    saved_lines: Vec<String>,
    opened: Option<(PathBuf, crate::snapshot::Stamp)>,
    /// Monoton steigender Änderungszähler – erlaubt UIs, Layout-Caches (Umbruch, max. Spalten)
    /// nur bei echten Änderungen neu zu berechnen statt in jedem Frame.
    revision: u64,
    crlf: bool,
    trailing_newline: bool,
    undo_stack: std::collections::VecDeque<EditorSnapshot>,
    redo_stack: Vec<EditorSnapshot>,
}

impl EditorDoc {
    /// Öffnet eine Textdatei für den Editor (lehnt Binärdateien mit NUL-Bytes oder > 16 MiB sicher ab).
    pub fn open(path: &Path) -> Result<Self, String> {
        let meta = fs::metadata(path).map_err(|e| format!("Datei nicht lesbar: {e}"))?;
        if !meta.is_file() {
            return Err("Nur reguläre Textdateien können bearbeitet werden.".into());
        }
        if meta.len() > MAX_EDIT_FILE_BYTES {
            return Err(format!(
                "Datei zu groß für den Schnell-Editor ({:.1} MiB > 16 MiB).",
                meta.len() as f64 / (1024.0 * 1024.0)
            ));
        }
        let target = path.canonicalize().map_err(|e| e.to_string())?;
        let expected = crate::snapshot::stamp(&target).map_err(|e| e.to_string())?;
        let bytes = fs::read(&target).map_err(|e| format!("Lesefehler: {e}"))?;
        if bytes.iter().take(16_384).any(|&b| b == 0) {
            return Err("Binärdatei erkannt – kann nicht als Text bearbeitet werden.".into());
        }
        let content = String::from_utf8(bytes)
            .map_err(|_| "Datei ist kein gültiges UTF-8 – Bearbeitung abgebrochen.".to_string())?;
        let mut doc = Self::from_string(path.to_path_buf(), &content);
        doc.opened = Some((target, expected));
        Ok(doc)
    }

    pub fn from_string(path: PathBuf, content: &str) -> Self {
        let crlf = content.contains("\r\n");
        let trailing_newline = content.ends_with('\n');
        let mut lines: Vec<String> = content
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect();
        if trailing_newline
            && lines.len() > 1
            && lines.last().map(|s| s.is_empty()).unwrap_or(false)
        {
            lines.pop();
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        Self {
            path,
            saved_lines: lines.clone(),
            opened: None,
            lines,
            cursor_row: 0,
            cursor_col: 0,
            multi_row_anchor: None,
            selection: None,
            dirty: false,
            revision: 0,
            crlf,
            trailing_newline,
            undo_stack: std::collections::VecDeque::new(),
            redo_stack: Vec::new(),
        }
    }

    /// Speichert das Dokument unter Beibehaltung des ursprünglichen Zeilenendes (`\r\n` vs `\n`).
    pub fn save(&mut self) -> Result<(), String> {
        let sep = if self.crlf { "\r\n" } else { "\n" };
        let mut out = self.lines.join(sep);
        if self.trailing_newline || !out.is_empty() {
            out.push_str(sep);
        }
        let target = if let Some((original, _)) = &self.opened {
            if self.path.canonicalize().ok().as_ref() != Some(original) {
                return Err("File moved or replaced. Reload before saving.".into());
            }
            original.clone()
        } else {
            self.path.clone()
        };
        write_atomic(
            &target,
            out.as_bytes(),
            self.opened.as_ref().map(|(_, stamp)| stamp),
        )
        .map_err(|e| format!("Speichern fehlgeschlagen: {e}"))?;
        let stamp = crate::snapshot::stamp(&target).map_err(|e| e.to_string())?;
        self.opened = Some((target, stamp));
        self.saved_lines = self.lines.clone();
        self.dirty = false;
        Ok(())
    }

    #[inline]
    fn mark_changed(&mut self) {
        // Länge zuerst, dann Zeile für Zeile: bricht beim ersten Unterschied ab.
        self.dirty = self.lines != self.saved_lines;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Änderungszähler des Inhalts (siehe [`EditorDoc::revision`]-Feld).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn line_char_len(&self, row: usize) -> usize {
        self.lines.get(row).map(|l| l.chars().count()).unwrap_or(0)
    }

    pub fn active_rows(&self) -> RangeInclusive<usize> {
        match self.multi_row_anchor {
            Some(a) => a.min(self.cursor_row)..=a.max(self.cursor_row),
            None => self.cursor_row..=self.cursor_row,
        }
    }

    pub fn is_multi_cursor(&self) -> bool {
        self.multi_row_anchor
            .map(|a| a != self.cursor_row)
            .unwrap_or(false)
    }

    pub fn multi_cursor_count(&self) -> usize {
        let r = self.active_rows();
        r.end() - r.start() + 1
    }

    pub fn clear_multi_cursor(&mut self) {
        self.multi_row_anchor = None;
    }

    /// `Alt+↑`: Erweitert den Multi-Zeilen-Cursor um 1 Zeile nach oben (gleichzeitiges Schreiben in mehreren Zeilen).
    pub fn extend_multi_cursor_up(&mut self) {
        self.selection = None;
        if self.multi_row_anchor.is_none() {
            self.multi_row_anchor = Some(self.cursor_row);
        }
        if self.cursor_row > 0 {
            self.cursor_row -= 1;
        }
    }

    /// `Alt+↓`: Erweitert den Multi-Zeilen-Cursor um 1 Zeile nach unten (gleichzeitiges Schreiben in mehreren Zeilen).
    pub fn extend_multi_cursor_down(&mut self) {
        self.selection = None;
        if self.multi_row_anchor.is_none() {
            self.multi_row_anchor = Some(self.cursor_row);
        }
        if self.cursor_row + 1 < self.lines.len() {
            self.cursor_row += 1;
        }
    }

    /// Liefert die normalisierte lineare Auswahl `((r0, c0), (r1, c1))` mit `(r0, c0) < (r1, c1)`.
    pub fn selection_bounds(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.selection?;
        let cur = (
            self.cursor_row,
            self.cursor_col.min(self.line_char_len(self.cursor_row)),
        );
        let a = (anchor.0, anchor.1.min(self.line_char_len(anchor.0)));
        if a == cur {
            None
        } else if a < cur {
            Some((a, cur))
        } else {
            Some((cur, a))
        }
    }

    pub fn select_all(&mut self) {
        self.multi_row_anchor = None;
        self.selection = Some((0, 0));
        self.cursor_row = self.lines.len().saturating_sub(1);
        self.cursor_col = self.line_char_len(self.cursor_row);
    }

    pub fn selected_text(&self) -> Option<String> {
        let ((r0, c0), (r1, c1)) = self.selection_bounds()?;
        if r0 == r1 {
            let line = &self.lines[r0];
            let b0 = char_to_byte_idx(line, c0);
            let b1 = char_to_byte_idx(line, c1);
            return Some(line[b0..b1].to_string());
        }
        let mut out = String::new();
        let first = &self.lines[r0];
        out.push_str(&first[char_to_byte_idx(first, c0)..]);
        for row in (r0 + 1)..r1 {
            out.push('\n');
            out.push_str(&self.lines[row]);
        }
        out.push('\n');
        let last = &self.lines[r1];
        out.push_str(&last[..char_to_byte_idx(last, c1)]);
        Some(out)
    }

    /// Kopiert die Auswahl (oder bei fehlender Auswahl die aktuelle Zeile / Multi-Cursor-Zeilen).
    pub fn copy_text(&self) -> String {
        if let Some(sel) = self.selected_text() {
            return sel;
        }
        let rows = self.active_rows();
        self.lines[rows].join("\n")
    }

    pub fn cut_text(&mut self) -> Option<String> {
        if let Some(sel) = self.selected_text() {
            self.push_undo();
            self.delete_selection_inner();
            self.mark_changed();
            return Some(sel);
        }
        // Ohne Auswahl: aktuelle Zeile(n) ausschneiden wie in VS Code / Notepad++
        self.push_undo();
        let rows = self.active_rows();
        let r0 = *rows.start();
        let r1 = *rows.end();
        let cut = self.lines[r0..=r1].join("\n");
        self.lines.drain(r0..=r1);
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor_row = r0.min(self.lines.len() - 1);
        self.cursor_col = self.cursor_col.min(self.line_char_len(self.cursor_row));
        self.multi_row_anchor = None;
        self.selection = None;
        self.mark_changed();
        Some(cut)
    }

    fn update_selection_before_move(&mut self, select: bool) {
        if select {
            self.multi_row_anchor = None;
            if self.selection.is_none() {
                let c = self.cursor_col.min(self.line_char_len(self.cursor_row));
                self.selection = Some((self.cursor_row, c));
            }
        } else {
            self.selection = None;
        }
    }

    pub fn set_cursor(&mut self, row: usize, col: usize, select: bool) {
        self.update_selection_before_move(select);
        if !select {
            self.multi_row_anchor = None;
        }
        self.cursor_row = row.min(self.lines.len().saturating_sub(1));
        self.cursor_col = col.min(self.line_char_len(self.cursor_row));
    }

    pub fn move_left(&mut self, select: bool) {
        self.update_selection_before_move(select);
        if self.is_multi_cursor() {
            self.cursor_col = self.cursor_col.saturating_sub(1);
            return;
        }
        let len = self.line_char_len(self.cursor_row);
        if self.cursor_col > len {
            self.cursor_col = len;
        }
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
            self.cursor_col = self.line_char_len(self.cursor_row);
        }
    }

    pub fn move_right(&mut self, select: bool) {
        self.update_selection_before_move(select);
        if self.is_multi_cursor() {
            let max_len = self
                .active_rows()
                .map(|r| self.line_char_len(r))
                .max()
                .unwrap_or(0);
            if self.cursor_col < max_len {
                self.cursor_col += 1;
            }
            return;
        }
        let len = self.line_char_len(self.cursor_row);
        if self.cursor_col < len {
            self.cursor_col += 1;
        } else if self.cursor_row + 1 < self.lines.len() {
            self.cursor_row += 1;
            self.cursor_col = 0;
        }
    }

    pub fn move_up(&mut self, select: bool) {
        self.multi_row_anchor = None;
        self.update_selection_before_move(select);
        if self.cursor_row > 0 {
            self.cursor_row -= 1;
            self.cursor_col = self.cursor_col.min(self.line_char_len(self.cursor_row));
        }
    }

    pub fn move_down(&mut self, select: bool) {
        self.multi_row_anchor = None;
        self.update_selection_before_move(select);
        if self.cursor_row + 1 < self.lines.len() {
            self.cursor_row += 1;
            self.cursor_col = self.cursor_col.min(self.line_char_len(self.cursor_row));
        }
    }

    pub fn move_home(&mut self, select: bool) {
        self.update_selection_before_move(select);
        self.cursor_col = 0;
    }

    pub fn move_end(&mut self, select: bool) {
        self.update_selection_before_move(select);
        if self.is_multi_cursor() {
            self.cursor_col = self
                .active_rows()
                .map(|r| self.line_char_len(r))
                .max()
                .unwrap_or(0);
        } else {
            self.cursor_col = self.line_char_len(self.cursor_row);
        }
    }

    /// Ctrl+Home: Cursor an den Dokumentanfang.
    pub fn move_doc_start(&mut self, select: bool) {
        self.multi_row_anchor = None;
        self.update_selection_before_move(select);
        self.cursor_row = 0;
        self.cursor_col = 0;
    }

    /// Ctrl+End: Cursor ans Dokumentende.
    pub fn move_doc_end(&mut self, select: bool) {
        self.multi_row_anchor = None;
        self.update_selection_before_move(select);
        self.cursor_row = self.lines.len().saturating_sub(1);
        self.cursor_col = self.line_char_len(self.cursor_row);
    }

    pub fn page_up(&mut self, amount: usize, select: bool) {
        self.multi_row_anchor = None;
        self.update_selection_before_move(select);
        self.cursor_row = self.cursor_row.saturating_sub(amount);
        self.cursor_col = self.cursor_col.min(self.line_char_len(self.cursor_row));
    }

    pub fn page_down(&mut self, amount: usize, select: bool) {
        self.multi_row_anchor = None;
        self.update_selection_before_move(select);
        self.cursor_row = (self.cursor_row + amount).min(self.lines.len().saturating_sub(1));
        self.cursor_col = self.cursor_col.min(self.line_char_len(self.cursor_row));
    }

    pub fn insert_char(&mut self, ch: char) {
        if ch == '\t' {
            self.insert_str("    ");
            return;
        }
        if ch == '\n' || ch == '\r' {
            self.insert_newline();
            return;
        }
        self.push_undo();
        if self.selection_bounds().is_some() {
            self.delete_selection_inner();
        }
        if self.is_multi_cursor() {
            let rows = self.active_rows();
            let col = self.cursor_col;
            for r in rows {
                let line = &mut self.lines[r];
                let clamped = col.min(line.chars().count());
                let byte_idx = char_to_byte_idx(line, clamped);
                line.insert(byte_idx, ch);
            }
            self.cursor_col += 1;
        } else {
            let line = &mut self.lines[self.cursor_row];
            let clamped = self.cursor_col.min(line.chars().count());
            let byte_idx = char_to_byte_idx(line, clamped);
            line.insert(byte_idx, ch);
            self.cursor_col = clamped + 1;
        }
        self.mark_changed();
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        self.push_undo();
        if self.selection_bounds().is_some() {
            self.delete_selection_inner();
        }

        if self.is_multi_cursor() {
            let rows: Vec<usize> = self.active_rows().collect();
            let paste_lines: Vec<&str> = normalized.split('\n').collect();
            let col = self.cursor_col;
            let mut max_added = 0usize;
            for (idx, &r) in rows.iter().enumerate() {
                let chunk = if paste_lines.len() == rows.len() {
                    paste_lines[idx]
                } else {
                    normalized.split('\n').next().unwrap_or("")
                };
                let line = &mut self.lines[r];
                let clamped = col.min(line.chars().count());
                let byte_idx = char_to_byte_idx(line, clamped);
                line.insert_str(byte_idx, chunk);
                max_added = max_added.max(chunk.chars().count());
            }
            self.cursor_col += max_added;
            self.mark_changed();
            return;
        }

        let parts: Vec<&str> = normalized.split('\n').collect();
        let line = &mut self.lines[self.cursor_row];
        let clamped = self.cursor_col.min(line.chars().count());
        let byte_idx = char_to_byte_idx(line, clamped);

        if parts.len() == 1 {
            line.insert_str(byte_idx, parts[0]);
            self.cursor_col = clamped + parts[0].chars().count();
        } else {
            let tail = line[byte_idx..].to_string();
            line.truncate(byte_idx);
            line.push_str(parts[0]);
            for (i, &mid) in parts[1..parts.len() - 1].iter().enumerate() {
                self.lines.insert(self.cursor_row + 1 + i, mid.to_string());
            }
            let last_part = parts[parts.len() - 1];
            let new_row = self.cursor_row + parts.len() - 1;
            let mut last_line = last_part.to_string();
            last_line.push_str(&tail);
            self.lines.insert(new_row, last_line);
            self.cursor_row = new_row;
            self.cursor_col = last_part.chars().count();
        }
        self.mark_changed();
    }

    pub fn insert_newline(&mut self) {
        self.push_undo();
        self.multi_row_anchor = None;
        if self.selection_bounds().is_some() {
            self.delete_selection_inner();
        }
        let line = &mut self.lines[self.cursor_row];
        let clamped = self.cursor_col.min(line.chars().count());
        let byte_idx = char_to_byte_idx(line, clamped);
        // Sanftes Auto-Indent (übernimmt führende Leerzeichen der aktuellen Zeile)
        let indent: String = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .take(clamped)
            .collect();
        let tail = line[byte_idx..].to_string();
        line.truncate(byte_idx);
        let indent_chars = indent.chars().count();
        let mut new_line = indent;
        new_line.push_str(&tail);
        self.lines.insert(self.cursor_row + 1, new_line);
        self.cursor_row += 1;
        self.cursor_col = indent_chars;
        self.mark_changed();
    }

    pub fn backspace(&mut self) {
        if self.selection_bounds().is_some() {
            self.push_undo();
            self.delete_selection_inner();
            self.mark_changed();
            return;
        }
        if self.is_multi_cursor() {
            if self.cursor_col == 0 {
                return;
            }
            self.push_undo();
            let col = self.cursor_col;
            for r in self.active_rows() {
                let line = &mut self.lines[r];
                let len = line.chars().count();
                if col <= len && col > 0 {
                    let b_start = char_to_byte_idx(line, col - 1);
                    let b_end = char_to_byte_idx(line, col);
                    line.replace_range(b_start..b_end, "");
                }
            }
            self.cursor_col -= 1;
            self.mark_changed();
            return;
        }
        let clamped = self.cursor_col.min(self.line_char_len(self.cursor_row));
        if clamped > 0 {
            self.push_undo();
            let line = &mut self.lines[self.cursor_row];
            let b_start = char_to_byte_idx(line, clamped - 1);
            let b_end = char_to_byte_idx(line, clamped);
            line.replace_range(b_start..b_end, "");
            self.cursor_col = clamped - 1;
            self.mark_changed();
        } else if self.cursor_row > 0 {
            self.push_undo();
            let cur_line = self.lines.remove(self.cursor_row);
            self.cursor_row -= 1;
            let prev_len = self.line_char_len(self.cursor_row);
            self.lines[self.cursor_row].push_str(&cur_line);
            self.cursor_col = prev_len;
            self.mark_changed();
        }
    }

    pub fn delete_forward(&mut self) {
        if self.selection_bounds().is_some() {
            self.push_undo();
            self.delete_selection_inner();
            self.mark_changed();
            return;
        }
        if self.is_multi_cursor() {
            self.push_undo();
            let col = self.cursor_col;
            for r in self.active_rows() {
                let line = &mut self.lines[r];
                let len = line.chars().count();
                if col < len {
                    let b_start = char_to_byte_idx(line, col);
                    let b_end = char_to_byte_idx(line, col + 1);
                    line.replace_range(b_start..b_end, "");
                }
            }
            self.mark_changed();
            return;
        }
        let len = self.line_char_len(self.cursor_row);
        let clamped = self.cursor_col.min(len);
        if clamped < len {
            self.push_undo();
            let line = &mut self.lines[self.cursor_row];
            let b_start = char_to_byte_idx(line, clamped);
            let b_end = char_to_byte_idx(line, clamped + 1);
            line.replace_range(b_start..b_end, "");
            self.cursor_col = clamped;
            self.mark_changed();
        } else if self.cursor_row + 1 < self.lines.len() {
            self.push_undo();
            let next_line = self.lines.remove(self.cursor_row + 1);
            self.lines[self.cursor_row].push_str(&next_line);
            self.mark_changed();
        }
    }

    fn delete_selection_inner(&mut self) {
        let Some(((r0, c0), (r1, c1))) = self.selection_bounds() else {
            return;
        };
        if r0 == r1 {
            let line = &mut self.lines[r0];
            let b0 = char_to_byte_idx(line, c0);
            let b1 = char_to_byte_idx(line, c1);
            line.replace_range(b0..b1, "");
        } else {
            let tail = {
                let last = &self.lines[r1];
                last[char_to_byte_idx(last, c1)..].to_string()
            };
            let first = &mut self.lines[r0];
            first.truncate(char_to_byte_idx(first, c0));
            first.push_str(&tail);
            self.lines.drain((r0 + 1)..=r1);
        }
        self.cursor_row = r0;
        self.cursor_col = c0;
        self.selection = None;
        self.multi_row_anchor = None;
    }

    fn push_undo(&mut self) {
        // Historientiefe dynamisch an die Dokumentgröße koppeln (mind. 4 Schritte).
        let doc_bytes: usize = self
            .lines
            .iter()
            .map(|l| l.len() + 24)
            .sum::<usize>()
            .max(1);
        let max_depth = (UNDO_BYTE_BUDGET / doc_bytes).clamp(4, MAX_UNDO_HISTORY);
        while self.undo_stack.len() >= max_depth {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(EditorSnapshot {
            lines: self.lines.clone(),
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            multi_row_anchor: self.multi_row_anchor,
            selection: self.selection,
        });
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.undo_stack.pop_back() else {
            return false;
        };
        self.redo_stack.push(EditorSnapshot {
            lines: self.lines.clone(),
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            multi_row_anchor: self.multi_row_anchor,
            selection: self.selection,
        });
        self.lines = snap.lines;
        self.cursor_row = snap.cursor_row;
        self.cursor_col = snap.cursor_col;
        self.multi_row_anchor = snap.multi_row_anchor;
        self.selection = snap.selection;
        self.mark_changed();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snap) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push_back(EditorSnapshot {
            lines: self.lines.clone(),
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            multi_row_anchor: self.multi_row_anchor,
            selection: self.selection,
        });
        self.lines = snap.lines;
        self.cursor_row = snap.cursor_row;
        self.cursor_col = snap.cursor_col;
        self.multi_row_anchor = snap.multi_row_anchor;
        self.selection = snap.selection;
        self.mark_changed();
        true
    }

    /// Sucht case-insensitiv ab dem aktuellen Cursor (mit Wrap-Around) und markiert den Treffer.
    pub fn find_next(&mut self, query: &str) -> bool {
        let q = query.trim();
        if q.is_empty() {
            return false;
        }
        let q_low = q.to_lowercase();
        let q_chars = q.chars().count();
        let total = self.lines.len();
        if total == 0 {
            return false;
        }

        for step in 0..=total {
            let row = (self.cursor_row + step) % total;
            let line_low = self.lines[row].to_lowercase();
            let start_char = if step == 0 {
                self.cursor_col.saturating_add(1)
            } else {
                0
            };
            let start_byte = char_to_byte_idx(&line_low, start_char);
            if start_byte <= line_low.len() {
                if let Some(rel_byte) = line_low[start_byte..].find(&q_low) {
                    let match_byte = start_byte + rel_byte;
                    let col_start = line_low[..match_byte].chars().count();
                    let col_end = (col_start + q_chars).min(self.line_char_len(row));
                    self.multi_row_anchor = None;
                    self.selection = Some((row, col_start));
                    self.cursor_row = row;
                    self.cursor_col = col_end;
                    return true;
                }
            }
        }
        false
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    if char_idx == 0 {
        return 0;
    }
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_then_deleting_is_not_a_change() {
        let mut doc = EditorDoc::from_string(PathBuf::from("t.txt"), "abc\n");
        assert!(!doc.dirty && !doc.can_undo());
        doc.move_end(false);
        doc.insert_char('x');
        assert!(doc.dirty);
        doc.backspace();
        assert!(!doc.dirty, "Text gleicht wieder dem Original");
        doc.insert_newline();
        assert!(doc.dirty);
        doc.undo();
        assert!(!doc.dirty);
        doc.redo();
        assert!(doc.dirty && doc.can_undo());
    }

    #[test]
    fn multi_line_cursor_edits_simultaneously_and_undoes() {
        let mut doc = EditorDoc::from_string(PathBuf::from("test.txt"), "alpha\nbeta\ngamma\n");
        doc.extend_multi_cursor_down();
        doc.extend_multi_cursor_down();
        assert_eq!(doc.multi_cursor_count(), 3);

        doc.insert_str("- ");
        assert_eq!(doc.lines, vec!["- alpha", "- beta", "- gamma"]);

        doc.backspace();
        assert_eq!(doc.lines, vec!["-alpha", "-beta", "-gamma"]);

        assert!(doc.undo());
        assert_eq!(doc.lines, vec!["- alpha", "- beta", "- gamma"]);
    }

    #[test]
    fn selection_copy_paste_find_and_umlauts_work() {
        let mut doc = EditorDoc::from_string(
            PathBuf::from("notes.md"),
            "Grüße aus München\nZweite Zeile\n",
        );
        assert!(doc.find_next("münchen"));
        assert_eq!(doc.selected_text().as_deref(), Some("München"));

        let copied = doc.copy_text();
        assert_eq!(copied, "München");

        doc.insert_str("Berlin");
        assert_eq!(doc.lines[0], "Grüße aus Berlin");

        doc.select_all();
        assert_eq!(
            doc.selected_text().as_deref(),
            Some("Grüße aus Berlin\nZweite Zeile")
        );
    }

    #[test]
    fn wrap_segments_prefers_spaces() {
        assert_eq!(wrap_segments("", 10), vec![0]);
        assert_eq!(wrap_segments("kurz", 10), vec![0]);
        // "hallo welt " (11) → Umbruch nach dem Leerzeichen
        assert_eq!(wrap_segments("hallo welt und mehr", 10), vec![0, 6, 15]);
        // ohne Leerzeichen: harter Umbruch
        assert_eq!(
            wrap_segments("abcdefghijklmnopqrstuvwxy", 10),
            vec![0, 10, 20]
        );
        // Multibyte-Zeichen zählen als ein Zeichen
        assert_eq!(wrap_segments("äöüäöüäöüäöü", 6), vec![0, 6]);
    }

    #[test]
    fn editing_one_hardlink_preserves_other_names() {
        let d = crate::temp_dir::TempDir::new().unwrap();
        let original = d.path().join("original");
        let alias = d.path().join("edit");
        fs::write(&original, "original\n").unwrap();
        fs::hard_link(&original, &alias).unwrap();
        let mut doc = EditorDoc::open(&alias).unwrap();
        doc.select_all();
        doc.insert_str("edited");
        doc.save().unwrap();
        assert_eq!(fs::read(&original).unwrap(), b"original\n");
        assert_eq!(fs::read(&alias).unwrap(), b"edited\n");
    }

    #[test]
    fn save_refuses_external_replacement() {
        let d = crate::temp_dir::TempDir::new().unwrap();
        let path = d.path().join("document");
        fs::write(&path, "old").unwrap();
        let mut doc = EditorDoc::open(&path).unwrap();
        doc.insert_str("new");
        fs::rename(&path, d.path().join("backup")).unwrap();
        fs::write(&path, "different").unwrap();
        assert!(doc.save().is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "different");
        assert!(doc.dirty);
    }

    #[test]
    fn save_is_atomic_and_keeps_symlink() {
        let dir = std::env::temp_dir().join(format!("kdz-edit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.txt");
        fs::write(&real, "alt\n").unwrap();
        #[cfg(unix)]
        let open_path = {
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            link
        };
        #[cfg(not(unix))]
        let open_path = real.clone();

        let mut doc = EditorDoc::open(&open_path).unwrap();
        doc.select_all();
        doc.insert_str("neu");
        doc.save().unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), "neu\n");
        #[cfg(unix)]
        assert!(fs::symlink_metadata(&open_path)
            .unwrap()
            .file_type()
            .is_symlink());
        // keine Temp-Dateien liegen geblieben
        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_home_end_jump_to_document_bounds() {
        let mut doc = EditorDoc::from_string(PathBuf::from("a.md"), "# Titel\nZeile zwei\nEnde");
        doc.move_doc_end(false);
        doc.insert_str("!");
        assert_eq!(doc.lines.last().map(String::as_str), Some("Ende!"));
        doc.move_doc_start(true);
        assert_eq!(
            doc.selected_text().as_deref(),
            Some("# Titel\nZeile zwei\nEnde!")
        );
        doc.move_doc_start(false);
        doc.insert_str(">");
        assert_eq!(doc.lines[0], "># Titel");
    }
}
