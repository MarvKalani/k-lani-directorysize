/// Formatiert Byte-Größen lesbar nach IEC-Standard (B, KiB, MiB, GiB, TiB).
pub fn format_bytes_iec(bytes: u64) -> String {
    format_bytes_with_units(bytes, &["B", "KiB", "MiB", "GiB", "TiB", "PiB"])
}

/// Formatiert Byte-Größen im klassischen TreeSize-Stil (B, KB, MB, GB, TB).
pub fn format_bytes_short(bytes: u64) -> String {
    format_bytes_with_units(bytes, &["B", "KB", "MB", "GB", "TB", "PB"])
}

fn format_bytes_with_units(bytes: u64, units: &[&str]) -> String {
    if bytes < 1024 {
        return format!("{bytes} {}", units[0]);
    }
    let mut val = bytes as f64;
    let mut unit = 0usize;
    while val >= 1024.0 && unit + 1 < units.len() {
        val /= 1024.0;
        unit += 1;
    }
    if val >= 100.0 {
        format!("{val:.1} {}", units[unit])
    } else {
        format!("{val:.2} {}", units[unit])
    }
}

/// Erzeugt einen kompakten Unicode-Prozentbalken im TreeSize-Stil.
pub fn format_bar(ratio: f32, width: usize) -> String {
    let clamped = ratio.clamp(0.0, 1.0);
    let filled = ((clamped * width as f32).round() as usize).min(width);
    let mut s = String::with_capacity(width * 3);
    for _ in 0..filled {
        s.push('█');
    }
    for _ in filled..width {
        s.push('░');
    }
    s
}

/// Wandelt Tage seit 1970-01-01 (UTC) in `(Jahr, Monat, Tag)` um (Howard Hinnant, civil-from-days).
pub fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = yoe as i64 + era * 400 + i64::from(m <= 2);
    (year, m, d)
}

/// Formatiert Unix-Sekunden als `YYYY-MM-DD` (UTC), oder `"-"` bei `<= 0`.
pub fn format_iso_date_utc(unix_secs: i64) -> String {
    if unix_secs <= 0 {
        return "-".into();
    }
    let (y, m, d) = civil_from_days(unix_secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Formatiert Unix-Sekunden als `YYYY-MM-DDTHH:MM:SS` (UTC) bzw. mit trennendem Zeichen `sep`.
pub fn format_utc_datetime(unix_secs: u64, sep: char) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}{sep}{hour:02}:{min:02}:{sec:02}")
}

/// Entfernt/ersetzt Terminal-Steuerzeichen (C0/C1 inkl. ESC `\x1b`, CSI `\u{009B}`, BEL `\x07`)
/// sowie Unicode-Bidi-Steuerzeichen (Trojan-Source / RLO-Dateinamen-Spoofing wie `U+202E`).
/// Schützt TUI & CLI vor ANSI-/OSC-52-Escape-Injection durch präparierte Dateinamen.
pub fn sanitize_terminal_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let is_bidi = matches!(
            ch,
            '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        );
        if ch.is_control() || is_bidi {
            out.push('?');
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_terminal_text_blocks_ansi_osc52_c1_and_bidi() {
        let evil = "ok\x1b]52;c;cHduZWQ=\x07\u{009B}2J_\u{202E}gpj.exe";
        let clean = sanitize_terminal_text(evil);
        assert!(!clean.contains('\x1b'));
        assert!(!clean.contains('\x07'));
        assert!(!clean.contains('\u{009B}'));
        assert!(!clean.contains('\u{202E}'));
        assert!(clean.starts_with("ok?"));
        assert_eq!(sanitize_terminal_text("Übung_2026.pdf"), "Übung_2026.pdf");
    }
}
