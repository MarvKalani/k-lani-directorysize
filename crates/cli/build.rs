use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; skipping Windows PE version resource");
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let (v1, v2, v3, v4) = parse_win_version(&version);

    let rc_path = out_dir.join("k-dirsize.rc");
    let res_path = out_dir.join("k-dirsize.res");
    let rc_content = format!(
        r#"1 VERSIONINFO
FILEVERSION {v1},{v2},{v3},{v4}
PRODUCTVERSION {v1},{v2},{v3},{v4}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "K-LANI (Marvin Kalani)\0"
      VALUE "FileDescription", "K-LANI DirectorySize - Fast disk usage analyzer (CLI & TUI)\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "InternalName", "k-dirsize\0"
      VALUE "LegalCopyright", "Copyright (c) 2026 Marvin Kalani (K-LANI). MIT OR Apache-2.0\0"
      VALUE "OriginalFilename", "k-dirsize.exe\0"
      VALUE "ProductName", "K-LANI DirectorySize\0"
      VALUE "ProductVersion", "{version}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#
    );

    if fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status();

    if matches!(status, Ok(s) if s.success()) {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    } else {
        println!("cargo:warning=rc.exe failed; skipping Windows PE version resource");
    }
}

fn parse_win_version(ver: &str) -> (u16, u16, u16, u16) {
    let mut parts = ver.split('.');
    let major: u16 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor: u16 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let patch_raw: u64 = parts
        .next()
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if patch_raw <= u16::MAX as u64 {
        (major, minor, patch_raw as u16, 0)
    } else {
        // e.g. 2612084 -> (2612, 84) so both fields fit u16 cleanly
        let hi = ((patch_raw / 1000) % 65535) as u16;
        let lo = (patch_raw % 1000) as u16;
        (major, minor, hi, lo)
    }
}

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits_root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = fs::read_dir(kits_root).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for dir in versions.into_iter().rev() {
        let candidate = dir.join("x64").join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
