use crate::backend::{
    is_linux_pseudo_fs, BatchEntry, DirBatch, FsBackend, RootMeta, WorkerScanner,
};
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// Plattformunabhängiges `std::fs`-Backend (Fallback für Windows, macOS, Android/iOS & Vergleich).
pub struct PortableStdBackend;

impl FsBackend for PortableStdBackend {
    fn name(&self) -> &'static str {
        "portable-std"
    }

    fn stat_root(&self, path: &Path) -> Result<RootMeta, String> {
        let meta = fs::symlink_metadata(path)
            .map_err(|e| format!("Root-Zugriff fehlgeschlagen ({}): {e}", path.display()))?;
        if !meta.is_dir() {
            return Err(format!("Pfad ist kein Verzeichnis: {}", path.display()));
        }
        let (allocated, dev) = meta_alloc_and_dev(&meta);
        let mtime_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Ok(RootMeta {
            allocated_size: allocated,
            mtime_secs,
            dev,
        })
    }

    fn new_worker(&self) -> Box<dyn WorkerScanner> {
        Box::new(PortableWorker)
    }
}

struct PortableWorker;

impl WorkerScanner for PortableWorker {
    fn scan_dir(
        &mut self,
        dir_path: &Path,
        root_dev: Option<u64>,
        skip_pseudo_fs: bool,
        out: &mut DirBatch,
    ) {
        out.clear();
        if skip_pseudo_fs && is_linux_pseudo_fs(dir_path) {
            return;
        }
        let rd = match fs::read_dir(dir_path) {
            Ok(rd) => rd,
            Err(e) => {
                out.record_error(dir_path.to_path_buf(), e.to_string());
                return;
            }
        };

        for item in rd {
            let entry = match item {
                Ok(e) => e,
                Err(e) => {
                    out.record_error(dir_path.to_path_buf(), e.to_string());
                    continue;
                }
            };
            let file_name = entry.file_name();
            #[cfg(target_os = "macos")]
            if file_name == "Data" && is_startup_volumes_directory(dir_path) {
                // The startup namespace already exposes the Data volume through firmlinks.
                // Both paths can report the same device ID, so the mount check cannot help.
                // A scan started directly at the Data volume still traverses it normally.
                continue;
            }
            let name_bytes = os_str_bytes(&file_name);
            let child_path = entry.path();

            if skip_pseudo_fs && is_linux_pseudo_fs(&child_path) {
                continue;
            }

            // `DirEntry::metadata` does not follow symlinks; on Windows it comes straight from
            // the directory listing (no extra open per file), on Unix it is an `fstatat`.
            match entry.metadata() {
                Ok(meta) => {
                    let (allocated, dev) = meta_alloc_and_dev(&meta);
                    let ft = meta.file_type();
                    let is_dir = ft.is_dir();
                    let is_symlink = ft.is_symlink();

                    // Mountpoint-Grenze respektieren (-x)
                    if let Some(rdev) = root_dev {
                        if dev != rdev {
                            continue;
                        }
                    }

                    let (ino, nlink) = meta_ino_and_nlink(&meta);
                    let mtime_secs = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);

                    out.push(
                        &name_bytes,
                        BatchEntry {
                            name_offset: 0,
                            name_len: 0,
                            is_dir,
                            is_symlink,
                            has_error: false,
                            logical_size: if is_dir { 0 } else { meta.len() },
                            allocated_size: allocated,
                            mtime_secs,
                            dev,
                            ino,
                            nlink,
                        },
                    );
                }
                Err(e) => {
                    out.record_error(child_path, e.to_string());
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn is_startup_volumes_directory(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let startup_volumes = Path::new("/System/Volumes");
    if path == startup_volumes {
        return true;
    }

    // Also recognize aliases and case variants on a case-insensitive volume.
    let identity = |path: &Path| fs::metadata(path).map(|meta| (meta.dev(), meta.ino()));
    match (identity(path), identity(startup_volumes)) {
        (Ok(current), Ok(startup)) => current == startup,
        _ => false,
    }
}

#[cfg(unix)]
fn meta_alloc_and_dev(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.blocks().saturating_mul(512), meta.dev())
}

#[cfg(not(unix))]
fn meta_alloc_and_dev(meta: &fs::Metadata) -> (u64, u64) {
    let alloc = if meta.is_dir() { 0 } else { meta.len() };
    (alloc, 0)
}

#[cfg(unix)]
fn meta_ino_and_nlink(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.ino(), meta.nlink())
}

#[cfg(not(unix))]
fn meta_ino_and_nlink(_meta: &fs::Metadata) -> (u64, u64) {
    (0, 1)
}

#[cfg(unix)]
fn os_str_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn os_str_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    s.to_string_lossy().as_bytes().to_vec()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn skips_nested_startup_data_mount_but_can_scan_it_directly() {
        let volumes = Path::new("/System/Volumes");
        let data = volumes.join("Data");
        if !data.is_dir() {
            return;
        }
        let backend = PortableStdBackend;
        let mut worker = backend.new_worker();
        let mut batch = DirBatch::default();
        let dev = backend.stat_root(volumes).unwrap().dev;

        assert!(is_startup_volumes_directory(volumes));
        if Path::new("/system/volumes").is_dir() {
            assert!(is_startup_volumes_directory(Path::new("/system/volumes")));
        }

        for root_dev in [Some(dev), None] {
            worker.scan_dir(volumes, root_dev, true, &mut batch);
            assert!(!batch
                .entries
                .iter()
                .any(|entry| batch.entry_name(entry) == b"Data"));
        }

        worker.scan_dir(&data, None, true, &mut batch);
        assert!(batch
            .entries
            .iter()
            .any(|entry| batch.entry_name(entry) == b"Users"));
    }
}
