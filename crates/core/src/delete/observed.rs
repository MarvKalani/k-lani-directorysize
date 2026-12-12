//! Post-order removal with a cancellation point before every filesystem change.
use super::{CoreError, DeleteProgress};
use std::io;
use std::path::Path;

pub(super) fn remove(root: &Path, progress: &mut dyn DeleteProgress) -> Result<(), CoreError> {
    let path = std::path::absolute(root).map_err(|e| CoreError::Io(e.to_string()))?;
    let error = |p: &Path, e: io::Error| CoreError::Io(format!("{}: {e}", p.display()));
    progress.before(&path)?;
    let parent_path = path
        .parent()
        .ok_or_else(|| CoreError::UnsafePath(path.clone()))?;
    let parent = platform::Directory::parent(parent_path).map_err(|e| error(parent_path, e))?;
    let mut path = path;
    let mut stack: Vec<platform::Directory> = Vec::new();
    loop {
        progress.before(&path)?;
        let dir = stack.last().unwrap_or(&parent);
        match dir.enter_or_unlink(&path).map_err(|e| error(&path, e))? {
            Some(child) => stack.push(child),
            None => {
                progress.removed();
                path.pop();
            }
        }
        loop {
            let Some(top) = stack.last_mut() else {
                return Ok(());
            };
            match top.next_name().map_err(|e| error(&path, e))? {
                Some(name) => {
                    path.push(name);
                    break;
                }
                None => {
                    progress.before(&path)?;
                    let finished = stack.pop().unwrap();
                    stack
                        .last()
                        .unwrap_or(&parent)
                        .remove_empty(&path, finished)
                        .map_err(|e| error(&path, e))?;
                    progress.removed();
                    path.pop();
                }
            }
        }
    }
}

#[cfg(unix)]
mod platform {
    use rustix::fd::{AsFd, BorrowedFd, OwnedFd};
    use rustix::fs::{open, openat, statat, unlinkat, AtFlags, Dir, FileType, Mode, OFlags};
    use std::{ffi::OsString, io, os::unix::ffi::OsStringExt, path::Path};
    pub(super) enum Directory {
        Parent(OwnedFd),
        Reading(Dir),
    }
    impl Directory {
        pub fn parent(path: &Path) -> io::Result<Self> {
            let flags = OFlags::DIRECTORY | OFlags::CLOEXEC;
            // Deleting a child needs search and write permission, not a listing of its parent.
            #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
            let flags = flags | OFlags::PATH;
            Ok(Self::Parent(open(path, flags, Mode::empty())?))
        }
        fn fd(&self) -> io::Result<BorrowedFd<'_>> {
            match self {
                Self::Parent(fd) => Ok(fd.as_fd()),
                Self::Reading(dir) => Ok(dir.fd()?),
            }
        }
        pub fn enter_or_unlink(&self, path: &Path) -> io::Result<Option<Self>> {
            let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            let fd = self.fd()?;
            if FileType::from_raw_mode(statat(fd, name, AtFlags::SYMLINK_NOFOLLOW)?.st_mode)
                == FileType::Directory
            {
                let child = openat(
                    fd,
                    name,
                    OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )?;
                if rustix::fs::fstat(child.as_fd())?.st_dev != rustix::fs::fstat(fd)?.st_dev {
                    return Err(io::Error::other("Refusing to cross a filesystem boundary"));
                }
                return Ok(Some(Self::Reading(Dir::new(child)?)));
            }
            unlinkat(fd, name, AtFlags::empty())?;
            Ok(None)
        }
        pub fn next_name(&mut self) -> io::Result<Option<OsString>> {
            let Self::Reading(dir) = self else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            while let Some(e) = dir.read() {
                let e = e?;
                let bytes = e.file_name().to_bytes();
                if bytes != b"." && bytes != b".." {
                    return Ok(Some(OsString::from_vec(bytes.to_vec())));
                }
            }
            Ok(None)
        }
        pub fn remove_empty(&self, path: &Path, finished: Self) -> io::Result<()> {
            let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            let fd = self.fd()?;
            let old = rustix::fs::fstat(finished.fd()?)?;
            let now = statat(fd, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if (old.st_dev, old.st_ino) != (now.st_dev, now.st_ino) {
                return Err(io::Error::other("Directory changed"));
            }
            Ok(unlinkat(fd, name, AtFlags::REMOVEDIR)?)
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::{
        ffi::OsString,
        fs, io,
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
    };
    pub(super) struct Directory {
        base: std::path::PathBuf,
        _guard: fs::File,
        entries: Option<fs::ReadDir>,
    }
    impl Directory {
        fn lock(path: &Path) -> io::Result<fs::File> {
            // Open a directory itself, without following a junction. Denying delete
            // sharing pins the path during enumeration, including while paused.
            fs::OpenOptions::new()
                .access_mode(0x80)
                .share_mode(1 | 2)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(path)
        }
        pub fn parent(path: &Path) -> io::Result<Self> {
            let base = fs::canonicalize(path)?;
            let guard = Self::lock(&base)?;
            Ok(Self {
                base,
                _guard: guard,
                entries: None,
            })
        }
        pub fn enter_or_unlink(&self, path: &Path) -> io::Result<Option<Self>> {
            let base = self
                .base
                .join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
            let path = base.as_path();
            let attrs = fs::symlink_metadata(path)?.file_attributes();
            if attrs & 0x10 != 0 {
                if attrs & 0x400 != 0 {
                    fs::remove_dir(path)?;
                    return Ok(None);
                }
                let guard = Self::lock(path)?;
                if guard.metadata()?.file_attributes() & 0x400 != 0 {
                    return Err(io::Error::other("Directory changed"));
                }
                return Ok(Some(Self {
                    _guard: guard,
                    entries: Some(fs::read_dir(path)?),
                    base,
                }));
            }
            fs::remove_file(path)?;
            Ok(None)
        }
        pub fn next_name(&mut self) -> io::Result<Option<OsString>> {
            self.entries
                .as_mut()
                .unwrap()
                .next()
                .transpose()
                .map(|e| e.map(|e| e.file_name()))
        }
        pub fn remove_empty(&self, path: &Path, finished: Self) -> io::Result<()> {
            let base = self
                .base
                .join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
            drop(finished);
            fs::remove_dir(base)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DeleteMode, DeleteProvider, SystemDeleteProvider};
    use std::fs;
    use std::path::PathBuf;

    #[derive(Default)]
    struct Watch {
        next: PathBuf,
        removed: Vec<PathBuf>,
        limit: Option<usize>,
    }
    impl DeleteProgress for Watch {
        fn before(&mut self, path: &Path) -> Result<(), CoreError> {
            if self.limit == Some(self.removed.len()) {
                return Err(CoreError::Io("stop".into()));
            }
            self.next = path.into();
            Ok(())
        }
        fn removed(&mut self) {
            assert!(!self.next.exists());
            self.removed.push(self.next.clone());
        }
    }
    #[test]
    fn stopped_folder_can_be_resumed_without_counting_untouched_entries() {
        let d = crate::temp_dir::TempDir::new().unwrap();
        let target = d.path().join("target");
        let sub = target.join("sub");
        fs::create_dir_all(&sub).unwrap();
        for n in 0..15 {
            fs::write(sub.join(n.to_string()), b"test").unwrap();
        }
        let mut watch = Watch {
            limit: Some(4),
            ..Default::default()
        };
        assert!(SystemDeleteProvider
            .delete_observed(&target, DeleteMode::Permanent, &mut watch)
            .is_err());
        assert_eq!(watch.removed.len(), 4);
        assert_eq!(fs::read_dir(&sub).unwrap().count(), 11);
        watch.limit = None;
        SystemDeleteProvider
            .delete_observed(&target, DeleteMode::Permanent, &mut watch)
            .unwrap();
        assert_eq!(watch.removed.len(), 17);
        assert!(!target.exists());
    }
    #[cfg(unix)]
    #[test]
    fn links_to_external_directories_are_unlinked_without_following_them() {
        let d = crate::temp_dir::TempDir::new().unwrap();
        let target = d.path().join("target");
        let keep = d.path().join("outside");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&keep).unwrap();
        fs::write(keep.join("keep"), b"keep").unwrap();
        std::os::unix::fs::symlink(&keep, target.join("link")).unwrap();
        let mut watch = Watch::default();
        SystemDeleteProvider
            .delete_observed(&target, DeleteMode::Permanent, &mut watch)
            .unwrap();
        assert_eq!(watch.removed.len(), 2);
        assert_eq!(fs::read(keep.join("keep")).unwrap(), b"keep");
    }
}
