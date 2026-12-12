//! Local metadata used to verify a filesystem selection before mutation.
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    pub volume: u64,
    object: u128,
    pub modified: SystemTime,
    change: i128,
    pub len: u64,
    pub bytes: u64,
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

    pub fn same_object(&self, other: &Self) -> bool {
        (self.volume, self.object, self.dir, self.link)
            == (other.volume, other.object, other.dir, other.link)
    }
}

#[cfg(unix)]
pub fn stamp(path: &Path) -> io::Result<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path)?;
    Ok(Stamp {
        volume: m.dev(),
        object: m.ino().into(),
        modified: m.modified()?,
        change: i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec()),
        len: m.len(),
        bytes: if !m.is_dir() && m.nlink() > 1 {
            0
        } else {
            m.blocks().saturating_mul(512)
        },
        dir: m.is_dir(),
        link: m.is_symlink(),
    })
}

#[cfg(windows)]
pub fn stamp(path: &Path) -> io::Result<Stamp> {
    use std::os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };
    use windows_sys::Win32::Storage::FileSystem::*;
    let f = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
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
    Ok(Stamp {
        volume: id.VolumeSerialNumber,
        object: u128::from_le_bytes(id.FileId.Identifier),
        modified: m.modified()?,
        change: basic.ChangeTime.into(),
        len: m.len(),
        bytes: if size.NumberOfLinks > 1 && !m.is_dir() {
            0
        } else {
            size.AllocationSize.max(0) as u64
        },
        dir: m.is_dir() && !link,
        link,
    })
}

#[cfg(not(any(unix, windows)))]
pub fn stamp(_: &Path) -> io::Result<Stamp> {
    Err(io::ErrorKind::Unsupported.into())
}

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub rel: PathBuf,
    pub stamp: Stamp,
    pub parent: Option<usize>,
    pub end: usize, // exclusive pre-order subtree boundary
}

pub fn capture(root: &Path, budget: usize, mounts: &[PathBuf]) -> io::Result<Vec<Entry>> {
    if mounts.iter().any(|m| m.starts_with(root)) {
        return Err(io::Error::other("mounted subtree"));
    }
    let mut entries = Vec::new();
    walk(root, PathBuf::new(), None, None, 0, budget, &mut entries)?;
    Ok(entries)
}

fn walk(
    root: &Path,
    rel: PathBuf,
    parent: Option<usize>,
    volume: Option<u64>,
    depth: usize,
    budget: usize,
    out: &mut Vec<Entry>,
) -> io::Result<()> {
    if out.len() >= budget || depth > 256 {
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
            if names.len() >= budget - out.len() {
                return Err(io::Error::other("plan capacity exceeded"));
            }
            let name = entry?.file_name();
            if name.to_str().is_none() {
                return Err(io::Error::other("unrepresentable name"));
            }
            names.push(name);
        }
        names.sort_unstable();
        for name in names {
            let child = out[index].rel.join(name);
            walk(root, child, Some(index), Some(dev), depth + 1, budget, out)?;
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
