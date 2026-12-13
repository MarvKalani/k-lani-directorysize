//! Combine two photo archives into a new directory. Neither source is modified.
use super::{
    compare,
    hardlinks::{changed, copy_payload, digest, Destination},
    CheckedFile, Match, Progress,
};
use crate::similar::Photo;
use dirsize_core::{
    snapshot::{stamp, Stamp},
    temp_dir::TempDir,
};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

pub struct Item {
    pub source: PathBuf,
    pub relative: PathBuf,
    pub conflict: bool,
    pub duplicate: bool,
    original: Stamp,
    hash: [u8; 64],
}
pub struct Plan {
    items: Vec<Item>,
    pub bytes: u64,
    output: PathBuf,
    destination: Destination,
}
fn unique(path: &Path, names: &mut HashSet<String>) -> io::Result<PathBuf> {
    let mut dst = path.to_owned();
    for i in 2..=100_000 {
        if names.insert(dst.to_str().ok_or_else(changed)?.to_lowercase()) {
            return Ok(dst);
        }
        dst = path.with_file_name(format!(
            "{} ({i}).{}",
            path.file_stem()
                .and_then(|v| v.to_str())
                .ok_or_else(changed)?,
            path.extension()
                .and_then(|v| v.to_str())
                .ok_or_else(changed)?
        ));
    }
    Err(io::ErrorKind::AlreadyExists.into())
}
impl Plan {
    pub fn items(&self) -> &[Item] {
        &self.items
    }
    pub fn output(&self) -> &Path {
        &self.output
    }
    pub fn prepare(
        a: &Path,
        b: &Path,
        folder: &Path,
        photos: &[Photo],
        progress: &Progress,
    ) -> io::Result<Self> {
        let roots = [a.canonicalize()?, b.canonicalize()?];
        let destination = Destination::new(folder)?;
        if roots[0].starts_with(&roots[1])
            || roots[1].starts_with(&roots[0])
            || roots.iter().any(|r| destination.folder.starts_with(r))
        {
            return Err(io::Error::other(
                "Getrennte Ordner wählen / Choose separate folders",
            ));
        }
        let output = (1..10000)
            .map(|i| {
                destination.folder.join(if i == 1 {
                    "DirectorySize Photos".to_owned()
                } else {
                    format!("DirectorySize Photos ({i})")
                })
            })
            .find(|p| fs::symlink_metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::NotFound))
            .ok_or_else(changed)?;
        let mut items: Vec<Item> = Vec::new();
        let mut names = HashSet::new();
        let mut hashes = HashMap::<[u8; 64], usize>::new();
        let mut bytes = 0u64;
        for (index, base) in [a, b].into_iter().enumerate() {
            for p in photos.iter().filter(|p| p.path.starts_with(base)) {
                progress.check()?;
                let rel = p.path.strip_prefix(base).map_err(|_| changed())?;
                if !rel
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                    || p.path.canonicalize()? != roots[index].join(rel)
                {
                    return Err(changed());
                }
                let original = stamp(&p.path)?;
                if original.dir || original.link || original.len != p.bytes {
                    return Err(changed());
                }
                let hash = digest(&p.path, progress)?;
                let (relative, duplicate) = if let Some(&j) = hashes.get(&hash) {
                    let first = &items[j];
                    if !matches!(
                        compare(&first.source, &p.path, || progress.check())?,
                        Match::Equal(..) | Match::SameFile
                    ) {
                        return Err(changed());
                    }
                    (first.relative.clone(), true)
                } else {
                    hashes.insert(hash, items.len());
                    bytes = bytes.checked_add(p.bytes).ok_or_else(changed)?;
                    (unique(rel, &mut names)?, false)
                };
                if stamp(&p.path)? != original {
                    return Err(changed());
                }
                items.push(Item {
                    source: p.path.clone(),
                    conflict: !duplicate && relative != rel,
                    relative,
                    duplicate,
                    original,
                    hash,
                });
                progress.checked.fetch_add(1, Ordering::Relaxed);
            }
        }
        if items.is_empty() {
            return Err(changed());
        }
        Ok(Self {
            items,
            bytes,
            output,
            destination,
        })
    }
    pub fn apply(&self, progress: &Progress) -> io::Result<()> {
        self.destination.check()?;
        if self.output.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let stage = TempDir::new_in(&self.destination.folder)?;
        let archive = stage.path().join("archive");
        fs::create_dir(&archive)?;
        for item in &self.items {
            progress.check()?;
            if stamp(&item.source)? != item.original {
                return Err(changed());
            }
            if !item.duplicate {
                let target = archive.join(&item.relative);
                fs::create_dir_all(target.parent().ok_or_else(changed)?)?;
                let mut src = CheckedFile::open(&item.source)?;
                let mut opts = fs::OpenOptions::new();
                opts.create_new(true).write(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                copy_payload(&mut src, opts.open(&target)?, progress)?;
                if digest(&target, progress)? != item.hash {
                    return Err(changed());
                }
            }
            progress.checked.fetch_add(1, Ordering::Relaxed);
        }
        for item in &self.items {
            progress.check()?;
            if stamp(&item.source)? != item.original {
                return Err(changed());
            }
        }
        self.destination.check()?;
        progress.check()?;
        crate::publish_new(&archive, &self.output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copies_unique_photos_once_and_never_replaces_anything() {
        let d = TempDir::new().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        for (p, s) in [
            (a.join("x.jpg"), "one"),
            (b.join("x.jpg"), "two"),
            (b.join("y.jpg"), "one"),
        ] {
            fs::write(p, s).unwrap();
        }
        let scan = dirsize_scanner::scan_path(d.path(), &Default::default()).unwrap();
        let photos =
            crate::similar::comparison_candidates(&scan.store, dirsize_core::NodeId::ROOT, true);
        let prepare = || Plan::prepare(&a, &b, d.path(), &photos, &Progress::default()).unwrap();
        let plan = prepare();
        assert_eq!(plan.bytes, 6);
        assert_eq!(plan.items.iter().filter(|i| i.conflict).count(), 1);
        assert_eq!(plan.items.iter().filter(|i| i.duplicate).count(), 1);
        fs::create_dir(&plan.output).unwrap();
        assert!(plan.apply(&Progress::default()).is_err());
        let next = prepare();
        next.apply(&Progress::default()).unwrap();
        assert_eq!(fs::read(next.output.join("x (2).jpg")).unwrap(), b"two");
        assert_eq!(fs::read(next.output.join("x.jpg")).unwrap(), b"one");
        assert_eq!(fs::read_dir(&next.output).unwrap().count(), 2);
        let stale = prepare();
        fs::write(b.join("y.jpg"), "changed").unwrap();
        assert!(stale.apply(&Progress::default()).is_err());
        assert!(!stale.output.exists());
        assert_eq!(fs::read(a.join("x.jpg")).unwrap(), b"one");
    }
}
