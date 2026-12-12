//! Require a real filesystem clone. Never substitute a shared, writable inode.
use super::{compare, hardlinks, CheckedFile, Match};
use std::fs::File;
use std::io;
use std::path::Path;

pub(super) fn stage(
    source: &CheckedFile,
    target: &Path,
    staged: &Path,
    checkpoint: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    checkpoint()?;
    let dst = clone(&source.file, staged, checkpoint).map_err(|e| io::Error::new(e.kind(),
        format!("Copy-on-Write fehlgeschlagen, kein Hardlink erstellt / Clone failed, no hard link created: {e}")))?;
    let meta = std::fs::symlink_metadata(target)?;
    dst.set_permissions(meta.permissions())?;
    dst.set_modified(meta.modified()?)?;
    dst.sync_all()?;
    drop(dst);
    let Match::Equal(old, new) = compare(target, staged, checkpoint)? else {
        return Err(hardlinks::changed());
    };
    if new.identity == source.identity || dirsize_core::snapshot::file_info(staged)?.links != 1 {
        return Err(hardlinks::changed());
    }
    hardlinks::compatible(target, &old.file, staged, &new.file)
}

#[cfg(target_os = "linux")]
fn clone(src: &File, path: &Path, _: &mut impl FnMut() -> io::Result<()>) -> io::Result<File> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    let dst = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    if unsafe { libc::ioctl(dst.as_raw_fd(), libc::FICLONE, src.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(dst)
}

#[cfg(target_os = "macos")]
fn clone(src: &File, path: &Path, _: &mut impl FnMut() -> io::Result<()>) -> io::Result<File> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    if unsafe { libc::fclonefileat(src.as_raw_fd(), libc::AT_FDCWD, name.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(CheckedFile::open(path)?.file)
}

#[cfg(windows)]
fn clone(
    src: &File,
    path: &Path,
    checkpoint: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<File> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceW, GetVolumePathNameW};
    use windows_sys::Win32::System::{
        Ioctl::{DUPLICATE_EXTENTS_DATA, FSCTL_DUPLICATE_EXTENTS_TO_FILE},
        IO::DeviceIoControl,
    };
    let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut root = vec![0u16; 32768];
    let (mut sectors, mut bytes, mut free, mut total) = (0, 0, 0, 0);
    if unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0
        || unsafe {
            GetDiskFreeSpaceW(
                root.as_ptr(),
                &mut sectors,
                &mut bytes,
                &mut free,
                &mut total,
            )
        } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let cluster = u64::from(sectors) * u64::from(bytes);
    let len = src.metadata()?.len();
    if !cluster.is_power_of_two() || cluster > (1 << 30) || len < cluster {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut dst = File::create_new(path)?;
    dst.set_len(len)?;
    let aligned = len - len % cluster;
    let mut pos = 0;
    while pos < aligned {
        checkpoint()?;
        let n = (aligned - pos).min(1 << 30);
        let req = DUPLICATE_EXTENTS_DATA {
            FileHandle: src.as_raw_handle(),
            SourceFileOffset: pos as i64,
            TargetFileOffset: pos as i64,
            ByteCount: n as i64,
        };
        let mut done = 0;
        if unsafe {
            DeviceIoControl(
                dst.as_raw_handle(),
                FSCTL_DUPLICATE_EXTENTS_TO_FILE,
                std::ptr::from_ref(&req).cast(),
                std::mem::size_of_val(&req) as u32,
                std::ptr::null_mut(),
                0,
                &mut done,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        pos += n;
    }
    if aligned != len {
        let mut reader = src.try_clone()?;
        reader.seek(SeekFrom::Start(aligned))?;
        dst.seek(SeekFrom::Start(aligned))?;
        io::copy(&mut reader.take(len - aligned), &mut dst)?;
    }
    Ok(dst)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn clone(_: &File, _: &Path, _: &mut impl FnMut() -> io::Result<()>) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}
