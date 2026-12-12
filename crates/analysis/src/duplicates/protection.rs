//! Hard-link exclusions and explicitly reversible, shared write protection.
use super::{
    hardlinks::{changed, compatible},
    CheckedFile,
};
use dirsize_core::{
    snapshot::{file_info, FileInfo},
    ActionKind, ActionLog, ActionLogEntry,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub fn exclusions(text: &str) -> io::Result<Vec<PathBuf>> {
    text.lines()
        .filter_map(|s| s.trim().strip_prefix("hardlink_ignore="))
        .map(|line| {
            dirsize_core::json::parse(line)
                .ok()
                .and_then(|j| j.as_str().map(PathBuf::from))
                .filter(|p| p.is_absolute())
                .ok_or_else(|| io::Error::other("Invalid hardlink_ignore"))
        })
        .collect()
}

pub(super) fn check_exclusions(a: &Path, b: &Path) -> io::Result<()> {
    let Some(conf) = dirsize_core::settings_conf_path() else {
        return Ok(());
    };
    let text = match fs::read_to_string(conf) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let ignored = exclusions(&text)?;
    if ignored.is_empty() {
        return Ok(());
    }
    for path in [a, b] {
        let resolved = path.canonicalize()?;
        for dir in &ignored {
            if path.starts_with(dir) || resolved.starts_with(dir) || same_ancestor(&resolved, dir)?
            {
                return Err(io::Error::other(format!(
                    "Ordner ausgeschlossen / Excluded folder: {}",
                    dir.display()
                )));
            }
        }
    }
    Ok(())
}

// Case variants, junctions and alternate spellings of the same directory.
fn same_ancestor(path: &Path, dir: &Path) -> io::Result<bool> {
    let folder = match dir.canonicalize() {
        Ok(d) => dirsize_core::snapshot::stamp(&d)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    for parent in path.ancestors().skip(1) {
        if dirsize_core::snapshot::stamp(parent)?.same_object(&folder) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(unix)]
fn mode(p: &fs::Permissions) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    p.mode() & 0o7777
}
#[cfg(windows)]
fn mode(p: &fs::Permissions) -> u32 {
    if p.readonly() {
        0
    } else {
        0o200
    }
}

fn set_mode(f: &fs::File, value: u32) -> io::Result<()> {
    let mut perm = f.metadata()?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        perm.set_mode(value);
    }
    #[cfg(windows)]
    perm.set_readonly(value == 0);
    f.set_permissions(perm)?;
    if mode(&f.metadata()?.permissions()) != value {
        return Err(changed());
    }
    Ok(())
}

pub struct Protected(std::collections::HashMap<String, u32>);

impl Protected {
    pub fn load() -> Self {
        let rows =
            ActionLog::read_recent_matching(usize::MAX, |e| e.kind == ActionKind::LinkProtect);
        Self(
            rows.into_iter()
                .filter_map(|row| {
                    let (key, value) = row.link_proof.as_deref()?.split_once(':')?;
                    let bits = u32::from_str_radix(value, 8).ok()?;
                    (bits <= 0o777 && bits & 0o222 != 0).then(|| (key.to_owned(), bits))
                })
                .collect(),
        )
    }

    pub fn original_mode(&self, info: &FileInfo) -> Option<u32> {
        self.0.get(&info.stamp.permission_key()).copied()
    }
}

pub fn check_protectable(path: &Path, expected: &FileInfo) -> io::Result<()> {
    if !ActionLog::is_persistent() || ActionLog::default_path().is_none() {
        return Err(io::Error::other("Schreibschutz benötigt das lokale Protokoll / Write protection needs the local action log"));
    }
    // Check access to the journal and chmod rights before the first replacement.
    let log = ActionLog::default_path().ok_or_else(changed)?;
    if let Some(parent) = log.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::OpenOptions::new().append(true).create(true).open(log)?;
    let file = CheckedFile::open_for_mode(path, true)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.file.metadata()?.uid() != unsafe { libc::geteuid() } {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let bits = mode(&file.file.metadata()?.permissions());
    if bits & 0o7000 != 0 || bits & 0o222 == 0 || &file_info(path)? != expected {
        return Err(changed());
    }
    compatible(path, &file.file, path, &file.file)
}

/// Operate on the verified handle. Only restore the exact original mode for the
/// unchanged protected object, never grant write permission based on a path alone.
pub fn write_protection(path: &Path, expected: &FileInfo, restore: Option<u32>) -> io::Result<()> {
    dirsize_core::validate_safe_delete_path(path).map_err(io::Error::other)?;
    if expected.links < 2 || expected.stamp.link || expected.stamp.dir {
        return Err(changed());
    }
    if restore.is_none() {
        check_protectable(path, expected)?;
    }
    let f = CheckedFile::open_for_mode(path, true)?;
    compatible(path, &f.file, path, &f.file)?;
    let old = mode(&f.file.metadata()?.permissions());
    let new = match restore {
        Some(bits)
            if Protected::load().original_mode(expected) == Some(bits) && bits & !0o222 == old =>
        {
            bits
        }
        Some(_) => return Err(changed()),
        None if old & 0o222 != 0 && old & 0o7000 == 0 => old & !0o222,
        None => return Err(changed()),
    };
    f.verify(path)?;
    if &file_info(path)? != expected {
        return Err(changed());
    }
    set_mode(&f.file, new)?;
    let record = || -> io::Result<()> {
        f.verify(path)?;
        let info = file_info(path)?;
        if !info.stamp.same_object(&expected.stamp) || info.links != expected.links {
            return Err(changed());
        }
        let mut row = ActionLogEntry::now(
            if restore.is_some() {
                ActionKind::LinkUnprotect
            } else {
                ActionKind::LinkProtect
            },
            0,
            info.links.try_into().unwrap_or(u32::MAX),
            path.to_owned(),
            None,
        );
        row.link_proof = Some(format!("{}:{old:o}", info.stamp.permission_key()));
        ActionLog::append(&row).map_err(io::Error::other)
    };
    if let Err(e) = record() {
        if mode(&f.file.metadata()?.permissions()) == new {
            set_mode(&f.file, old)?;
        }
        return Err(e);
    }
    Ok(())
}
