//! Local metadata used to verify a filesystem selection before mutation.
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct Stamp {
    pub volume: u64,
    object: u128,
    pub modified: SystemTime,
    change: i128,
    pub len: u64,
    allocated: u64,
    links: u64,
    pub dir: bool,
    pub link: bool,
}

impl Stamp {
    pub(crate) fn undo_key(&self) -> String {
        let modified = self
            .modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!(
            "{}:{}:{}:{}:{}",
            self.volume, self.object, modified, self.len, self.change
        )
    }

    /// Opaque lookup key for local reference records. Link creation and writes
    /// both change ctime, so the change counter cannot identify the shared file.
    pub fn link_key(&self) -> String {
        let digest = crate::update::sha512(
            &[
                self.volume.to_le_bytes().as_slice(),
                self.object.to_le_bytes().as_slice(),
            ]
            .concat(),
        );
        format!(
            "{:032x}",
            u128::from_be_bytes(digest[..16].try_into().unwrap())
        )
    }

    /// Includes the metadata change time. A later chmod invalidates the grant.
    pub fn permission_key(&self) -> String {
        let hash = crate::update::sha512(self.undo_key().as_bytes());
        format!(
            "ro1-{:032x}",
            u128::from_be_bytes(hash[..16].try_into().unwrap())
        )
    }

    pub fn same_object(&self, other: &Self) -> bool {
        (self.volume, self.object, self.dir, self.link)
            == (other.volume, other.object, other.dir, other.link)
    }
}

/// Feed distinct selected paths once. Charge shared storage to the final name
/// only when all names on the volume have matching metadata in the selection.
#[derive(Default)]
pub struct Reclaimable<'a>(std::collections::HashMap<&'a Stamp, u64>);

impl<'a> Reclaimable<'a> {
    pub fn add(&mut self, stamp: &'a Stamp) -> u64 {
        if stamp.dir || stamp.links == 1 {
            return stamp.allocated;
        }
        let count = self.0.entry(stamp).or_default();
        *count += 1;
        if *count == stamp.links {
            stamp.allocated
        } else {
            0
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub stamp: Stamp,
    pub links: u64,
    pub allocated: u64,
}

pub fn stamp(path: &Path) -> io::Result<Stamp> {
    Ok(file_info(path)?.stamp)
}

#[cfg(unix)]
pub fn file_info(path: &Path) -> io::Result<FileInfo> {
    unix_info(fs::symlink_metadata(path)?)
}

#[cfg(unix)]
fn unix_info(m: fs::Metadata) -> io::Result<FileInfo> {
    use std::os::unix::fs::MetadataExt;
    Ok(FileInfo {
        links: m.nlink(),
        allocated: m.blocks().saturating_mul(512),
        stamp: Stamp {
            volume: m.dev(),
            object: m.ino().into(),
            modified: m.modified()?,
            change: i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec()),
            len: m.len(),
            allocated: m.blocks().saturating_mul(512),
            links: m.nlink(),
            dir: m.is_dir(),
            link: m.is_symlink(),
        },
    })
}

#[cfg(windows)]
pub fn file_info(path: &Path) -> io::Result<FileInfo> {
    windows_info(&open_attributes(path)?)
}

#[cfg(windows)]
fn open_attributes(path: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::*;
    fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(windows)]
fn windows_info(f: &fs::File) -> io::Result<FileInfo> {
    use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let handle = f.as_raw_handle();
    let m = f.metadata()?;
    macro_rules! info {
        ($class:ident,$ty:ty) => {{
            let mut v = std::mem::MaybeUninit::<$ty>::uninit();
            if unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    $class,
                    v.as_mut_ptr().cast(),
                    std::mem::size_of::<$ty>() as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            unsafe { v.assume_init() }
        }};
    }
    let id = info!(FileIdInfo, FILE_ID_INFO);
    let size = info!(FileStandardInfo, FILE_STANDARD_INFO);
    let basic = info!(FileBasicInfo, FILE_BASIC_INFO);
    let link = m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    Ok(FileInfo {
        links: u64::from(size.NumberOfLinks),
        allocated: size.AllocationSize.max(0) as u64,
        stamp: Stamp {
            volume: id.VolumeSerialNumber,
            object: u128::from_le_bytes(id.FileId.Identifier),
            modified: m.modified()?,
            change: basic.ChangeTime.into(),
            len: m.len(),
            allocated: size.AllocationSize.max(0) as u64,
            links: u64::from(size.NumberOfLinks),
            dir: m.is_dir() && !link,
            link,
        },
    })
}

#[cfg(not(any(unix, windows)))]
pub fn file_info(_: &Path) -> io::Result<FileInfo> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Keep the original file open across one unlink/rename. A subsequent alias
/// must match the exact post-operation metadata, including the new change time.
pub struct HeldLink(fs::File);

impl HeldLink {
    fn stamp(&self) -> io::Result<Stamp> {
        #[cfg(unix)]
        return Ok(unix_info(self.0.metadata()?)?.stamp);
        #[cfg(windows)]
        return Ok(windows_info(&self.0)?.stamp);
        #[cfg(not(any(unix, windows)))]
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn pin(path: &Path, before: &Stamp) -> io::Result<Option<Self>> {
        if before.dir || before.link || before.links <= 1 {
            return Ok(None);
        }
        #[cfg(unix)]
        let file = {
            use rustix::fs::{open, Mode, OFlags};
            #[cfg(target_os = "linux")]
            let flags = OFlags::PATH;
            #[cfg(not(target_os = "linux"))]
            let flags = OFlags::RDONLY | OFlags::NONBLOCK;
            fs::File::from(open(
                path,
                flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?)
        };
        #[cfg(windows)]
        let file = open_attributes(path)?;
        #[cfg(not(any(unix, windows)))]
        let file = fs::File::open(path)?;
        let held = Self(file);
        if &held.stamp()? != before {
            return Err(io::Error::other("changed since preview"));
        }
        Ok(Some(held))
    }

    pub fn after(self, before: &Stamp, unlinked: bool) -> Option<Stamp> {
        let now = self.stamp().ok()?;
        let mut expected = before.clone();
        expected.links = expected.links.checked_sub(u64::from(unlinked))?;
        expected.change = now.change;
        (now == expected).then_some(now)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub rel: PathBuf,
    pub stamp: Stamp,
    pub parent: Option<usize>,
    pub end: usize, // exclusive pre-order subtree boundary
}

pub fn capture(root: &Path, budget: usize, mounts: &[PathBuf]) -> io::Result<Vec<Entry>> {
    capture_bounded(
        root,
        Limits {
            entries: budget,
            bytes: usize::MAX,
        },
        mounts,
    )
}

struct Limits {
    entries: usize,
    bytes: usize,
}
fn out_of_memory() -> io::Error {
    io::Error::new(
        io::ErrorKind::OutOfMemory,
        "insufficient memory for full cleanup manifest",
    )
}
fn cost(path: &PathBuf) -> usize {
    // Account for vector spare capacity and the plan's selection bitsets.
    2 * std::mem::size_of::<Entry>() + path.capacity() + 16
}
pub fn storage_bytes(entries: &[Entry]) -> usize {
    entries.iter().map(|e| cost(&e.rel)).sum()
}
pub fn capture_for_plan(root: &Path, bytes: usize, mounts: &[PathBuf]) -> io::Result<Vec<Entry>> {
    capture_bounded(
        root,
        Limits {
            entries: usize::MAX,
            bytes,
        },
        mounts,
    )
}
fn capture_bounded(root: &Path, mut limits: Limits, mounts: &[PathBuf]) -> io::Result<Vec<Entry>> {
    if mounts.iter().any(|m| m.starts_with(root)) {
        return Err(io::Error::other("mounted subtree"));
    }
    let mut entries = Vec::new();
    walk(
        root,
        PathBuf::new(),
        None,
        None,
        0,
        &mut limits,
        &mut entries,
    )?;
    Ok(entries)
}

fn walk(
    root: &Path,
    rel: PathBuf,
    parent: Option<usize>,
    volume: Option<u64>,
    depth: usize,
    limits: &mut Limits,
    out: &mut Vec<Entry>,
) -> io::Result<()> {
    if out.len() >= limits.entries || depth > 256 {
        return Err(io::Error::other("plan capacity exceeded"));
    }
    let path = if rel.as_os_str().is_empty() {
        root.to_owned()
    } else {
        root.join(&rel)
    };
    let meta = stamp(&path)?;
    if volume.is_some_and(|v| meta.volume != v) {
        return Err(io::Error::other("mounted subtree"));
    }
    let (dir, dev) = (meta.dir, meta.volume);
    limits.bytes = limits
        .bytes
        .checked_sub(cost(&rel))
        .ok_or_else(out_of_memory)?;
    out.try_reserve(1).map_err(|_| out_of_memory())?;
    let index = out.len();
    out.push(Entry {
        rel,
        stamp: meta,
        parent,
        end: index + 1,
    });
    if dir {
        let mut names = Vec::new();
        for entry in fs::read_dir(&path)? {
            if names.len() >= limits.bytes / std::mem::size_of::<Entry>() {
                return Err(out_of_memory());
            }
            if names.len() >= limits.entries - out.len() {
                return Err(io::Error::other("plan capacity exceeded"));
            }
            let name = entry?.file_name();
            if name.to_str().is_none() {
                return Err(io::Error::other("unrepresentable name"));
            }
            names.try_reserve(1).map_err(|_| out_of_memory())?;
            names.push(name);
        }
        names.sort_unstable();
        for name in names {
            let child = out[index].rel.join(name);
            walk(root, child, Some(index), Some(dev), depth + 1, limits, out)?;
        }
        if stamp(&path)? != out[index].stamp {
            return Err(io::Error::other("directory changed"));
        }
    }
    out[index].end = out.len();
    Ok(())
}

pub fn mountpoints() -> io::Result<Vec<PathBuf>> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStringExt;
        // mountinfo also contains same-device bind mounts.
        let mut paths = Vec::new();
        for line in fs::read("/proc/self/mountinfo")?.split(|b| *b == b'\n') {
            if let Some(raw) = line.split(|b| *b == b' ').nth(4) {
                let mut decoded = Vec::new();
                let mut i = 0;
                while i < raw.len() {
                    if raw[i] == b'\\'
                        && raw
                            .get(i + 1..i + 4)
                            .is_some_and(|s| s.iter().all(|n| (b'0'..=b'7').contains(n)))
                    {
                        decoded.push(
                            (raw[i + 1] - b'0') * 64
                                + (raw[i + 2] - b'0') * 8
                                + (raw[i + 3] - b'0'),
                        );
                        i += 4;
                    } else {
                        decoded.push(raw[i]);
                        i += 1;
                    }
                }
                paths.push(std::ffi::OsString::from_vec(decoded).into());
            }
        }
        Ok(paths)
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(Vec::new())
    } // device changes and Windows reparse points are checked during traversal
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    #[test]
    fn plan_memory_exhaustion_never_returns_a_partial_tree() {
        let temp = crate::temp_dir::TempDir::new().unwrap();
        let root = temp.path();
        fs::write(root.join("a"), b"abc").unwrap();
        fs::write(root.join("b"), b"def").unwrap();
        let entries = capture_for_plan(root, usize::MAX, &[]).unwrap();
        let needed = storage_bytes(&entries);
        assert_eq!(entries.len(), 3);
        assert_eq!(capture_for_plan(root, needed, &[]).unwrap(), entries);
        assert_eq!(
            capture_for_plan(root, needed - 1, &[]).unwrap_err().kind(),
            io::ErrorKind::OutOfMemory
        );
        assert!(capture(root, 2, &[]).is_err());
    }
}
