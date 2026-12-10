//! Only discover the current user's system trash, never a caller-supplied "bin".
use super::snapshot::{stamp, Stamp};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Freedesktop,
    #[cfg_attr(not(unix), allow(dead_code))]
    Finder,
    #[cfg_attr(not(windows), allow(dead_code))]
    Recycle,
}

#[derive(Clone)]
pub(super) struct Bin {
    layout: Layout,
    pub files: PathBuf,
    info: PathBuf,
    pub label: String,
    dirs: Vec<(PathBuf, Stamp)>,
}

fn checked_dir(path: &Path, private: bool) -> io::Result<(PathBuf, Stamp)> {
    let m = fs::symlink_metadata(path)?;
    let st = stamp(path)?;
    if !st.dir || st.link {
        return Err(io::Error::other("invalid trash directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = unsafe { libc::geteuid() };
        // Older trash directories may inherit a group-write umask inside a private home.
        let protected_parent = || {
            path.ancestors().skip(1).any(|p| {
                fs::symlink_metadata(p)
                    .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
            })
        };
        if private && (m.uid() != uid || m.mode() & 0o022 != 0 && !protected_parent()) {
            return Err(io::Error::other(
                "trash directory is not private to this user",
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = (m, private);
    Ok((fs::canonicalize(path)?, st))
}

type ItemDescription = (String, Option<(PathBuf, Stamp)>);

impl Bin {
    pub fn valid(&self) -> bool {
        self.dirs.iter().all(|(p, s)| {
            stamp(p).is_ok_and(|v| s.same_object(&v)) && fs::canonicalize(p).is_ok_and(|v| v == *p)
        })
    }
    pub fn items(&self) -> io::Result<impl Iterator<Item = io::Result<fs::DirEntry>>> {
        fs::read_dir(&self.files)
    }
    pub fn describe(&self, path: &Path) -> io::Result<Option<ItemDescription>> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(io::ErrorKind::InvalidData)?;
        let metadata = match self.layout {
            Layout::Finder => return Ok((name != ".DS_Store").then(|| (name.to_string(), None))),
            Layout::Freedesktop => self.info.join(format!("{name}.trashinfo")),
            Layout::Recycle => {
                let Some(suffix) = name.strip_prefix("$R") else {
                    return Ok(None);
                };
                self.info.join(format!("$I{suffix}"))
            }
        };
        let st = stamp(&metadata)?;
        if st.dir
            || st.link
            || !fs::symlink_metadata(&metadata)?.is_file()
            || fs::metadata(&metadata)?.len() > 128 * 1024
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        use io::Read;
        let mut bytes = Vec::new();
        fs::File::open(&metadata)?
            .take(128 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 128 * 1024 || stamp(&metadata)? != st {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let original = match self.layout {
            Layout::Freedesktop => {
                let text = std::str::from_utf8(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
                if text.lines().next() != Some("[Trash Info]") {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let raw = text
                    .lines()
                    .find_map(|s| s.strip_prefix("Path="))
                    .ok_or(io::ErrorKind::InvalidData)?;
                let mut out = Vec::new();
                let mut iter = raw.bytes();
                while let Some(c) = iter.next() {
                    if c == b'%' {
                        let mut hex = || {
                            iter.next()
                                .and_then(|b| (b as char).to_digit(16))
                                .ok_or(io::ErrorKind::InvalidData)
                        };
                        out.push((hex()? * 16 + hex()?) as u8);
                    } else {
                        out.push(c);
                    }
                }
                String::from_utf8(out).map_err(|_| io::ErrorKind::InvalidData)?
            }
            Layout::Recycle => {
                let v = bytes
                    .get(..8)
                    .and_then(|s| s.try_into().ok())
                    .map(u64::from_le_bytes);
                let body = match v {
                    Some(1) if bytes.len() == 544 => &bytes[24..],
                    Some(2) if bytes.len() >= 28 => {
                        let chars = u32::from_le_bytes(bytes[24..28].try_into().unwrap()) as usize;
                        bytes
                            .get(
                                28..28
                                    + chars
                                        .checked_mul(2)
                                        .filter(|n| *n <= 128 * 1024)
                                        .ok_or(io::ErrorKind::InvalidData)?,
                            )
                            .ok_or(io::ErrorKind::InvalidData)?
                    }
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                };
                if !body.ends_with(&[0, 0]) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let utf: Vec<_> = body
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_le_bytes(*p))
                    .take_while(|v| *v != 0)
                    .collect();
                let full = String::from_utf16(&utf).map_err(|_| io::ErrorKind::InvalidData)?;
                full.rsplit(['/', '\\']).next().unwrap_or("").to_string()
            }
            Layout::Finder => unreachable!(),
        };
        let display = Path::new(&original)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .ok_or(io::ErrorKind::InvalidData)?
            .to_string();
        Ok(Some((display, Some((metadata, st)))))
    }
}

pub(super) fn discover(
    allowed: &[PathBuf],
    scope: Option<&Path>,
) -> Result<(Vec<Bin>, usize), String> {
    let home = dirsize_core::home_dir().ok_or("missing home directory")?;
    let mounts = dirsize_scanner::discover_mounts();
    let mut locations = Vec::new();
    #[cfg(unix)]
    {
        let uid = unsafe { libc::geteuid() };
        if cfg!(target_os = "macos")
            && std::env::var_os("XDG_DATA_HOME").is_none_or(|v| v.is_empty())
        {
            locations.push((home.join(".Trash"), Layout::Finder, "home".into()));
        } else {
            let data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".local/share"));
            locations.push((data.join("Trash"), Layout::Freedesktop, "home".into()));
        }
        for m in mounts {
            if m.path == home {
                continue;
            }
            let label = m.path.to_string_lossy().trim_start_matches('/').to_string();
            let label = if label.is_empty() {
                "root".into()
            } else {
                format!("volumes/{label}")
            };
            if cfg!(target_os = "macos") {
                let parent = m.path.join(".Trashes");
                if fs::symlink_metadata(&parent).is_ok_and(|m| m.is_dir()) {
                    locations.push((parent.join(uid.to_string()), Layout::Finder, label));
                }
            } else {
                use std::os::unix::fs::MetadataExt;
                let shared = m.path.join(".Trash");
                if fs::symlink_metadata(&shared).is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0)
                {
                    locations.push((
                        shared.join(uid.to_string()),
                        Layout::Freedesktop,
                        label.clone(),
                    ));
                }
                locations.push((
                    m.path.join(format!(".Trash-{uid}")),
                    Layout::Freedesktop,
                    label,
                ));
            }
        }
    }
    #[cfg(windows)]
    {
        // whoami /user reports the access token's SID, independent of display language.
        let exe = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .ok_or("missing SystemRoot")?
            .join("System32/whoami.exe");
        let o = std::process::Command::new(exe)
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&o.stdout);
        let sid = text
            .trim()
            .rsplit(',')
            .next()
            .unwrap_or("")
            .trim_matches('"');
        if !o.status.success()
            || !sid.starts_with("S-1-")
            || !sid[2..].bytes().all(|b| b.is_ascii_digit() || b == b'-')
        {
            return Err("cannot identify the current recycle bin".into());
        }
        for m in mounts {
            if m.path == home {
                continue;
            }
            let parent = m.path.join("$Recycle.Bin");
            if !stamp(&parent).is_ok_and(|s| s.dir && !s.link) {
                continue;
            }
            let label = m
                .path
                .to_string_lossy()
                .trim_end_matches([':', '\\', '/'])
                .to_string();
            locations.push((parent.join(sid), Layout::Recycle, label));
        }
    }
    let mut bins: Vec<Bin> = Vec::new();
    let mut skipped = 0;
    for (root, layout, label) in locations {
        let files = if layout == Layout::Freedesktop {
            root.join("files")
        } else {
            root.clone()
        };
        let info = if layout == Layout::Freedesktop {
            root.join("info")
        } else {
            root.clone()
        };
        let Ok(payload) = fs::canonicalize(&files) else {
            continue;
        };
        if scope.is_some_and(|s| !payload.starts_with(s))
            || !allowed.is_empty() && !allowed.iter().any(|r| payload.starts_with(r))
        {
            continue;
        }
        let check = || -> io::Result<Bin> {
            let root = checked_dir(&root, true)?;
            let files = checked_dir(&files, true)?;
            let info = checked_dir(&info, true)?;
            if !files.0.starts_with(&root.0)
                || !info.0.starts_with(&root.0)
                || !allowed.is_empty() && !allowed.iter().any(|r| info.0.starts_with(r))
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(Bin {
                layout,
                files: files.0.clone(),
                info: info.0.clone(),
                label,
                dirs: vec![root, files, info],
            })
        };
        match check() {
            Ok(b) if !bins.iter().any(|v| v.files == b.files) => bins.push(b),
            Ok(_) => {}
            Err(_) => skipped += 1,
        }
    }
    bins.sort_by(|a, b| a.files.cmp(&b.files));
    Ok((bins, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recycle_metadata_uses_original_basename_and_requires_a_complete_record() {
        let temp = dirsize_core::temp_dir::TempDir::new().unwrap();
        let dir = temp.path().to_path_buf();
        let bin = Bin {
            layout: Layout::Recycle,
            files: dir.clone(),
            info: dir.clone(),
            dirs: vec![],
            label: "C".into(),
        };
        let payload = dir.join("$R123.mp3");
        let info = dir.join("$I123.mp3");
        let name: Vec<_> = r"C:\Downloads\song.mp3"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut bytes = vec![0; 28];
        bytes[..8].copy_from_slice(&2u64.to_le_bytes());
        bytes[24..28].copy_from_slice(&(name.len() as u32).to_le_bytes());
        for v in name {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        fs::write(&info, &bytes).unwrap();
        let (display, data) = bin.describe(&payload).unwrap().unwrap();
        assert_eq!(display, "song.mp3");
        assert_eq!(data.unwrap().0, info);
        fs::write(&info, &bytes[..bytes.len() - 3]).unwrap();
        assert!(bin.describe(&payload).is_err());
    }
}
