use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Ein einzelner Eintrag aus dem Central Directory einer ZIP-Datei (ohne Dekompression).
#[derive(Clone, Debug)]
pub struct ZipPreviewEntry {
    pub name: String,
    pub uncompressed_size: u64,
    pub compressed_size: u64,
    pub is_dir: bool,
}

/// Inhaltstyp einer schnellen Dateivorschau (Zero-Dependency).
#[derive(Clone, Debug)]
pub enum FilePreviewKind {
    Text {
        lines: Vec<String>,
        truncated: bool,
    },
    ZipArchive {
        entries: Vec<ZipPreviewEntry>,
        total_entries: usize,
        total_uncompressed: u64,
        total_compressed: u64,
        truncated: bool,
    },
    Binary {
        file_type: &'static str,
        hex_lines: Vec<String>,
    },
}

/// Ergebnis von `read_file_preview` (gemeinsam genutzt von TUI & GUI).
#[derive(Clone, Debug)]
pub struct FilePreview {
    pub path: PathBuf,
    pub file_size: u64,
    pub kind: FilePreviewKind,
}

const MAX_ZIP_PREVIEW_ENTRIES: usize = 500;
const MAX_TEXT_PREVIEW_LINES: usize = 1200;

/// Erzeugt eine blitzschnelle, sichere Zero-Dep-Vorschau für Text/JSON/MD, ZIP-Archive oder Binärdateien.
pub fn read_file_preview(path: &Path, max_text_bytes: usize) -> Result<FilePreview, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Datei nicht lesbar: {e}"))?;
    if !meta.is_file() {
        return Err("Vorschau ist nur für reguläre Dateien verfügbar.".into());
    }
    let file_size = meta.len();
    let mut file = File::open(path).map_err(|e| format!("Öffnen fehlgeschlagen: {e}"))?;

    let sample_cap = max_text_bytes.clamp(1024, 256 * 1024);
    let to_read = (file_size as usize).min(sample_cap);
    let mut buf = vec![0u8; to_read];
    let n = read_up_to(&mut file, &mut buf).map_err(|e| format!("Lesefehler: {e}"))?;
    buf.truncate(n);

    // 1. ZIP-Erkennung (per Magic-Bytes `PK\x03\x04` / `PK\x05\x06` oder Dateiendung)
    let is_zip_magic = buf.len() >= 4
        && (&buf[..4] == b"PK\x03\x04" || &buf[..4] == b"PK\x05\x06" || &buf[..4] == b"PK\x07\x08");
    let is_zip_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "zip" | "jar" | "whl" | "apk" | "docx" | "xlsx" | "pptx" | "odt" | "epub"
            )
        })
        .unwrap_or(false);

    if is_zip_magic || (is_zip_ext && file_size >= 22) {
        if let Ok(zip_kind) = parse_zip_central_directory(&mut file, file_size) {
            return Ok(FilePreview {
                path: path.to_path_buf(),
                file_size,
                kind: zip_kind,
            });
        }
    }

    // 2. Text- vs. Binär-Heuristik
    if is_probably_text(&buf) {
        let valid_slice = trim_incomplete_utf8(&buf);
        let text = String::from_utf8_lossy(valid_slice);
        let mut lines = Vec::new();
        let mut truncated = (n as u64) < file_size;
        for line in text.lines() {
            if lines.len() >= MAX_TEXT_PREVIEW_LINES {
                truncated = true;
                break;
            }
            lines.push(sanitize_preview_line(line));
        }
        return Ok(FilePreview {
            path: path.to_path_buf(),
            file_size,
            kind: FilePreviewKind::Text { lines, truncated },
        });
    }

    // 3. Binärdatei: Magic-Byte-Erkennung + kompakter Hex-/ASCII-Header (erste 512 Bytes)
    let file_type = detect_magic_type(&buf, path);
    let hex_lines = format_hex_dump(&buf[..buf.len().min(512)]);
    Ok(FilePreview {
        path: path.to_path_buf(),
        file_size,
        kind: FilePreviewKind::Binary {
            file_type,
            hex_lines,
        },
    })
}

fn read_up_to(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        let n = file.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

fn is_probably_text(buf: &[u8]) -> bool {
    if buf.is_empty() {
        return true;
    }
    let check_len = buf.len().min(8192);
    let sample = &buf[..check_len];
    if sample.contains(&0) {
        return false;
    }
    let mut bad_ctrl = 0usize;
    for &b in sample {
        if b < 0x20 && b != b'\n' && b != b'\r' && b != b'\t' && b != 0x0C {
            bad_ctrl += 1;
        }
    }
    if bad_ctrl * 20 > check_len {
        return false;
    }
    // Akzeptiere UTF-8 (mit Toleranz für abgeschnittene Mehrbyte-Sequenz am Buffer-Ende)
    let trimmed = trim_incomplete_utf8(sample);
    if std::str::from_utf8(trimmed).is_ok() {
        return true;
    }
    // Fallback für Latin-1 / ISO-8859-1 Textdateien (sehr wenige Steuerzeichen)
    bad_ctrl == 0
}

fn trim_incomplete_utf8(buf: &[u8]) -> &[u8] {
    if buf.is_empty() {
        return buf;
    }
    let back = buf.len().min(4);
    for trim in 0..back {
        let end = buf.len() - trim;
        if std::str::from_utf8(&buf[..end]).is_ok() {
            return &buf[..end];
        }
    }
    buf
}

fn sanitize_preview_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        match ch {
            '\t' => out.push_str("    "),
            '\r' => {}
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Parst das ZIP Central Directory am Dateiende ohne Dekompression (instant auch bei 10-GiB-Archiven).
fn parse_zip_central_directory(file: &mut File, file_size: u64) -> Result<FilePreviewKind, String> {
    if file_size < 22 {
        return Err("Zu klein für ZIP".into());
    }
    // EOCD liegt innerhalb der letzten 65557 Bytes (22 Bytes Header + max 65535 Bytes Kommentar)
    let tail_len = file_size.min(65_557) as usize;
    let tail_start = file_size - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start))
        .map_err(|e| e.to_string())?;
    let mut tail = vec![0u8; tail_len];
    let n = read_up_to(file, &mut tail).map_err(|e| e.to_string())?;
    tail.truncate(n);

    // Rückwärts nach EOCD-Signatur `PK\x05\x06` suchen
    let mut eocd_pos = None;
    if tail.len() >= 22 {
        for i in (0..=tail.len() - 22).rev() {
            if &tail[i..i + 4] == b"PK\x05\x06" {
                let comment_len = read_u16_le(&tail[i + 20..i + 22]) as usize;
                if i + 22 + comment_len == tail.len() {
                    eocd_pos = Some(i);
                    break;
                }
            }
        }
    }
    let eocd_idx = eocd_pos.ok_or("Kein ZIP End-of-Central-Directory gefunden")?;

    let mut total_entries = read_u16_le(&tail[eocd_idx + 10..eocd_idx + 12]) as usize;
    let mut cd_size = read_u32_le(&tail[eocd_idx + 12..eocd_idx + 16]) as u64;
    let mut cd_offset = read_u32_le(&tail[eocd_idx + 16..eocd_idx + 20]) as u64;

    // Basis-Unterstützung für ZIP64 EOCD Locator (`PK\x06\x07`) unmittelbar vor dem EOCD
    if (cd_offset == 0xFFFF_FFFF || cd_size == 0xFFFF_FFFF || total_entries == 0xFFFF)
        && eocd_idx >= 20
        && &tail[eocd_idx - 20..eocd_idx - 16] == b"PK\x06\x07"
    {
        let zip64_eocd_off = read_u64_le(&tail[eocd_idx - 12..eocd_idx - 4]);
        if zip64_eocd_off + 56 <= file_size {
            file.seek(SeekFrom::Start(zip64_eocd_off))
                .map_err(|e| e.to_string())?;
            let mut z64 = [0u8; 56];
            if read_up_to(file, &mut z64).unwrap_or(0) == 56 && &z64[0..4] == b"PK\x06\x06" {
                total_entries = read_u64_le(&z64[32..40]).min(usize::MAX as u64) as usize;
                cd_size = read_u64_le(&z64[40..48]);
                cd_offset = read_u64_le(&z64[48..56]);
            }
        }
    }

    if cd_offset >= file_size {
        return Err("Ungültiger Central-Directory-Offset".into());
    }

    // Sicherheitslimit: max. 4 MiB Central Directory lesen (reicht für zehntausende Einträge)
    let read_len = cd_size.min(file_size - cd_offset).min(4 * 1024 * 1024) as usize;
    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|e| e.to_string())?;
    let mut cd = vec![0u8; read_len];
    let cd_n = read_up_to(file, &mut cd).map_err(|e| e.to_string())?;
    cd.truncate(cd_n);

    let mut entries = Vec::with_capacity(total_entries.min(MAX_ZIP_PREVIEW_ENTRIES));
    let mut pos = 0usize;
    let mut total_uncompressed = 0u64;
    let mut total_compressed = 0u64;
    let mut parsed_count = 0usize;

    while pos + 46 <= cd.len() {
        if &cd[pos..pos + 4] != b"PK\x01\x02" {
            break;
        }
        let comp_sz = read_u32_le(&cd[pos + 20..pos + 24]) as u64;
        let uncomp_sz = read_u32_le(&cd[pos + 24..pos + 28]) as u64;
        let name_len = read_u16_le(&cd[pos + 28..pos + 30]) as usize;
        let extra_len = read_u16_le(&cd[pos + 30..pos + 32]) as usize;
        let comment_len = read_u16_le(&cd[pos + 32..pos + 34]) as usize;

        let name_start = pos + 46;
        let next_pos = name_start
            .saturating_add(name_len)
            .saturating_add(extra_len)
            .saturating_add(comment_len);
        if next_pos > cd.len() {
            break;
        }

        let name_raw = String::from_utf8_lossy(&cd[name_start..name_start + name_len]);
        let name = sanitize_preview_line(&name_raw);
        let is_dir = name.ends_with('/');

        total_compressed = total_compressed.saturating_add(comp_sz);
        total_uncompressed = total_uncompressed.saturating_add(uncomp_sz);
        parsed_count += 1;

        if entries.len() < MAX_ZIP_PREVIEW_ENTRIES {
            entries.push(ZipPreviewEntry {
                name,
                uncompressed_size: uncomp_sz,
                compressed_size: comp_sz,
                is_dir,
            });
        }
        pos = next_pos;
    }

    let final_total = total_entries.max(parsed_count);
    let truncated = entries.len() < final_total;

    Ok(FilePreviewKind::ZipArchive {
        entries,
        total_entries: final_total,
        total_uncompressed,
        total_compressed,
        truncated,
    })
}

fn read_u16_le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn read_u32_le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn read_u64_le(b: &[u8]) -> u64 {
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn detect_magic_type(buf: &[u8], path: &Path) -> &'static str {
    if buf.len() >= 4 && &buf[..4] == b"GGUF" {
        return "GGUF LLM-Modell";
    }
    if buf.len() >= 8 && &buf[..8] == b"\x89PNG\r\n\x1a\n" {
        return "PNG-Bild";
    }
    if buf.len() >= 3 && &buf[..3] == b"\xFF\xD8\xFF" {
        return "JPEG-Bild";
    }
    if buf.len() >= 6 && (&buf[..6] == b"GIF87a" || &buf[..6] == b"GIF89a") {
        return "GIF-Bild";
    }
    if buf.len() >= 12 && &buf[..4] == b"RIFF" && &buf[8..12] == b"WEBP" {
        return "WebP-Bild";
    }
    if buf.len() >= 5 && &buf[..5] == b"%PDF-" {
        return "PDF-Dokument";
    }
    if buf.len() >= 2 && &buf[..2] == b"\x1F\x8B" {
        return "GZIP-Archiv (.gz / .tar.gz)";
    }
    if buf.len() >= 4 && &buf[..4] == b"\x28\xB5\x2F\xFD" {
        return "Zstandard-Archiv (.zst)";
    }
    if buf.len() >= 6 && &buf[..6] == b"\xFD7zXZ\x00" {
        return "XZ-Archiv (.xz)";
    }
    if buf.len() >= 6 && &buf[..6] == b"7z\xBC\xAF\x27\x1C" {
        return "7-Zip-Archiv (.7z)";
    }
    if buf.len() >= 3 && &buf[..3] == b"BZh" {
        return "BZIP2-Archiv (.bz2)";
    }
    if buf.len() >= 7 && &buf[..7] == b"Rar!\x1A\x07\x00"
        || buf.len() >= 8 && &buf[..8] == b"Rar!\x1A\x07\x01\x00"
    {
        return "RAR-Archiv (.rar)";
    }
    if buf.len() >= 16 && &buf[..16] == b"SQLite format 3\0" {
        return "SQLite-3-Datenbank";
    }
    if buf.len() >= 4 && &buf[..4] == b"\x7FELF" {
        return "ELF-Binary / Shared Library";
    }
    if buf.len() >= 4 && &buf[..4] == b"\x00asm" {
        return "WebAssembly-Modul (.wasm)";
    }
    if buf.len() >= 2 && &buf[..2] == b"MZ" {
        return "Windows PE/EXE/DLL";
    }
    if buf.len() >= 12 && &buf[4..8] == b"ftyp" {
        return "MP4 / MOV Media";
    }
    if buf.len() >= 4 && &buf[..4] == b"\x1A\x45\xDF\xA3" {
        return "Matroska / WebM Video";
    }
    if buf.len() >= 4 && &buf[..4] == b"fLaC" {
        return "FLAC-Audio";
    }
    if buf.len() >= 4 && &buf[..4] == b"OggS" {
        return "Ogg-Audio/Media";
    }
    if buf.len() >= 263 && &buf[257..262] == b"ustar" {
        return "TAR-Archiv";
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("safetensors"))
        .unwrap_or(false)
    {
        return "SafeTensors ML-Gewichte";
    }
    "Binärdatei"
}

fn format_hex_dump(bytes: &[u8]) -> Vec<String> {
    let mut lines = Vec::new();
    for (row_idx, chunk) in bytes.chunks(16).enumerate() {
        let offset = row_idx * 16;
        let mut hex = String::with_capacity(48);
        let mut ascii = String::with_capacity(16);
        for i in 0..16 {
            if let Some(&b) = chunk.get(i) {
                hex.push_str(&format!("{b:02x} "));
                if (0x20..=0x7E).contains(&b) {
                    ascii.push(b as char);
                } else {
                    ascii.push('.');
                }
            } else {
                hex.push_str("   ");
                ascii.push(' ');
            }
            if i == 7 {
                hex.push(' ');
            }
        }
        lines.push(format!("{offset:04x}:  {hex} |{ascii}|"));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn preview_reads_text_and_binary_magic() {
        let dir = std::env::temp_dir().join(format!("k-dirsize-prev-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let txt = dir.join("global.json");
        fs::write(&txt, "{\n  \"version\": \"1.0\",\n  \"ok\": true\n}\n").unwrap();
        let p = read_file_preview(&txt, 8192).unwrap();
        match p.kind {
            FilePreviewKind::Text { lines, truncated } => {
                assert!(!truncated);
                assert_eq!(lines.len(), 4);
                assert!(lines[1].contains("\"version\""));
            }
            other => panic!("erwartete Text-Vorschau, bekam {other:?}"),
        }

        let gguf = dir.join("demo.gguf");
        fs::write(&gguf, b"GGUF\x03\x00\x00\x00\x00\x00\x00\x00").unwrap();
        let p2 = read_file_preview(&gguf, 8192).unwrap();
        match p2.kind {
            FilePreviewKind::Binary {
                file_type,
                hex_lines,
            } => {
                assert_eq!(file_type, "GGUF LLM-Modell");
                assert!(!hex_lines.is_empty());
            }
            other => panic!("erwartete Binary-Vorschau, bekam {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_parses_minimal_zip_central_directory() {
        let dir = std::env::temp_dir().join(format!("k-dirsize-zip-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("sample.zip");

        // Minimales valides ZIP (Store-Modus, 1 Datei `docs/readme.md`, Inhalt `hi`)
        let name = b"docs/readme.md";
        let data = b"hi";
        let mut z = Vec::new();
        // Local File Header
        z.extend_from_slice(b"PK\x03\x04");
        z.extend_from_slice(&20u16.to_le_bytes()); // version
        z.extend_from_slice(&0u16.to_le_bytes()); // flags
        z.extend_from_slice(&0u16.to_le_bytes()); // method = store
        z.extend_from_slice(&0u16.to_le_bytes()); // time
        z.extend_from_slice(&0u16.to_le_bytes()); // date
        z.extend_from_slice(&0u32.to_le_bytes()); // crc
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes()); // extra len
        z.extend_from_slice(name);
        z.extend_from_slice(data);

        let cd_offset = z.len() as u32;
        // Central Directory Header
        z.extend_from_slice(b"PK\x01\x02");
        z.extend_from_slice(&20u16.to_le_bytes()); // version made by
        z.extend_from_slice(&20u16.to_le_bytes()); // version needed
        z.extend_from_slice(&0u16.to_le_bytes()); // flags
        z.extend_from_slice(&0u16.to_le_bytes()); // method
        z.extend_from_slice(&0u16.to_le_bytes()); // time
        z.extend_from_slice(&0u16.to_le_bytes()); // date
        z.extend_from_slice(&0u32.to_le_bytes()); // crc
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(data.len() as u32).to_le_bytes());
        z.extend_from_slice(&(name.len() as u16).to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes()); // extra
        z.extend_from_slice(&0u16.to_le_bytes()); // comment
        z.extend_from_slice(&0u16.to_le_bytes()); // disk
        z.extend_from_slice(&0u16.to_le_bytes()); // int attr
        z.extend_from_slice(&0u32.to_le_bytes()); // ext attr
        z.extend_from_slice(&0u32.to_le_bytes()); // local header offset
        z.extend_from_slice(name);

        let cd_size = (z.len() as u32) - cd_offset;
        // End of Central Directory
        z.extend_from_slice(b"PK\x05\x06");
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&1u16.to_le_bytes());
        z.extend_from_slice(&1u16.to_le_bytes());
        z.extend_from_slice(&cd_size.to_le_bytes());
        z.extend_from_slice(&cd_offset.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());

        let mut f = File::create(&zip_path).unwrap();
        f.write_all(&z).unwrap();
        drop(f);

        let prev = read_file_preview(&zip_path, 8192).unwrap();
        match prev.kind {
            FilePreviewKind::ZipArchive {
                entries,
                total_entries,
                total_uncompressed,
                ..
            } => {
                assert_eq!(total_entries, 1);
                assert_eq!(total_uncompressed, 2);
                assert_eq!(entries[0].name, "docs/readme.md");
            }
            other => panic!("erwartete ZIP-Vorschau, bekam {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
