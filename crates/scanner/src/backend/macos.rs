//! macOS-Backend: `open` + `readdir` + `fstatat` relativ zum offenen Ordner, ohne `std::fs`.
//!
//! Unterordner werden schon beim Lesen weitergereicht (`scan_dir_eager`): Auf dem Mac wartet der
//! Scan fast nur auf die SSD, und mehr gleichzeitige Anfragen machen ihn schneller.
//! `getattrlistbulk` war auf APFS gemessen langsamer als `readdir` + `fstatat` und wird deshalb
//! nicht verwendet.

use crate::backend::portable::is_startup_volumes_directory;
use crate::backend::{BatchEntry, DirBatch, FsBackend, RootMeta, SubdirSink, WorkerScanner};
use std::ffi::{CStr, CString, OsStr};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub struct MacosPosixBackend;

impl FsBackend for MacosPosixBackend {
    fn name(&self) -> &'static str {
        "macos-posix"
    }

    fn stat_root(&self, path: &Path) -> Result<RootMeta, String> {
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| format!("Pfad enthält NUL-Byte: {}", path.display()))?;
        let mut st = MaybeUninit::<libc::stat>::zeroed();
        let rc = unsafe { libc::lstat(c_path.as_ptr(), st.as_mut_ptr()) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            return Err(format!(
                "Root-Zugriff fehlgeschlagen ({}): {err}",
                path.display()
            ));
        }
        let st = unsafe { st.assume_init() };
        if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
            return Err(format!("Pfad ist kein Verzeichnis: {}", path.display()));
        }
        Ok(RootMeta {
            allocated_size: (st.st_blocks as u64).saturating_mul(512),
            mtime_secs: st.st_mtime,
            dev: st.st_dev as u64,
        })
    }

    fn new_worker(&self) -> Box<dyn WorkerScanner> {
        Box::new(MacosPosixWorker)
    }
}

struct MacosPosixWorker;

impl WorkerScanner for MacosPosixWorker {
    fn scan_dir(
        &mut self,
        dir_path: &Path,
        root_dev: Option<u64>,
        skip_pseudo_fs: bool,
        out: &mut DirBatch,
    ) {
        let mut no_sink = |_: &[u8]| crate::backend::NO_SLOT;
        self.scan_dir_eager(dir_path, root_dev, skip_pseudo_fs, out, &mut no_sink);
    }

    fn scan_dir_eager(
        &mut self,
        dir_path: &Path,
        root_dev: Option<u64>,
        _skip_pseudo_fs: bool,
        out: &mut DirBatch,
        sink: &mut SubdirSink<'_>,
    ) {
        out.clear();
        let Ok(c_path) = CString::new(dir_path.as_os_str().as_bytes()) else {
            out.record_error(dir_path.to_path_buf(), "NUL im Pfad".into());
            return;
        };
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let err = std::io::Error::last_os_error();
            out.record_error(dir_path.to_path_buf(), err.to_string());
            return;
        }
        // `closedir` schließt auch `fd`.
        let dir = unsafe { libc::fdopendir(fd) };
        if dir.is_null() {
            let err = std::io::Error::last_os_error();
            unsafe { libc::close(fd) };
            out.record_error(dir_path.to_path_buf(), err.to_string());
            return;
        }
        // Nur einmal pro Ordner prüfen statt pro Eintrag.
        let in_startup_volumes = is_startup_volumes_directory(dir_path);
        let mut st = MaybeUninit::<libc::stat>::zeroed();

        loop {
            let ent = unsafe { libc::readdir(dir) };
            if ent.is_null() {
                break;
            }
            let name_c = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            let name = name_c.to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            if in_startup_volumes && name == b"Data" {
                // Der Startvolume-Namensraum zeigt das Data-Volume schon über Firmlinks;
                // beide Pfade können dieselbe Geräte-ID melden.
                continue;
            }
            let rc = unsafe {
                libc::fstatat(
                    fd,
                    name_c.as_ptr(),
                    st.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if rc != 0 {
                let err = std::io::Error::last_os_error();
                out.record_error(dir_path.join(OsStr::from_bytes(name)), err.to_string());
                continue;
            }
            let st = unsafe { st.assume_init_ref() };
            let dev = st.st_dev as u64;
            if let Some(rdev) = root_dev {
                if dev != rdev {
                    continue;
                }
            }
            let kind = st.st_mode & libc::S_IFMT;
            let is_dir = kind == libc::S_IFDIR;
            out.push(
                name,
                BatchEntry {
                    name_offset: 0,
                    name_len: 0,
                    is_dir,
                    is_symlink: kind == libc::S_IFLNK,
                    has_error: false,
                    logical_size: if is_dir { 0 } else { st.st_size as u64 },
                    allocated_size: (st.st_blocks as u64).saturating_mul(512),
                    mtime_secs: st.st_mtime,
                    dev,
                    ino: st.st_ino,
                    nlink: st.st_nlink as u64,
                },
            );
            if is_dir {
                out.set_last_dir_slot(sink(name));
            }
        }
        unsafe { libc::closedir(dir) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::portable::PortableStdBackend;

    /// Liefert dieselben Einträge wie das `std::fs`-Backend.
    #[test]
    fn matches_portable_backend() {
        let base = std::env::temp_dir().join(format!("dirsize-macos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.txt"), vec![7u8; 5000]).unwrap();
        std::fs::write(base.join("sub/b.bin"), vec![1u8; 10]).unwrap();
        std::os::unix::fs::symlink("a.txt", base.join("link")).unwrap();

        let collect = |backend: &dyn FsBackend| {
            let mut w = backend.new_worker();
            let mut batch = DirBatch::default();
            w.scan_dir(&base, None, true, &mut batch);
            let mut v: Vec<_> = batch
                .entries
                .iter()
                .map(|e| {
                    (
                        batch.entry_name(e).to_vec(),
                        e.is_dir,
                        e.is_symlink,
                        e.logical_size,
                        e.allocated_size,
                        e.ino,
                    )
                })
                .collect();
            v.sort();
            v
        };
        let ours = collect(&MacosPosixBackend);
        assert_eq!(ours.len(), 3);
        assert_eq!(ours, collect(&PortableStdBackend));
        assert_eq!(
            MacosPosixBackend.stat_root(&base).unwrap().dev,
            PortableStdBackend.stat_root(&base).unwrap().dev
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
