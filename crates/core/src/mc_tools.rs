use crate::{NodeId, TreeStore};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
#[path = "sandbox_archive.rs"]
mod sandbox_archive;

/// Case-insensitiver Zero-Dependency Wildcard-Matcher (`*` = beliebig viele Zeichen, `?` = 1 Zeichen).
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.to_lowercase().chars().collect();
    let txt: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < txt.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == txt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

/// Benennt eine Datei oder einen Ordner sicher im selben Verzeichnis um (verhindert versehentliches Überschreiben).
pub fn rename_entry(src: &Path, new_name: &str) -> Result<PathBuf, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Neuer Name darf nicht leer sein.".into());
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed == "." || trimmed == ".." {
        return Err("Name darf keine Pfadtrenner (/ oder \\) enthalten.".into());
    }
    let parent = src
        .parent()
        .ok_or_else(|| "Elternverzeichnis nicht ermittelbar.".to_string())?;
    let dst = parent.join(trimmed);
    if dst == src {
        return Ok(dst);
    }
    if dst.symlink_metadata().is_ok() {
        return Err(format!("Ziel existiert bereits: {}", dst.display()));
    }
    crate::validate_safe_delete_path(src).map_err(|e| e.to_string())?;
    crate::delete::rename_planned(src, &dst)
        .map_err(|e| format!("Umbenennen fehlgeschlagen: {e}"))?;
    Ok(dst)
}

/// Sucht blitzschnell direkt im bereits gescannten `TreeStore` im RAM (Wildcard oder Substring).
pub fn search_store(store: &TreeStore, query: &str, limit: usize) -> Vec<NodeId> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let has_wild = q.contains('*') || q.contains('?');
    let q_low = q.to_lowercase();
    let mut hits: Vec<(u64, NodeId)> = Vec::new();

    for raw_id in 1..store.len() {
        let id = NodeId(raw_id as u32);
        let Some(node) = store.get(id) else {
            continue;
        };
        if node.is_deleted() {
            continue;
        }
        let name = store.name_lossy(id);
        let matched = if has_wild {
            wildcard_match(q, &name)
        } else {
            name.to_lowercase().contains(&q_low)
        };
        if matched {
            hits.push((node.allocated_size, id));
        }
    }

    // Größte Treffer zuerst (TreeSize-typisch!), bei gleicher Größe nach NodeId
    hits.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    hits.truncate(limit);
    hits.into_iter().map(|(_, id)| id).collect()
}

/// Liest die aktuellen Unix-Rechte als Oktalzahl (z. B. `0o755`) + lesbaren String (`rwxr-xr-x`).
#[cfg(unix)]
pub fn format_unix_mode(path: &Path) -> Result<(u32, String), String> {
    use std::os::unix::fs::MetadataExt;
    let mode = fs::symlink_metadata(path)
        .map_err(|e| format!("Metadaten nicht lesbar: {e}"))?
        .mode()
        & 0o7777;
    Ok((mode, format_mode_rwx(mode)))
}

#[cfg(not(unix))]
pub fn format_unix_mode(_path: &Path) -> Result<(u32, String), String> {
    Err("Unix-Dateirechte nur unter Unix/Linux verfügbar.".into())
}

pub fn format_mode_rwx(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    for shift in [6u32, 3, 0] {
        let bits = (mode >> shift) & 7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}

/// Wendet eine intuitive `chmod`-Angabe an (`+x`, `-x`, `u+x`, `+w`, `-w`, oder oktal `755` / `0644`).
#[cfg(unix)]
pub fn apply_chmod(path: &Path, spec: &str) -> Result<(u32, String), String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let s = spec.trim();
    if s.is_empty() {
        return Err("Leere Rechte-Angabe.".into());
    }
    let meta = fs::metadata(path).map_err(|e| format!("Datei nicht lesbar: {e}"))?;
    let cur = meta.mode() & 0o7777;

    let new_mode = if s.chars().all(|c| ('0'..='7').contains(&c)) && s.len() <= 4 {
        u32::from_str_radix(s, 8).map_err(|_| format!("Ungültiger Oktal-Modus: {s}"))?
    } else {
        match s {
            "+x" | "a+x" => cur | 0o111,
            "-x" | "a-x" => cur & !0o111,
            "u+x" => cur | 0o100,
            "u-x" => cur & !0o100,
            "+w" | "u+w" => cur | 0o200,
            "-w" | "a-w" => cur & !0o222,
            "+r" | "a+r" => cur | 0o444,
            _ => {
                return Err(format!(
                    "Unbekanntes Rechte-Format '{s}' (erlaubt: +x, -x, u+x, +w, -w oder Oktal wie 755 / 644)"
                ));
            }
        }
    };

    fs::set_permissions(path, fs::Permissions::from_mode(new_mode))
        .map_err(|e| format!("chmod fehlgeschlagen: {e}"))?;
    Ok((new_mode, format_mode_rwx(new_mode)))
}

#[cfg(not(unix))]
pub fn apply_chmod(_path: &Path, _spec: &str) -> Result<(u32, String), String> {
    Err("chmod ist nur unter Unix/Linux verfügbar.".into())
}

/// Legt einen symbolischen Link auf `src` im Zielverzeichnis `target_dir` an.
#[cfg(unix)]
pub fn create_symlink_in_dir(src: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    if !target_dir.is_dir() {
        return Err(format!("Ziel ist kein Ordner: {}", target_dir.display()));
    }
    let name = src
        .file_name()
        .ok_or_else(|| "Dateiname nicht ermittelbar.".to_string())?;
    let mut dst = target_dir.join(name);
    if dst.symlink_metadata().is_ok() {
        let stem = src.file_name().and_then(|s| s.to_str()).unwrap_or("link");
        dst = target_dir.join(format!("{stem}.link"));
        let mut n = 2usize;
        while dst.symlink_metadata().is_ok() {
            dst = target_dir.join(format!("{stem}.link{n}"));
            n += 1;
        }
    }
    std::os::unix::fs::symlink(src, &dst).map_err(|e| format!("Symlink fehlgeschlagen: {e}"))?;
    Ok(dst)
}

#[cfg(windows)]
pub fn create_symlink_in_dir(src: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    if !target_dir.is_dir() {
        return Err(format!("Ziel ist kein Ordner: {}", target_dir.display()));
    }
    let name = src
        .file_name()
        .ok_or_else(|| "Dateiname nicht ermittelbar.".to_string())?;
    let mut dst = target_dir.join(name);
    if dst.symlink_metadata().is_ok() {
        let stem = src.file_name().and_then(|s| s.to_str()).unwrap_or("link");
        dst = target_dir.join(format!("{stem}.link"));
        let mut n = 2usize;
        while dst.symlink_metadata().is_ok() {
            dst = target_dir.join(format!("{stem}.link{n}"));
            n += 1;
        }
    }
    let is_dir = fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false);
    let res = if is_dir {
        std::os::windows::fs::symlink_dir(src, &dst)
    } else {
        std::os::windows::fs::symlink_file(src, &dst)
    };
    res.map_err(|e| {
        format!("Symlink fehlgeschlagen (unter Windows ggf. Entwicklermodus/Admin nötig): {e}")
    })?;
    Ok(dst)
}

#[cfg(not(any(unix, windows)))]
pub fn create_symlink_in_dir(_src: &Path, _target_dir: &Path) -> Result<PathBuf, String> {
    Err("Symlinks sind auf dieser Plattform nicht verfügbar.".into())
}

/// Prüft, ob ein Dateiname ein unterstütztes Archivformat hat.
pub fn is_supported_archive(path: &Path) -> bool {
    let low = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    low.ends_with(".zip")
        || low.ends_with(".tar")
        || low.ends_with(".tar.gz")
        || low.ends_with(".tgz")
        || low.ends_with(".tar.bz2")
        || low.ends_with(".tar.xz")
        || low.ends_with(".tar.zst")
}

/// Schützt lokale Archivpfade vor Argument-Injection (`-…`) und GNU-`tar`-Remote-Host-Parsing
/// (`host:datei.tar` ohne `/` würde sonst `rsh`/`ssh` starten!).
fn safe_local_archive_path(path: &Path) -> PathBuf {
    if path.is_relative() {
        let s = path.to_string_lossy();
        if s.starts_with('-') || (!s.contains('/') && !s.contains('\\') && s.contains(':')) {
            return Path::new(".").join(path);
        }
    }
    path.to_path_buf()
}

/// Konfiguriert `tar` so, dass Doppelpunkte in Pfaden niemals als Remote-Host gedeutet werden.
fn tar_cmd() -> Command {
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new("tar");
        cmd.arg("--force-local");
        cmd
    }
    #[cfg(not(target_os = "linux"))]
    {
        Command::new("tar")
    }
}

/// Entpackt ein Archiv (`.zip` / `.tar*`) über System-`unzip` / `tar` in `dest_dir`.
pub fn extract_archive(archive: &Path, dest_dir: &Path) -> Result<(), String> {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    if let Some(directory) = crate::audit::app_storage_directory() {
        return sandbox_archive::extract(directory, archive, dest_dir);
    }
    let dest = std::path::absolute(dest_dir).map_err(|e| e.to_string())?;
    if fs::symlink_metadata(&dest).is_ok() {
        return Err(format!(
            "Ziel existiert bereits / Destination already exists: {}",
            dest.display()
        ));
    }
    let parent = dest.parent().ok_or("Missing destination parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let staging = crate::temp_dir::TempDir::new_in(parent).map_err(|e| e.to_string())?;
    let output = staging.path().join("unpacked");
    extract_archive_direct(archive, &output)?;
    crate::delete::rename_planned(&output, &dest).map_err(|e| e.to_string())
}

fn extract_archive_direct(archive: &Path, dest_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("Zielordner nicht anlegbar: {e}"))?;
    let safe_archive = safe_local_archive_path(archive);
    let low = archive
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let out = if low.ends_with(".zip") {
        if cfg!(windows) {
            // Windows 10/11 bringt bsdtar (`tar.exe`) mit, das auch `.zip` nativ entpackt
            tar_cmd()
                .arg("-xf")
                .arg(&safe_archive)
                .arg("-C")
                .arg(dest_dir)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("'tar' nicht verfügbar: {e}"))?
        } else {
            Command::new("unzip")
                .arg("-n")
                .arg(&safe_archive)
                .arg("-d")
                .arg(dest_dir)
                .stdin(Stdio::null())
                .output()
                .or_else(|_| {
                    tar_cmd()
                        .arg("-xf")
                        .arg(&safe_archive)
                        .arg("-C")
                        .arg(dest_dir)
                        .stdin(Stdio::null())
                        .output()
                })
                .map_err(|e| format!("'unzip'/'tar' nicht verfügbar: {e}"))?
        }
    } else {
        tar_cmd()
            .arg("-xf")
            .arg(&safe_archive)
            .arg("-C")
            .arg(dest_dir)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("'tar' nicht verfügbar: {e}"))?
    };

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr.lines().next().unwrap_or("Entpacken fehlgeschlagen");
        Err(format!("Entpacken fehlgeschlagen: {msg}"))
    }
}

/// Macht Archiv-Mitgliedsnamen sicher für die Übergabe an `tar`/`zip`:
///
/// * Namen, die mit `-` beginnen, werden zu `./-name` – sonst würden `tar`/`zip` sie als
///   **Optionen** auswerten (z. B. `--use-compress-program=…` / `--checkpoint-action=exec=…`
///   bzw. `zip -TT=…` → Ausführung beliebiger Befehle über präparierte Dateinamen).
/// * Absolute Pfade, `..`-Komponenten und leere Namen werden abgelehnt.
pub fn sanitize_archive_members(rel_names: &[String]) -> Result<Vec<String>, String> {
    rel_names
        .iter()
        .map(|n| {
            let p = Path::new(n);
            if n.is_empty()
                || p.is_absolute()
                || p.components().any(|c| {
                    matches!(
                        c,
                        std::path::Component::ParentDir
                            | std::path::Component::RootDir
                            | std::path::Component::Prefix(_)
                    )
                })
            {
                return Err(format!("Ungültiger Eintragsname für Archiv: {n:?}"));
            }
            Ok(if n.starts_with('-') {
                format!("./{n}")
            } else {
                n.clone()
            })
        })
        .collect()
}

/// Packt eine oder mehrere Quellen aus `base_dir` in ein `.tar.gz` oder `.zip` Archiv.
pub fn create_archive(
    base_dir: &Path,
    rel_names: &[String],
    dest_archive: &Path,
) -> Result<(), String> {
    if rel_names.is_empty() {
        return Err("Keine Einträge zum Packen ausgewählt.".into());
    }
    let rel_names = sanitize_archive_members(rel_names)?;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    if let Some(directory) = crate::audit::app_storage_directory() {
        return sandbox_archive::create(directory, base_dir, &rel_names, dest_archive);
    }
    let dest = std::path::absolute(dest_archive).map_err(|e| e.to_string())?;
    if fs::symlink_metadata(&dest).is_ok() {
        return Err(format!(
            "Ziel existiert bereits / Destination already exists: {}",
            dest.display()
        ));
    }
    let parent = dest.parent().ok_or("Missing archive parent")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let staging = crate::temp_dir::TempDir::new_in(parent).map_err(|e| e.to_string())?;
    let workspace = staging.path().canonicalize().map_err(|e| e.to_string())?;
    for member in &rel_names {
        if base_dir
            .join(member)
            .canonicalize()
            .is_ok_and(|src| workspace.starts_with(src))
        {
            return Err("Archive cannot contain its own output directory".into());
        }
    }
    let output = staging
        .path()
        .join(dest.file_name().ok_or("Missing archive name")?);
    create_archive_direct(base_dir, &rel_names, &output, false)?;
    crate::delete::rename_planned(&output, &dest).map_err(|e| e.to_string())
}

fn create_archive_direct(
    base_dir: &Path,
    rel_names: &[String],
    dest_archive: &Path,
    preserve_symlinks: bool,
) -> Result<(), String> {
    if let Some(par) = dest_archive.parent() {
        fs::create_dir_all(par).map_err(|e| format!("Zielordner nicht anlegbar: {e}"))?;
    }
    let low = dest_archive
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let safe_dest = safe_local_archive_path(dest_archive);
    let out = if low.ends_with(".zip") {
        if cfg!(windows) {
            let mut cmd = tar_cmd();
            cmd.arg("-a")
                .arg("-cf")
                .arg(&safe_dest)
                .arg("-C")
                .arg(base_dir)
                .args(rel_names)
                .stdin(Stdio::null());
            cmd.output()
                .map_err(|e| format!("'tar' nicht verfügbar: {e}"))?
        } else {
            let mut cmd = Command::new("zip");
            if preserve_symlinks {
                cmd.arg("-y");
            }
            cmd.arg("-r")
                .arg("-q")
                .arg(&safe_dest)
                .args(rel_names)
                .current_dir(base_dir)
                .stdin(Stdio::null());
            cmd.output()
                .map_err(|e| format!("'zip' nicht verfügbar: {e}"))?
        }
    } else {
        // Kompression passend zur Endung – sonst entstünde z. B. eine gzip-Datei namens `.tar.zst`
        let flags: &[&str] = if low.ends_with(".tar.xz") || low.ends_with(".txz") {
            &["-cJf"]
        } else if low.ends_with(".tar.bz2") || low.ends_with(".tbz2") {
            &["-cjf"]
        } else if low.ends_with(".tar.zst") || low.ends_with(".tzst") {
            &["--zstd", "-cf"]
        } else if low.ends_with(".tar") {
            &["-cf"]
        } else {
            &["-czf"]
        };
        let mut cmd = tar_cmd();
        cmd.args(flags)
            .arg(&safe_dest)
            .arg("-C")
            .arg(base_dir)
            .args(rel_names)
            .stdin(Stdio::null());
        cmd.output()
            .map_err(|e| format!("'tar' nicht verfügbar: {e}"))?
    };

    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr.lines().next().unwrap_or("Packen fehlgeschlagen");
        Err(format!("Packen fehlgeschlagen: {msg}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_never_overwrite_an_existing_destination() {
        let d = crate::temp_dir::TempDir::new().unwrap();
        let archive = d.path().join("photos.zip");
        let output = d.path().join("photos");
        fs::create_dir(&output).unwrap();
        fs::write(output.join("image"), "original").unwrap();
        fs::write(&archive, "archive").unwrap();
        assert!(create_archive(d.path(), &["photos".to_string()], &archive).is_err());
        assert!(extract_archive(&archive, &output).is_err());
        assert_eq!(fs::read(&archive).unwrap(), b"archive");
        assert_eq!(fs::read(output.join("image")).unwrap(), b"original");
    }

    #[test]
    fn wildcard_matcher_handles_stars_questions_and_case() {
        assert!(wildcard_match("*.log", "Error.LOG"));
        assert!(wildcard_match("test_?.txt", "test_1.txt"));
        assert!(!wildcard_match("test_?.txt", "test_12.txt"));
        assert!(wildcard_match("*llama*gguf", "Meta-Llama-3-8B.gguf"));
        assert!(!wildcard_match("*.rs", "readme.md"));
    }

    #[test]
    fn rename_chmod_and_symlink_work() {
        let base = std::env::temp_dir().join(format!("dirsize-mctools-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let target = base.join("links");
        fs::create_dir_all(&target).unwrap();
        let f = base.join("script.sh");
        fs::write(&f, b"#!/bin/sh\necho hi\n").unwrap();

        let renamed = rename_entry(&f, "run.sh").unwrap();
        assert!(renamed.exists() && !f.exists());
        assert!(rename_entry(&renamed, "../bad").is_err());

        #[cfg(unix)]
        {
            let (m, rwx) = apply_chmod(&renamed, "+x").unwrap();
            assert_ne!(m & 0o111, 0);
            assert!(rwx.contains('x'));
            let (m2, _) = apply_chmod(&renamed, "644").unwrap();
            assert_eq!(m2, 0o644);

            let link = create_symlink_in_dir(&renamed, &target).unwrap();
            assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn archive_compression_matches_extension() {
        let base = std::env::temp_dir().join(format!("dirsize-arc-ext-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("a.txt"), "hello hello hello").unwrap();
        let names = vec!["a.txt".to_string()];
        // Magic bytes: gzip 1f 8b, xz fd 37 7a 58 5a, bzip2 "BZh", zstd 28 b5 2f fd
        let cases: [(&str, &[u8]); 4] = [
            ("x.tar.gz", &[0x1f, 0x8b]),
            ("x.tar.xz", &[0xfd, 0x37, 0x7a, 0x58, 0x5a]),
            ("x.tar.bz2", b"BZh"),
            ("x.tar.zst", &[0x28, 0xb5, 0x2f, 0xfd]),
        ];
        for (name, magic) in cases {
            let dest = base.join(name);
            if create_archive(&base, &names, &dest).is_err() {
                // Kompressor (z. B. zstd) auf diesem System nicht installiert → Fehler statt falschem Format ist ok
                assert!(
                    !dest.exists()
                        || fs::metadata(&dest).unwrap().len() == 0
                        || !name.ends_with(".gz")
                );
                continue;
            }
            let head = fs::read(&dest).unwrap();
            assert!(
                head.starts_with(magic),
                "{name}: falsches Format {:02x?}",
                &head[..8.min(head.len())]
            );
            let out = base.join(format!("out-{name}"));
            extract_archive(&dest, &out).unwrap();
            assert_eq!(
                fs::read_to_string(out.join("a.txt")).unwrap(),
                "hello hello hello"
            );
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn archive_member_names_cannot_become_options() {
        let names = vec![
            "normal.txt".to_string(),
            "--use-compress-program=sh x".to_string(),
            "-TT=evil".to_string(),
        ];
        let safe = sanitize_archive_members(&names).unwrap();
        assert_eq!(safe[0], "normal.txt");
        assert!(safe.iter().skip(1).all(|n| n.starts_with("./-")));
        assert!(sanitize_archive_members(&["../etc".to_string()]).is_err());
        assert!(sanitize_archive_members(&["/etc/passwd".to_string()]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn create_archive_does_not_execute_option_like_names() {
        let base = std::env::temp_dir().join(format!("dirsize-arc-inj-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let marker = base.join("PWNED");
        let evil_a = "--checkpoint=1".to_string();
        let evil_b = format!("--checkpoint-action=exec=touch {}", marker.display());
        // Dateinamen dürfen kein '/' enthalten → Marker relativ im base_dir
        let evil_b_rel = "--checkpoint-action=exec=touch PWNED".to_string();
        let _ = evil_b;
        fs::write(base.join(&evil_a), "a").unwrap();
        fs::write(base.join(&evil_b_rel), "b").unwrap();
        fs::write(base.join("ok.txt"), "c").unwrap();
        let names = vec![evil_a, evil_b_rel, "ok.txt".to_string()];
        let dest = base.join("out.tar");
        let res = create_archive(&base, &names, &dest);
        assert!(res.is_ok(), "{res:?}");
        assert!(
            !marker.exists(),
            "tar hat einen Dateinamen als Option ausgeführt!"
        );
        assert!(dest.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn colon_in_archive_name_stays_local() {
        let base = std::env::temp_dir().join(format!("dirsize-arc-colon-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("a.txt"), "local-ok").unwrap();
        let dest = base.join("host:2026.tar");
        create_archive(&base, &["a.txt".to_string()], &dest).unwrap();
        let out = base.join("out");
        extract_archive(&dest, &out).unwrap();
        assert_eq!(fs::read_to_string(out.join("a.txt")).unwrap(), "local-ok");
        let _ = fs::remove_dir_all(&base);
    }
}
