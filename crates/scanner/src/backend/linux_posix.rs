use crate::backend::{
    is_linux_pseudo_fs, BatchEntry, DirBatch, FsBackend, RootMeta, WorkerScanner,
};
use std::ffi::CString;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub const DIRENT_BUF_SIZE: usize = 128 * 1024;
pub const STATX_MASK: u32 = libc::STATX_TYPE
    | libc::STATX_MODE
    | libc::STATX_NLINK
    | libc::STATX_INO
    | libc::STATX_SIZE
    | libc::STATX_BLOCKS
    | libc::STATX_MTIME;
pub const STATX_FLAGS: libc::c_int = libc::AT_SYMLINK_NOFOLLOW | libc::AT_STATX_DONT_SYNC;

#[inline]
pub const fn pack_dev(major: u32, minor: u32) -> u64 {
    ((major as u64) << 32) | (minor as u64)
}

pub fn statx_root(path: &Path) -> Result<RootMeta, String> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| format!("Pfad enthält NUL-Byte: {}", path.display()))?;
    let mut stx = MaybeUninit::<libc::statx>::zeroed();
    let rc = unsafe {
        libc::statx(
            libc::AT_FDCWD,
            c_path.as_ptr(),
            STATX_FLAGS,
            STATX_MASK,
            stx.as_mut_ptr(),
        )
    };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        return Err(format!(
            "statx fehlgeschlagen für {}: {err}",
            path.display()
        ));
    }
    let stx = unsafe { stx.assume_init() };
    let file_type = (stx.stx_mode as libc::mode_t) & libc::S_IFMT;
    if file_type != libc::S_IFDIR {
        return Err(format!("Pfad ist kein Verzeichnis: {}", path.display()));
    }
    Ok(RootMeta {
        allocated_size: stx.stx_blocks.saturating_mul(512),
        mtime_secs: stx.stx_mtime.tv_sec,
        dev: pack_dev(stx.stx_dev_major, stx.stx_dev_minor),
    })
}

/// Öffnet ein Verzeichnis sicher ohne Symlink-Verfolgung.
pub fn open_dir_fd(path: &Path) -> Result<libc::c_int, std::io::Error> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL im Pfad"))?;
    let fd = unsafe {
        libc::openat(
            libc::AT_FDCWD,
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(fd)
    }
}

/// Konvertiert ein erfolgreiches `libc::statx`-Ergebnis in einen `BatchEntry`.
#[inline]
pub fn push_statx_entry(name: &[u8], stx: &libc::statx, root_dev: Option<u64>, out: &mut DirBatch) {
    let dev = pack_dev(stx.stx_dev_major, stx.stx_dev_minor);
    if let Some(rdev) = root_dev {
        if dev != rdev {
            return;
        }
    }
    let mode_type = (stx.stx_mode as libc::mode_t) & libc::S_IFMT;
    let is_dir = mode_type == libc::S_IFDIR;
    let is_symlink = mode_type == libc::S_IFLNK;

    out.push(
        name,
        BatchEntry {
            name_offset: 0,
            name_len: 0,
            is_dir,
            is_symlink,
            has_error: false,
            logical_size: if is_dir { 0 } else { stx.stx_size },
            allocated_size: stx.stx_blocks.saturating_mul(512),
            mtime_secs: stx.stx_mtime.tv_sec,
            dev,
            ino: stx.stx_ino,
            nlink: stx.stx_nlink as u64,
        },
    );
}

/// Prüft, ob ein Top-Level-Eintrag unter `/` ein Linux-Pseudo-FS ist.
#[inline]
pub fn is_root_pseudo_child(dir_path: &Path, name: &[u8]) -> bool {
    dir_path == Path::new("/") && matches!(name, b"proc" | b"sys" | b"dev" | b"run")
}

/// Schnelles Linux-Backend: `openat` + `getdents64` (128 KiB) + `statx` direkt über `dirfd`.
/// Zero `PathBuf`-Allokationen pro Datei.
pub struct LinuxPosixBackend;

impl FsBackend for LinuxPosixBackend {
    fn name(&self) -> &'static str {
        "linux-posix-statx"
    }

    fn stat_root(&self, path: &Path) -> Result<RootMeta, String> {
        statx_root(path)
    }

    fn new_worker(&self) -> Box<dyn WorkerScanner> {
        Box::new(LinuxPosixWorker {
            dirent_buf: vec![0u8; DIRENT_BUF_SIZE],
        })
    }
}

struct LinuxPosixWorker {
    dirent_buf: Vec<u8>,
}

impl WorkerScanner for LinuxPosixWorker {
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
        let dirfd = match open_dir_fd(dir_path) {
            Ok(fd) => fd,
            Err(e) => {
                out.record_error(dir_path.to_path_buf(), e.to_string());
                return;
            }
        };

        let mut stx = MaybeUninit::<libc::statx>::zeroed();

        loop {
            let nread = unsafe {
                libc::syscall(
                    libc::SYS_getdents64,
                    dirfd,
                    self.dirent_buf.as_mut_ptr(),
                    self.dirent_buf.len(),
                )
            };
            if nread < 0 {
                let err = std::io::Error::last_os_error();
                out.record_error(dir_path.to_path_buf(), err.to_string());
                break;
            }
            if nread == 0 {
                break;
            }

            let limit = nread as usize;
            let mut pos = 0usize;
            while pos + 19 <= limit {
                let reclen =
                    u16::from_ne_bytes([self.dirent_buf[pos + 16], self.dirent_buf[pos + 17]])
                        as usize;
                if reclen < 19 || pos + reclen > limit {
                    break;
                }
                let name_start = pos + 19;
                let max_end = pos + reclen;
                let mut name_end = name_start;
                while name_end < max_end && self.dirent_buf[name_end] != 0 {
                    name_end += 1;
                }
                let name = &self.dirent_buf[name_start..name_end];
                pos += reclen;

                if name.is_empty() || name == b"." || name == b".." {
                    continue;
                }
                if skip_pseudo_fs && is_root_pseudo_child(dir_path, name) {
                    continue;
                }

                // Direkter statx-Syscall auf den NUL-terminierten Namen im getdents64-Puffer (Zero-Copy!)
                let name_ptr =
                    unsafe { self.dirent_buf.as_ptr().add(name_start) as *const libc::c_char };
                let rc = unsafe {
                    libc::statx(dirfd, name_ptr, STATX_FLAGS, STATX_MASK, stx.as_mut_ptr())
                };
                if rc == 0 {
                    let stx_ref = unsafe { stx.assume_init_ref() };
                    push_statx_entry(name, stx_ref, root_dev, out);
                } else {
                    let err = std::io::Error::last_os_error();
                    out.record_error(
                        dir_path.join(std::ffi::OsStr::from_bytes(name)),
                        err.to_string(),
                    );
                }
            }
        }

        unsafe {
            libc::close(dirfd);
        }
    }
}
