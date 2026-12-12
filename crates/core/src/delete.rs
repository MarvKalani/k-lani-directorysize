use crate::arena::CoreError;
use crate::audit::ActionKind;
use std::fs;
use std::path::{Component, Path, PathBuf};
#[cfg(unix)]
use std::time::{SystemTime, UNIX_EPOCH};

/// Löschmodus: Standard ist der Papierkorb; Permanent nur explizit.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum DeleteMode {
    Trash,
    Permanent,
}

/// Ergebnis eines Löschvorgangs (bei `Trash` inkl. Zielpfad im Papierkorb).
#[derive(Clone, Debug, Default)]
pub struct DeleteReport {
    pub trash_destination: Option<PathBuf>,
}

#[cfg(any(unix, windows))]
mod observed;

/// Called on the worker thread. Returning an error from `before` leaves the next entry untouched.
pub trait DeleteProgress {
    fn before(&mut self, path: &Path) -> Result<(), CoreError>;
    fn removed(&mut self);
}

/// Austauschbares Trait für OS-Löschstrategien (XDG-Trash + Partitions-Trash, Win32, macOS, Mock).
pub trait DeleteProvider: Send + Sync {
    fn delete(&self, path: &Path, mode: DeleteMode) -> Result<DeleteReport, CoreError>;
    fn delete_observed(
        &self,
        path: &Path,
        mode: DeleteMode,
        progress: &mut dyn DeleteProgress,
    ) -> Result<DeleteReport, CoreError> {
        progress.before(path)?;
        let result = self.delete(path, mode)?;
        progress.removed();
        Ok(result)
    }
}

/// Sicherheitsprüfung: verhindert katastrophales Löschen von `/`, leeren Pfaden oder Laufwerks-Wurzeln.
pub fn validate_safe_delete_path(path: &Path) -> Result<(), CoreError> {
    if path.as_os_str().is_empty() {
        return Err(CoreError::UnsafePath(path.to_path_buf()));
    }
    let mut normal_components = 0usize;
    for comp in path.components() {
        match comp {
            Component::Normal(_) => normal_components += 1,
            // `..` würde die Komponentenzählung aushebeln: `/home/user/..` hat zwei
            // „normale“ Komponenten, zeigt aber auf das geschützte `/home`.
            Component::ParentDir => return Err(CoreError::UnsafePath(path.to_path_buf())),
            _ => {}
        }
    }
    if normal_components == 0 {
        return Err(CoreError::UnsafePath(path.to_path_buf()));
    }
    // Resolve the containing directory, keeping the final link itself as the target.
    let reject = || CoreError::UnsafePath(path.to_owned());
    let absolute = std::path::absolute(path).map_err(|_| reject())?;
    let name = absolute.file_name().ok_or_else(reject)?;
    let parent = absolute.parent().ok_or_else(reject)?;
    let resolved = parent.canonicalize().map_err(|_| reject())?.join(name);
    let path = resolved.as_path();
    #[cfg(windows)]
    if path.components().any(|c|matches!(c,Component::Normal(n) if n.to_string_lossy().ends_with([' ','.']) || n.to_string_lossy().contains(':'))) {
        return Err(reject());
    }
    let normal_components = path
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    if let Some(home) = crate::home_dir() {
        let home = home.canonicalize().unwrap_or(home);
        if home.starts_with(path) || path.canonicalize().is_ok_and(|p| p == home) {
            return Err(reject());
        }
    }
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        reject_mounts(path)?;
    }
    #[cfg(unix)]
    if normal_components == 1 {
        if let Some(s) = path.to_str() {
            const PROTECTED: &[&str] = &[
                "/bin",
                "/boot",
                "/dev",
                "/etc",
                "/home",
                "/lib",
                "/lib64",
                "/mnt",
                "/opt",
                "/proc",
                "/root",
                "/run",
                "/sbin",
                "/srv",
                "/sys",
                "/tmp",
                "/usr",
                "/var",
                "/System",
                "/Applications",
                "/Library",
                "/Users",
                "/Volumes",
            ];
            if PROTECTED.contains(&s) {
                return Err(CoreError::UnsafePath(path.to_path_buf()));
            }
        }
    }
    #[cfg(windows)]
    if normal_components == 1 {
        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
            let low = name.to_ascii_lowercase();
            const PROTECTED_WIN: &[&str] = &[
                "windows",
                "program files",
                "program files (x86)",
                "programdata",
                "users",
                "$recycle.bin",
                "system volume information",
            ];
            if PROTECTED_WIN.contains(&low.as_str()) {
                return Err(CoreError::UnsafePath(path.to_path_buf()));
            }
        }
    }
    Ok(())
}

fn reject_mounts(path: &Path) -> Result<(), CoreError> {
    let mounts = crate::snapshot::mountpoints().map_err(|e| CoreError::Io(e.to_string()))?;
    if mounts.iter().any(|m| m.starts_with(path)) {
        return Err(CoreError::UnsafePath(path.into()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Some(parent) = path.parent() {
            let device = |p: &Path| {
                fs::symlink_metadata(p)
                    .map(|m| m.dev())
                    .map_err(|e| CoreError::Io(e.to_string()))
            };
            if device(parent)? != device(path)? {
                return Err(CoreError::UnsafePath(path.into()));
            }
        }
    }
    Ok(())
}

/// Zero-Dependency Standard-Löschprovider:
/// - `DeleteMode::Trash`: FreeDesktop XDG-Trash-Spec inkl. **Partitions-Trash (`<mount>/.Trash-<uid>`)**
///   für instant 0-Copy `rename()` auf externen Laufwerken/Partitionen (z. B. `/d`)!
/// - `DeleteMode::Permanent`: direktes `remove_file` / `remove_dir_all` mit Root-Schutz.
#[derive(Default, Clone, Debug)]
pub struct SystemDeleteProvider;

#[cfg(unix)]
impl SystemDeleteProvider {
    /// A planned Cargo cleanup must never fall back to copying and recursively
    /// erasing a live directory across volumes.
    pub fn trash_planned(&self, path: &Path) -> Result<DeleteReport, CoreError> {
        validate_safe_delete_path(path)?;
        move_to_trash_impl(path, false)
    }
}

impl DeleteProvider for SystemDeleteProvider {
    fn delete(&self, path: &Path, mode: DeleteMode) -> Result<DeleteReport, CoreError> {
        validate_safe_delete_path(path)?;
        match mode {
            DeleteMode::Trash => move_to_trash(path),
            DeleteMode::Permanent => {
                #[cfg(any(unix, windows))]
                {
                    struct Continue;
                    impl DeleteProgress for Continue {
                        fn before(&mut self, _: &Path) -> Result<(), CoreError> {
                            Ok(())
                        }
                        fn removed(&mut self) {}
                    }
                    observed::remove(path, &mut Continue)?;
                }
                #[cfg(not(any(unix, windows)))]
                return Err(CoreError::UnsafePath(path.into()));
                Ok(DeleteReport {
                    trash_destination: None,
                })
            }
        }
    }
    fn delete_observed(
        &self,
        path: &Path,
        mode: DeleteMode,
        progress: &mut dyn DeleteProgress,
    ) -> Result<DeleteReport, CoreError> {
        validate_safe_delete_path(path)?;
        #[cfg(any(unix, windows))]
        if mode == DeleteMode::Permanent {
            observed::remove(path, progress)?;
            return Ok(DeleteReport::default());
        }
        progress.before(path)?;
        let result = self.delete(path, mode)?;
        progress.removed();
        Ok(result)
    }
}

#[cfg(unix)]
fn move_to_trash(path: &Path) -> Result<DeleteReport, CoreError> {
    move_to_trash_impl(path, true)
}

#[cfg(unix)]
fn move_to_trash_impl(path: &Path, copy_fallback: bool) -> Result<DeleteReport, CoreError> {
    use std::os::unix::fs::MetadataExt;

    let abs_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| CoreError::Io(e.to_string()))?
            .join(path)
    };

    // macOS nativer Finder-Papierkorb (`~/.Trash`), außer wenn `XDG_DATA_HOME` explizit
    // gesetzt ist (z. B. für isolierte Verify-/Sandbox-Tests).
    #[cfg(target_os = "macos")]
    {
        if let Some(trash) = crate::audit::app_trash_directory() {
            if !copy_fallback {
                return Err(CoreError::Io(
                    "System trash unavailable in app storage".into(),
                ));
            }
            return move_to_app_trash(&abs_path, &trash);
        }
        let explicit_xdg = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .is_some();
        if !explicit_xdg {
            let home = std::env::var("HOME")
                .map_err(|_| CoreError::Io("HOME-Umgebungsvariable nicht gesetzt".into()))?;
            let mac_trash = PathBuf::from(home).join(".Trash");
            ensure_trash_dir(&mac_trash).map_err(|e| CoreError::Io(e.to_string()))?;
            let file_name = abs_path
                .file_name()
                .ok_or_else(|| CoreError::UnsafePath(abs_path.clone()))?;
            let dest = unique_destination_in_dir(&mac_trash, file_name);
            if copy_fallback {
                rename_or_copy_move(&abs_path, &dest)?;
            } else {
                rename_planned(&abs_path, &dest).map_err(|e| CoreError::Io(e.to_string()))?;
            }
            return Ok(DeleteReport {
                trash_destination: Some(dest),
            });
        }
    }

    let src_meta = fs::symlink_metadata(&abs_path).map_err(|e| CoreError::Io(e.to_string()))?;
    let src_dev = src_meta.dev();

    // FreeDesktop Trash-Spec:
    // 1. Wenn explizit `XDG_DATA_HOME` gesetzt ist (z. B. Sandbox-Tests) oder gleiche Partition wie Home -> Home-Trash.
    // 2. Auf separaten Partitionen (z. B. `/d`) -> `<mount>/.Trash-<uid>` für instant 0-Copy `rename()`!
    let (trash_root, info_path_str) = select_trash_location(&abs_path, src_dev)?;

    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    for dir in [&trash_root, &files_dir, &info_dir] {
        ensure_trash_dir(dir).map_err(|e| CoreError::Io(e.to_string()))?;
    }

    let base_name = abs_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CoreError::UnsafePath(abs_path.clone()))?;

    let mut counter = 0u32;
    let (dest_file, dest_info, mut info_handle) = loop {
        let candidate = if counter == 0 {
            base_name.clone()
        } else {
            format!("{base_name}.{counter}")
        };
        counter += 1;
        let dest = files_dir.join(&candidate);
        match fs::symlink_metadata(&dest) {
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(CoreError::Io(e.to_string())),
        }
        let info = info_dir.join(format!("{candidate}.trashinfo"));
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&info)
        {
            Ok(f) => break (dest, info, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(CoreError::Io(e.to_string())),
        }
    };
    let encoded_path = percent_encode_path(&info_path_str);
    let deletion_date = format_iso8601_utc_now();
    use std::io::Write;
    if let Err(e) = write!(
        info_handle,
        "[Trash Info]\nPath={encoded_path}\nDeletionDate={deletion_date}\n"
    ) {
        let _ = fs::remove_file(&dest_info);
        return Err(CoreError::Io(e.to_string()));
    }
    drop(info_handle);
    let moved = rename_planned(&abs_path, &dest_file);
    match moved {
        Ok(()) => Ok(DeleteReport {
            trash_destination: Some(dest_file),
        }),
        Err(err) if copy_fallback && err.raw_os_error() == Some(18) /* EXDEV: Cross-Device Fallback */ => {
            if let Err(e) = copy_then_remove(&abs_path, &dest_file) {
                if fs::symlink_metadata(&dest_file).is_err() {
                    let _ = fs::remove_file(&dest_info);
                }
                return Err(e);
            }
            Ok(DeleteReport {
                trash_destination: Some(dest_file),
            })
        }
        Err(err) => {
            let _ = fs::remove_file(&dest_info);
            Err(CoreError::Io(err.to_string()))
        }
    }
}

#[cfg(unix)]
pub(crate) fn rename_planned(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        Ok(renameat_with(CWD, src, CWD, dst, RenameFlags::NOREPLACE)?)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[cfg(target_os = "macos")]
fn move_to_app_trash(path: &Path, trash: &Path) -> Result<DeleteReport, CoreError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    fs::create_dir_all(trash).map_err(|error| CoreError::Io(error.to_string()))?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let slot = trash.join(format!("{timestamp}-{}-{sequence}", std::process::id()));
        match fs::create_dir(&slot) {
            Ok(()) => {
                return match move_path_to_dir(path, &slot) {
                    Ok(destination) => Ok(DeleteReport {
                        trash_destination: Some(destination),
                    }),
                    Err(error) => {
                        let _ = fs::remove_dir(&slot);
                        Err(error)
                    }
                };
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(CoreError::Io(error.to_string())),
        }
    }
}

#[cfg(unix)]
fn ensure_trash_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.uid() != rustix::process::geteuid().as_raw() {
        return Err(std::io::Error::other("Unsafe trash directory"));
    }
    Ok(())
}

#[cfg(unix)]
fn select_trash_location(abs_path: &Path, src_dev: u64) -> Result<(PathBuf, String), CoreError> {
    use std::os::unix::fs::MetadataExt;

    let data_home = if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if Path::new(&xdg).is_absolute() {
            PathBuf::from(xdg)
        } else {
            default_home_data_dir()?
        }
    } else {
        default_home_data_dir()?
    };
    let home_trash = data_home.join("Trash");
    if home_trash.starts_with(abs_path) {
        return Err(CoreError::UnsafePath(abs_path.to_owned()));
    }

    // Device und UID von `data_home` (oder dem nächsten existierenden Elternverzeichnis) bestimmen
    let home_meta = nearest_existing_metadata(&data_home).or_else(|| {
        std::env::var("HOME")
            .ok()
            .and_then(|h| fs::metadata(h).ok())
    });

    if let Some(meta) = home_meta {
        if meta.dev() != src_dev {
            // Andere Partition (z. B. `/d`): FreeDesktop `<mount>/.Trash-<uid>` für instant 0-Copy `rename()`!
            let uid = rustix::process::geteuid().as_raw();
            if let Some(mount_root) = find_mount_root_for_path(abs_path, src_dev) {
                let part_trash = mount_root.join(format!(".Trash-{uid}"));
                let files_dir = part_trash.join("files");
                let info_dir = part_trash.join("info");
                if ensure_trash_dir(&part_trash).is_ok()
                    && ensure_trash_dir(&files_dir).is_ok()
                    && ensure_trash_dir(&info_dir).is_ok()
                {
                    // FreeDesktop-Spec: in Partitions-Trash ist `Path=` relativ zum Mountpoint!
                    let rel = abs_path
                        .strip_prefix(&mount_root)
                        .unwrap_or(abs_path)
                        .to_string_lossy()
                        .into_owned();
                    return Ok((part_trash, rel));
                }
            }
        }
    }

    Ok((home_trash, abs_path.to_string_lossy().into_owned()))
}

#[cfg(unix)]
fn default_home_data_dir() -> Result<PathBuf, CoreError> {
    let home = std::env::var("HOME")
        .map_err(|_| CoreError::Io("HOME-Umgebungsvariable nicht gesetzt".into()))?;
    Ok(PathBuf::from(home).join(".local/share"))
}

#[cfg(unix)]
fn nearest_existing_metadata(path: &Path) -> Option<fs::Metadata> {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if let Ok(m) = fs::metadata(p) {
            return Some(m);
        }
        cur = p.parent();
    }
    None
}

#[cfg(unix)]
fn find_mount_root_for_path(abs_path: &Path, target_dev: u64) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let mut cur = abs_path.parent()?.to_path_buf();
    // Nach oben laufen, solange das Elternverzeichnis auf demselben Device liegt
    while let Some(parent) = cur.parent() {
        if parent == cur {
            break;
        }
        match fs::metadata(parent) {
            Ok(pm) if pm.dev() == target_dev => {
                cur = parent.to_path_buf();
            }
            _ => break,
        }
    }
    Some(cur)
}

#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn move_to_trash(path: &Path) -> Result<DeleteReport, CoreError> {
    let path = std::path::absolute(path).map_err(|e| CoreError::Io(e.to_string()))?;
    windows::shell_recycle(&path).map_err(|e| CoreError::Io(e.to_string()))?;
    Ok(DeleteReport::default())
}

#[cfg(not(any(unix, windows)))]
fn move_to_trash(path: &Path) -> Result<DeleteReport, CoreError> {
    Err(CoreError::UnsafePath(path.into()))
}

#[cfg(windows)]
pub(crate) fn rename_planned(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let src = wide(src);
    let dst = wide(dst);
    if unsafe { MoveFileW(src.as_ptr(), dst.as_ptr()) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn rename_planned(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Verschiebt eine Datei oder ein Verzeichnis kollisionssicher in `target_dir`.
/// Nutzt auf derselben Partition instant 0-Copy `rename()`, bei Partitionswechsel Copy+Remove.
pub fn move_path_to_dir(src: &Path, target_dir: &Path) -> Result<PathBuf, CoreError> {
    validate_safe_delete_path(src)?;

    let src_meta = fs::symlink_metadata(src).map_err(|e| CoreError::Io(e.to_string()))?;
    let target_meta = fs::metadata(target_dir).map_err(|e| {
        CoreError::Io(format!(
            "Zielverzeichnis ungültig ({}): {e}",
            target_dir.display()
        ))
    })?;
    if !target_meta.is_dir() {
        return Err(CoreError::Io(format!(
            "Ziel ist kein Verzeichnis: {}",
            target_dir.display()
        )));
    }

    let canon_target = fs::canonicalize(target_dir).unwrap_or_else(|_| target_dir.to_path_buf());
    let canon_src = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());

    if src_meta.is_dir() && (canon_target == canon_src || canon_target.starts_with(&canon_src)) {
        return Err(CoreError::Io(
            "Ein Ordner kann nicht in sich selbst oder einen Unterordner verschoben werden.".into(),
        ));
    }
    if canon_src.parent() == Some(canon_target.as_path()) {
        return Err(CoreError::Io(
            "Element befindet sich bereits im gewählten Zielverzeichnis.".into(),
        ));
    }

    let file_name = src
        .file_name()
        .ok_or_else(|| CoreError::UnsafePath(src.to_path_buf()))?;
    let dest = unique_destination_in_dir(target_dir, file_name);
    rename_or_copy_move(src, &dest)?;
    Ok(dest)
}

/// Kopiert eine Datei oder ein Verzeichnis kollisionssicher in `target_dir` (inkl. Symlinks).
pub fn copy_path_to_dir(src: &Path, target_dir: &Path) -> Result<PathBuf, CoreError> {
    validate_safe_delete_path(src)?;

    let src_meta = fs::symlink_metadata(src).map_err(|e| CoreError::Io(e.to_string()))?;
    let target_meta = fs::metadata(target_dir).map_err(|e| {
        CoreError::Io(format!(
            "Zielverzeichnis ungültig ({}): {e}",
            target_dir.display()
        ))
    })?;
    if !target_meta.is_dir() {
        return Err(CoreError::Io(format!(
            "Ziel ist kein Verzeichnis: {}",
            target_dir.display()
        )));
    }

    let canon_target = fs::canonicalize(target_dir).unwrap_or_else(|_| target_dir.to_path_buf());
    let canon_src = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());

    if src_meta.is_dir() && (canon_target == canon_src || canon_target.starts_with(&canon_src)) {
        return Err(CoreError::Io(
            "Ein Ordner kann nicht in sich selbst oder einen Unterordner kopiert werden.".into(),
        ));
    }

    let file_name = src
        .file_name()
        .ok_or_else(|| CoreError::UnsafePath(src.to_path_buf()))?;
    let dest = unique_destination_in_dir(target_dir, file_name);
    staged_copy(src, &dest).map_err(|e| CoreError::Io(e.to_string()))?;
    Ok(dest)
}

/// Macht eine protokollierte Aktion rückgängig, ohne bestehende Dateien zu überschreiben:
/// Verschieben/Papierkorb/Umbenennen zurück an den alten Ort, eine Kopie in den Papierkorb,
/// einen neuen Ordner nur entfernen, solange er leer ist.
pub fn undo_action(
    kind: ActionKind,
    original_source: &Path,
    current_destination: &Path,
) -> Result<Option<PathBuf>, CoreError> {
    if !kind.is_reversible() {
        return Err(CoreError::Io(
            "Diese Aktion kann nicht rückgängig gemacht werden.".into(),
        ));
    }
    match kind {
        ActionKind::Copy => {
            if fs::symlink_metadata(current_destination).is_err() {
                return Err(CoreError::Io(format!(
                    "Kopie existiert nicht mehr: {}",
                    current_destination.display()
                )));
            }
            validate_safe_delete_path(current_destination)?;
            return Ok(move_to_trash(current_destination)?.trash_destination);
        }
        ActionKind::Mkdir => {
            if !original_source.is_dir() {
                return Err(CoreError::Io(format!(
                    "Ordner existiert nicht mehr: {}",
                    original_source.display()
                )));
            }
            validate_safe_delete_path(original_source)?;
            fs::remove_dir(original_source).map_err(|e| CoreError::Io(e.to_string()))?;
            return Ok(None);
        }
        _ => {}
    }
    if fs::symlink_metadata(current_destination).is_err() {
        return Err(CoreError::Io(format!(
            "Ziel existiert nicht mehr (bereits verschoben oder gelöscht): {}",
            current_destination.display()
        )));
    }
    if fs::symlink_metadata(original_source).is_ok() {
        return Err(CoreError::Io(format!(
            "Ursprungspfad ist bereits wieder belegt: {}",
            original_source.display()
        )));
    }
    if let Some(parent) = original_source.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| CoreError::Io(e.to_string()))?;
        }
    }

    rename_or_copy_move(current_destination, original_source)?;

    // Bei Wiederherstellung aus dem FreeDesktop-Papierkorb auch die zugehörige `.trashinfo` entfernen
    if kind == ActionKind::Trash {
        #[cfg(target_os = "macos")]
        if let (Some(trash), Some(slot)) = (
            crate::audit::app_trash_directory(),
            current_destination.parent(),
        ) {
            if slot.parent() == Some(trash.as_path()) {
                let _ = fs::remove_dir(slot);
            }
        }
        if let (Some(fname), Some(files_dir)) = (
            current_destination.file_name(),
            current_destination.parent(),
        ) {
            if files_dir.file_name().and_then(|s| s.to_str()) == Some("files") {
                if let Some(trash_root) = files_dir.parent() {
                    let info_path = trash_root
                        .join("info")
                        .join(format!("{}.trashinfo", fname.to_string_lossy()));
                    let _ = fs::remove_file(info_path);
                }
            }
        }
    }

    Ok(None)
}

fn unique_destination_in_dir(target_dir: &Path, file_name: &std::ffi::OsStr) -> PathBuf {
    let direct = target_dir.join(file_name);
    if fs::symlink_metadata(&direct).is_err() {
        return direct;
    }
    let name_str = file_name.to_string_lossy();
    let (stem, ext) = match name_str.rfind('.') {
        Some(idx) if idx > 0 => (&name_str[..idx], Some(&name_str[idx..])),
        _ => (name_str.as_ref(), None),
    };
    let mut counter = 1u32;
    loop {
        let candidate_name = match ext {
            Some(e) => format!("{stem} ({counter}){e}"),
            None => format!("{stem} ({counter})"),
        };
        let cand = target_dir.join(candidate_name);
        if fs::symlink_metadata(&cand).is_err() {
            return cand;
        }
        counter += 1;
    }
}

fn rename_or_copy_move(src: &Path, dst: &Path) -> Result<(), CoreError> {
    match rename_planned(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device_err(&err) => {
            copy_then_remove(src, dst)?;
            Ok(())
        }
        Err(err) => Err(CoreError::Io(err.to_string())),
    }
}

fn is_cross_device_err(err: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        err.raw_os_error() == Some(18)
    }
    #[cfg(windows)]
    {
        err.raw_os_error() == Some(17)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = err;
        false
    }
}

fn staged_copy(src: &Path, dst: &Path) -> std::io::Result<()> {
    let parent = dst.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let stage = crate::temp_dir::TempDir::new_in(parent)?;
    let temp = stage.path().join("copy");
    copy_recursive(src, &temp)?;
    rename_planned(&temp, dst)
}

fn copy_then_remove(src: &Path, dst: &Path) -> Result<(), CoreError> {
    let err = |e: std::io::Error| CoreError::Io(e.to_string());
    let mounts = crate::snapshot::mountpoints().map_err(err)?;
    let before = crate::snapshot::capture(src, usize::MAX, &mounts).map_err(err)?;
    staged_copy(src, dst).map_err(err)?;
    if crate::snapshot::capture(src, before.len(), &mounts).map_err(err)? != before {
        return Err(CoreError::Io(
            "Source changed during copy; destination retained".into(),
        ));
    }
    // Never use an unrestricted recursive delete after a cross-device copy.
    // Unknown files that show up during removal must survive.
    struct Copied<'a> {
        root: PathBuf,
        expected: std::collections::HashMap<&'a Path, &'a crate::snapshot::Stamp>,
    }
    impl DeleteProgress for Copied<'_> {
        fn before(&mut self, path: &Path) -> Result<(), CoreError> {
            let old = path
                .strip_prefix(&self.root)
                .ok()
                .and_then(|rel| self.expected.get(rel));
            let now = crate::snapshot::stamp(path).map_err(|e| CoreError::Io(e.to_string()))?;
            if !old.is_some_and(|s| {
                s.same_object(&now) && (s.dir || (s.len == now.len && s.modified == now.modified))
            }) {
                return Err(CoreError::UnsafePath(path.to_owned()));
            }
            Ok(())
        }
        fn removed(&mut self) {}
    }
    let mut copied = Copied {
        root: std::path::absolute(src).map_err(err)?,
        expected: before.iter().map(|e| (e.rel.as_path(), &e.stamp)).collect(),
    };
    SystemDeleteProvider
        .delete_observed(src, DeleteMode::Permanent, &mut copied)
        .map(|_| ())
}

pub(crate) fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(std::io::ErrorKind::Unsupported.into());
        }
    }
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(fs::read_link(src)?, dst)
        }
        #[cfg(not(unix))]
        {
            Err(std::io::ErrorKind::Unsupported.into())
        }
    } else if meta.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        // Erst nach dem Befüllen setzen, sonst ändert das Anlegen der Kinder die mtime wieder.
        preserve_mtime(&meta, dst);
        Ok(())
    } else {
        if !meta.is_file() {
            return Err(std::io::ErrorKind::Unsupported.into());
        }
        #[cfg(windows)]
        {
            // CopyFile also preserves alternate data streams.
            use std::os::windows::ffi::OsStrExt;
            let wide = |p: &Path| {
                p.as_os_str()
                    .encode_wide()
                    .chain(Some(0))
                    .collect::<Vec<_>>()
            };
            let (src, dst) = (wide(src), wide(dst));
            if unsafe {
                windows_sys::Win32::Storage::FileSystem::CopyFileW(src.as_ptr(), dst.as_ptr(), 1)
            } == 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        #[cfg(not(windows))]
        {
            let mut input = fs::File::open(src)?;
            let mut output = fs::File::create_new(dst)?;
            if std::io::copy(&mut input, &mut output)? != meta.len() {
                return Err(std::io::Error::other("Source size changed"));
            }
            output.set_permissions(meta.permissions())?;
            output.sync_all()?;
        }
        preserve_mtime(&meta, dst);
        Ok(())
    }
}

/// Übernimmt die Änderungszeit der Quelle (wie `cp -p` / MC-Kopieren). Best effort: ein
/// Fehler hier macht die Kopie nicht ungültig, Ordnervergleiche (`=`) wären nur ungenauer.
fn preserve_mtime(src_meta: &fs::Metadata, dst: &Path) {
    let Ok(mtime) = src_meta.modified() else {
        return;
    };
    if let Ok(f) = open_for_times(dst) {
        let _ = f.set_modified(mtime);
    }
}

/// Öffnet Datei oder Ordner nur, um Zeitstempel zu setzen – auch wenn schreibgeschützt
/// (`fs::copy` übernimmt z. B. Modus 0444 von der Quelle).
fn open_for_times(path: &Path) -> std::io::Result<fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // nötig für Ordner
        fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        // futimens mit expliziten Zeiten verlangt nur Besitz, keinen Schreibzugriff.
        fs::File::open(path).or_else(|_| fs::OpenOptions::new().write(true).open(path))
    }
}

#[cfg(unix)]
fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push(hex_digit(b >> 4));
                out.push(hex_digit(b & 0x0F));
            }
        }
    }
    out
}

#[cfg(unix)]
fn hex_digit(n: u8) -> char {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    HEX[n as usize] as char
}

#[cfg(unix)]
fn format_iso8601_utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    crate::format::format_utc_datetime(secs, 'T')
}

/// Swap the staging file and the selected name without first removing either.
/// Used to check the displaced inode before allowing the staging area to go away.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
pub fn exchange_files(a: &Path, b: &Path) -> std::io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    Ok(renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn cross_device_move_preserves_other_names_and_nested_links() {
        use crate::temp_dir::TempDir;
        use std::os::unix::fs::{symlink, MetadataExt};
        let source = TempDir::new().unwrap();
        let Ok(dest) = TempDir::new_in(Path::new("/dev/shm")) else {
            return;
        };
        let dev = |p: &Path| fs::metadata(p).unwrap().dev();
        if dev(source.path()) == dev(dest.path()) {
            return;
        }
        let album = source.path().join("album");
        let outside = source.path().join("untouched");
        fs::create_dir_all(album.join("nested")).unwrap();
        fs::write(&outside, b"original").unwrap();
        fs::write(album.join("nested/photo"), b"data").unwrap();
        symlink(&outside, album.join("link")).unwrap();
        fs::write(dest.path().join("album"), b"existing").unwrap();
        let moved = move_path_to_dir(&album, dest.path()).unwrap();
        assert_ne!(moved, dest.path().join("album"));
        assert!(!album.exists());
        assert_eq!(fs::read(moved.join("nested/photo")).unwrap(), b"data");
        assert_eq!(fs::read_link(moved.join("link")).unwrap(), outside);
        assert_eq!(fs::read(&outside).unwrap(), b"original");
        assert_eq!(fs::read(dest.path().join("album")).unwrap(), b"existing");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_trash_directory_is_rejected() {
        let d = crate::temp_dir::TempDir::new().unwrap();
        let outside = d.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let link = d.path().join("Trash");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(ensure_trash_dir(&link).is_err());
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }

    #[test]
    fn collision_and_nonempty_undo_preserve_unselected_files() {
        let tmp = crate::temp_dir::TempDir::new().unwrap();
        let root = tmp.path();
        let src = root.join("source");
        let dst = root.join("destination");
        fs::write(&src, "input").unwrap();
        fs::write(&dst, "keep").unwrap();
        assert!(staged_copy(&src, &dst).is_err());
        assert!(rename_planned(&src, &dst).is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"keep");
        let dir = root.join("new-folder");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("added"), b"keep").unwrap();
        assert!(undo_action(ActionKind::Mkdir, &dir, &dir).is_err());
        assert!(dir.join("added").exists());
    }
    #[cfg(unix)]
    #[test]
    fn protected_directories_and_mounts_reject_aliases() {
        assert!(validate_safe_delete_path(Path::new("/usr/")).is_err());
        let d = crate::temp_dir::TempDir::new().unwrap();
        let link = d.path().join("alias");
        std::os::unix::fs::symlink("/", &link).unwrap();
        assert!(validate_safe_delete_path(&link.join("etc")).is_err());
        #[cfg(target_os = "linux")]
        assert!(
            validate_safe_delete_path(Path::new("/proc/sys")).is_err()
                || !crate::snapshot::mountpoints()
                    .unwrap()
                    .contains(&PathBuf::from("/proc/sys"))
        );
    }

    #[test]
    fn safe_delete_blocks_system_roots() {
        assert!(validate_safe_delete_path(Path::new("/")).is_err());
        assert!(validate_safe_delete_path(Path::new("")).is_err());
        assert!(validate_safe_delete_path(Path::new("/tmp/a/../..")).is_err());
        assert!(validate_safe_delete_path(Path::new("/home/someone/..")).is_err());
        if let Some(h) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            assert!(validate_safe_delete_path(Path::new(&h)).is_err());
            let with_slash = format!("{}/", Path::new(&h).display());
            assert!(validate_safe_delete_path(Path::new(&with_slash)).is_err());
        }
        #[cfg(unix)]
        {
            assert!(validate_safe_delete_path(Path::new("/usr")).is_err());
            assert!(validate_safe_delete_path(Path::new("/home")).is_err());
            assert!(validate_safe_delete_path(Path::new("/tmp/foo")).is_ok());
        }
    }

    #[cfg(unix)]
    #[test]
    fn mount_root_resolves_for_temp_dir() {
        use std::os::unix::fs::MetadataExt;
        let tmp = std::env::temp_dir().join("nonexistent-child-for-mount-test");
        if let Ok(m) = fs::metadata(std::env::temp_dir()) {
            let root = find_mount_root_for_path(&tmp, m.dev());
            assert!(root.is_some());
            assert!(std::env::temp_dir().starts_with(root.unwrap()));
        }
    }

    #[test]
    fn copy_preserves_mtime_of_files_dirs_and_readonly_files() {
        use std::time::{Duration, SystemTime};
        let base =
            std::env::temp_dir().join(format!("k-dirsize-copy-mtime-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        let a = src.join("sub").join("a.txt");
        let ro = src.join("sub").join("readonly.txt");
        fs::write(&a, b"hello").unwrap();
        fs::write(&ro, b"read only").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        for p in [&a, &ro] {
            open_for_times(p).unwrap().set_modified(old).unwrap();
        }
        let mut perm = fs::metadata(&ro).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&ro, perm).unwrap();
        open_for_times(&src.join("sub"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let target = base.join("dst");
        fs::create_dir_all(&target).unwrap();

        let copied = copy_path_to_dir(&src, &target).unwrap();
        let mtime = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(
            mtime(&copied.join("sub").join("a.txt")),
            old,
            "file mtime must be preserved"
        );
        assert_eq!(
            fs::read(copied.join("sub").join("a.txt")).unwrap(),
            b"hello"
        );
        let ro_dst = copied.join("sub").join("readonly.txt");
        assert!(fs::metadata(&ro_dst).unwrap().permissions().readonly());
        assert_eq!(
            mtime(&ro_dst),
            old,
            "read-only file mtime must be preserved"
        );
        assert_eq!(
            mtime(&copied.join("sub")),
            old,
            "dir mtime must be preserved"
        );

        for p in [&ro, &ro_dst] {
            let mut perm = fs::metadata(p).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = fs::set_permissions(p, perm);
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn move_and_undo_roundtrip_with_collision_safety() {
        let base = std::env::temp_dir().join(format!("k-dirsize-move-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let dst_dir = base.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let file1 = src_dir.join("model.gguf");
        fs::write(&file1, b"hello llm").unwrap();
        // Kollisionsdatei im Ziel anlegen
        fs::write(dst_dir.join("model.gguf"), b"existing").unwrap();

        let moved_to = move_path_to_dir(&file1, &dst_dir).unwrap();
        assert_eq!(moved_to, dst_dir.join("model (1).gguf"));
        assert!(!file1.exists());
        assert_eq!(fs::read(&moved_to).unwrap(), b"hello llm");

        // Selbst-Verschieben eines Ordners in sich selbst blockieren
        let sub = src_dir.join("nested");
        fs::create_dir_all(&sub).unwrap();
        assert!(move_path_to_dir(&src_dir, &sub).is_err());

        // Rückgängig (Undo)
        undo_action(ActionKind::Move, &file1, &moved_to).unwrap();
        assert!(file1.exists());
        assert!(!moved_to.exists());
        assert_eq!(fs::read(&file1).unwrap(), b"hello llm");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn undo_rename_and_empty_new_folder() {
        use crate::audit::ActionLogEntry;
        let base = std::env::temp_dir().join(format!("k-dirsize-undo2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let old = base.join("a.txt");
        fs::write(&old, b"x").unwrap();
        let new = crate::rename_entry(&old, "b.txt").unwrap();
        let entry = ActionLogEntry::now(ActionKind::Rename, 0, 1, old.clone(), Some(new.clone()));
        assert!(entry.can_undo());
        undo_action(ActionKind::Rename, &old, &new).unwrap();
        assert!(old.exists() && !new.exists());
        assert!(!entry.can_undo(), "already undone");

        let dir = base.join("neu");
        fs::create_dir(&dir).unwrap();
        let entry = ActionLogEntry::now(ActionKind::Mkdir, 0, 1, dir.clone(), None);
        assert!(entry.can_undo());
        assert_eq!(undo_action(ActionKind::Mkdir, &dir, &dir).unwrap(), None);
        assert!(!dir.exists());
        assert!(!entry.can_undo());

        // Never overwrite: renaming back fails if the old name is taken again.
        let new = crate::rename_entry(&old, "c.txt").unwrap();
        fs::write(&old, b"new file with the old name").unwrap();
        assert!(undo_action(ActionKind::Rename, &old, &new).is_err());
        assert_eq!(fs::read(&old).unwrap(), b"new file with the old name");

        let _ = fs::remove_dir_all(&base);
    }
}
