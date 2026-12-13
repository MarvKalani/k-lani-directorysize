use dirsize_core::{DeleteMode, DeleteProvider, NodeId, SystemDeleteProvider, TreeStore};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

mod clone_file;
pub mod hardlinks;
pub mod integrity;
pub mod merge;
pub mod protection;

const BLOCK: usize = 64 * 1024;

#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    pub checked: AtomicUsize,
}

impl Progress {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Abgebrochen / Cancelled",
            ));
        }
        Ok(())
    }
}

pub struct Candidates {
    sizes: BTreeMap<u64, Vec<PathBuf>>,
    pub count: usize,
}

impl Candidates {
    /// Avoid reading excluded files when grouping eligible hard-link candidates.
    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.sizes.retain(|_, paths| {
            paths.retain(|p| keep(p));
            paths.len() > 1
        });
        self.count = self.sizes.values().map(Vec::len).sum();
    }

    pub(super) fn from_paths(files: impl Iterator<Item = (u64, PathBuf)>) -> Self {
        let mut sizes: BTreeMap<u64, Vec<PathBuf>> = BTreeMap::new();
        for (size, path) in files {
            sizes.entry(size).or_default().push(path);
        }
        sizes.retain(|_, paths| paths.len() > 1);
        let count = sizes.values().map(Vec::len).sum();
        Self { sizes, count }
    }
}

pub fn candidates(store: &TreeStore, root: NodeId) -> Candidates {
    let mut sizes: BTreeMap<u64, Vec<NodeId>> = BTreeMap::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(n) = store.get(id) else { continue };
        if n.is_deleted() || n.has_error() || n.is_symlink() || store.is_excluded(id) {
            continue;
        }
        if n.is_dir() {
            stack.extend(store.children(id));
        } else if n.logical_size > 0 && !n.is_hardlink_deduped() {
            sizes.entry(n.logical_size).or_default().push(id);
        }
    }
    let mut count = 0;
    let sizes = sizes
        .into_iter()
        .filter(|(_, ids)| ids.len() > 1)
        .map(|(size, ids)| {
            count += ids.len();
            let mut paths: Vec<_> = ids.into_iter().map(|id| store.full_path(id)).collect();
            paths.sort();
            (size, paths)
        })
        .collect();
    Candidates { sizes, count }
}

fn ordinary(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reparse points include cloud placeholders and junctions.
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.file_type().is_file()
}

struct CheckedFile {
    file: File,
    identity: (u64, u64),
    size: u64,
    modified: SystemTime,
}

impl CheckedFile {
    fn open(path: &Path) -> io::Result<Self> {
        Self::open_for_mode(path, false)
    }
    fn open_for_mode(path: &Path, _edit_mode: bool) -> io::Result<Self> {
        if !ordinary(&fs::symlink_metadata(path)?) {
            return Err(io::Error::other(
                "Keine reguläre Datei / Not a regular file",
            ));
        }
        let mut opts = OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            if _edit_mode {
                use windows_sys::Win32::Storage::FileSystem::{
                    FILE_GENERIC_READ, FILE_WRITE_ATTRIBUTES,
                };
                opts.access_mode(FILE_GENERIC_READ | FILE_WRITE_ATTRIBUTES);
            }
            // Keep concurrent writers out during verification, permit rename to trash.
            opts.share_mode(1 | 4).custom_flags(0x0020_0000);
        }
        let file = opts.open(path)?;
        let meta = file.metadata()?;
        if !ordinary(&meta) {
            return Err(io::Error::other("Dateityp geändert / File type changed"));
        }
        let identity = crate::file_identity::id(&file)?;
        Ok(Self {
            file,
            identity,
            size: meta.len(),
            modified: meta.modified()?,
        })
    }

    fn verify(&self, path: &Path) -> io::Result<()> {
        let current = Self::open(path)?;
        if self.identity != current.identity
            || self.size != current.size
            || self.modified != current.modified
        {
            return Err(io::Error::other(
                "Datei zwischenzeitlich geändert / File changed",
            ));
        }
        Ok(())
    }
}

fn fingerprint(path: &Path, size: u64, progress: &Progress) -> io::Result<(u64, (u64, u64))> {
    let mut src = CheckedFile::open(path)?;
    if src.size != size {
        return Err(io::Error::other("Size changed"));
    }
    // Exclude additional data streams before choosing any group representative.
    // Otherwise an ineligible first path could hide two ordinary matching files.
    crate::file_identity::check_data_streams(path, &src.file)?;
    let mut hash = DefaultHasher::new();
    let mut buf = [0; BLOCK];
    let mut left = size;
    while left > 0 {
        progress.check()?;
        let n = left.min(BLOCK as u64) as usize;
        src.file.read_exact(&mut buf[..n])?;
        hash.write(&buf[..n]);
        left -= n as u64;
    }
    src.verify(path)?;
    Ok((hash.finish(), src.identity))
}

enum Match {
    SameFile,
    Different,
    Equal(CheckedFile, CheckedFile),
}
fn compare(a: &Path, b: &Path, checkpoint: impl FnMut() -> io::Result<()>) -> io::Result<Match> {
    compare_recording(a, b, checkpoint, None)
}

fn compare_recording(
    a: &Path,
    b: &Path,
    mut checkpoint: impl FnMut() -> io::Result<()>,
    mut hash: Option<&mut dirsize_core::update::Sha512>,
) -> io::Result<Match> {
    let mut first = CheckedFile::open(a)?;
    let mut second = CheckedFile::open(b)?;
    if first.identity == second.identity {
        return Ok(Match::SameFile);
    }
    if first.size != second.size {
        return Ok(Match::Different);
    }
    let (mut x, mut y) = ([0; BLOCK], [0; BLOCK]);
    let mut left = first.size;
    while left > 0 {
        checkpoint()?;
        let n = left.min(BLOCK as u64) as usize;
        first.file.read_exact(&mut x[..n])?;
        second.file.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(Match::Different);
        }
        if let Some(state) = hash.as_mut() {
            state.update(&x[..n]);
        }
        left -= n as u64;
    }
    first.verify(a)?;
    second.verify(b)?;
    crate::file_identity::check_data_streams(a, &first.file)?;
    crate::file_identity::check_data_streams(b, &second.file)?;
    Ok(Match::Equal(first, second))
}

#[derive(Debug)]
pub struct Group {
    pub bytes_per_file: u64,
    pub paths: Vec<PathBuf>,
}
#[derive(Default)]
pub struct Findings {
    pub groups: Vec<Group>,
    pub skipped: usize,
}

pub fn find(candidates: Candidates, progress: &Progress) -> io::Result<Findings> {
    find_with_devices(candidates, progress, |_, _| {})
}

pub(super) fn find_with_devices(
    candidates: Candidates,
    progress: &Progress,
    mut device: impl FnMut(&Path, u64),
) -> io::Result<Findings> {
    let mut result = Findings::default();
    for (size, paths) in candidates.sizes.into_iter().rev() {
        let mut buckets: HashMap<u64, Vec<Vec<PathBuf>>> = HashMap::new();
        let mut identities = HashSet::new();
        for path in paths {
            progress.check()?;
            progress.checked.fetch_add(1, Ordering::Relaxed);
            let (hash, id) = match fingerprint(&path, size, progress) {
                Ok(hash) => hash,
                Err(_) => {
                    progress.check()?;
                    result.skipped += 1;
                    continue;
                }
            };
            if !identities.insert(id) {
                continue;
            }
            device(&path, id.0);
            let groups = buckets.entry(hash).or_default();
            let mut placed = false;
            for group in groups.iter_mut() {
                match compare(&group[0], &path, || progress.check()) {
                    Ok(Match::Different) => continue,
                    Ok(Match::SameFile) => {}
                    Ok(Match::Equal(_, _)) => {
                        group.push(path.clone());
                    }
                    Err(_) => {
                        progress.check()?;
                        result.skipped += 1;
                    }
                }
                placed = true;
                break;
            }
            if !placed {
                groups.push(vec![path]);
            }
        }
        let mut confirmed: Vec<_> = buckets
            .into_values()
            .flatten()
            .filter(|g| g.len() > 1)
            .collect();
        confirmed.sort_by(|a, b| a[0].cmp(&b[0]));
        result
            .groups
            .extend(confirmed.into_iter().map(|paths| Group {
                bytes_per_file: size,
                paths,
            }));
    }
    progress.check()?;
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Action {
    #[default]
    Trash,
    Hardlink,
    Clone,
}

pub fn dedupe(original: &Path, copy: &Path, action: Action, apply: bool) -> io::Result<()> {
    dedupe_observed(original, copy, action, apply, || Ok(()))
}

/// Checkpoints during byte verification and immediately before the filesystem transaction.
pub fn dedupe_observed(
    original: &Path,
    copy: &Path,
    action: Action,
    apply: bool,
    checkpoint: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    use dirsize_core::{ActionKind, ActionLog, ActionLogEntry, CoreError, DeleteReport};
    struct LoggedTrash;
    impl DeleteProvider for LoggedTrash {
        fn delete(&self, path: &Path, mode: DeleteMode) -> Result<DeleteReport, CoreError> {
            let size = fs::metadata(path).map(|m| m.len()).unwrap_or_default();
            let report = SystemDeleteProvider.delete(path, mode)?;
            let _ = ActionLog::append(&ActionLogEntry::now(
                ActionKind::Trash,
                size,
                1,
                path.to_owned(),
                report.trash_destination.clone(),
            ));
            Ok(report)
        }
    }
    if let Some(record) = execute_observed(original, copy, action, apply, &LoggedTrash, checkpoint)?
    {
        record.save().map_err(|e|io::Error::other(format!("Hardlink erstellt, Prüfsumme nicht gespeichert / Link created, checksum not saved: {e}")))?;
    }
    Ok(())
}

#[cfg(test)]
fn execute(
    original: &Path,
    copy: &Path,
    action: Action,
    apply: bool,
    trash: &dyn DeleteProvider,
) -> io::Result<()> {
    execute_observed(original, copy, action, apply, trash, || Ok(())).map(|_| ())
}

fn execute_observed(
    original: &Path,
    copy: &Path,
    action: Action,
    apply: bool,
    trash: &dyn DeleteProvider,
    mut checkpoint: impl FnMut() -> io::Result<()>,
) -> io::Result<Option<integrity::Record>> {
    let original = std::path::absolute(original)?;
    let copy = std::path::absolute(copy)?;
    if hardlinks::in_backup(&copy) || hardlinks::in_backup(&original) {
        return Err(io::Error::other("Sicherung geschützt / Protected backup"));
    }
    if action != Action::Trash {
        protection::check_exclusions(&original, &copy)?;
    }
    let reviewed = if action != Action::Trash {
        Some((
            dirsize_core::snapshot::file_info(&original)?,
            dirsize_core::snapshot::file_info(&copy)?,
        ))
    } else {
        None
    };
    checkpoint()?;
    let mut digest =
        (apply && action == Action::Hardlink).then(dirsize_core::update::Sha512::default);
    let (source, duplicate) =
        match compare_recording(&original, &copy, &mut checkpoint, digest.as_mut())? {
            Match::Equal(a, b) => (a, b),
            Match::SameFile => {
                return Err(io::Error::other(
                    "Bereits dieselbe Datei / Already the same file",
                ))
            }
            Match::Different => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Inhalt verschieden / Contents differ",
                ))
            }
        };
    if action != Action::Trash {
        hardlinks::compatible(&original, &source.file, &copy, &duplicate.file)?;
        if let Some((a, b)) = &reviewed {
            if &dirsize_core::snapshot::file_info(&original)? != a
                || &dirsize_core::snapshot::file_info(&copy)? != b
            {
                return Err(hardlinks::changed());
            }
        }
    }
    if !apply {
        return Ok(None);
    }
    let parent = copy
        .parent()
        .ok_or_else(|| io::Error::other("Missing parent"))?;
    let record = if let Some(digest) = digest {
        let info = dirsize_core::snapshot::file_info(&original)?;
        source.verify(&original)?;
        Some(integrity::Record::new(
            &original,
            Some(&copy),
            &info,
            digest.finish(),
        ))
    } else {
        None
    };
    // Prepare the link on the destination volume before touching the selected copy.
    let link = if action != Action::Trash {
        let dir = dirsize_core::temp_dir::TempDir::new_in(parent)?;
        let alias = dir.path().join("link");
        if action == Action::Clone {
            clone_file::stage(&source, &copy, &alias, &mut checkpoint)?;
        } else {
            fs::hard_link(&original, &alias)?;
            if CheckedFile::open(&alias)?.identity != source.identity {
                return Err(io::Error::other("Original changed"));
            }
        }
        let info = dirsize_core::snapshot::file_info(&alias)?;
        Some((dir, alias, info))
    } else {
        None
    };
    checkpoint()?;
    if let Some((_, alias, info)) = &link {
        if &dirsize_core::snapshot::file_info(alias)? != info {
            return Err(hardlinks::changed());
        }
    }
    if let Some((a, b)) = reviewed {
        let now = dirsize_core::snapshot::file_info(&original)?;
        if dirsize_core::snapshot::file_info(&copy)? != b
            || !now.stamp.same_object(&a.stamp)
            || now.links != a.links + u64::from(action == Action::Hardlink)
            || (action == Action::Clone && now != a)
        {
            return Err(hardlinks::changed());
        }
        protection::check_exclusions(&original, &copy)?;
    }
    source.verify(&original)?;
    duplicate.verify(&copy)?;
    trash
        .delete(&copy, DeleteMode::Trash)
        .map_err(|e| io::Error::other(e.to_string()))?;
    if let Some((_dir, alias, _)) = link {
        // Exclusive publication also avoids leaving a temporary hard link on Windows.
        crate::publish_new(&alias, &copy)
            .map_err(|e| io::Error::other(format!("Kopie im Papierkorb / Copy in trash. {e}")))?;
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dirsize_core::{CoreError, DeleteReport};

    struct TestTrash(PathBuf);
    impl DeleteProvider for TestTrash {
        fn delete(&self, path: &Path, mode: DeleteMode) -> Result<DeleteReport, CoreError> {
            assert_eq!(mode, DeleteMode::Trash);
            fs::rename(path, &self.0).map_err(|e| CoreError::Io(e.to_string()))?;
            Ok(DeleteReport {
                trash_destination: Some(self.0.clone()),
            })
        }
    }

    #[test]
    fn clone_is_independent_or_declined_before_trash() {
        let d = dirsize_core::temp_dir::TempDir::new().unwrap();
        let a = d.path().join("source");
        let b = d.path().join("target");
        let trash = TestTrash(d.path().join("trash"));
        let data = vec![42u8; 131077];
        fs::write(&a, &data).unwrap();
        fs::write(&b, &data).unwrap();
        let before = dirsize_core::snapshot::file_info(&b).unwrap();
        match execute(&a, &b, Action::Clone, true, &trash) {
            Ok(()) => {
                assert_eq!(fs::read(&trash.0).unwrap(), data);
                assert_eq!(fs::read(&b).unwrap(), data);
            }
            Err(e) => {
                assert!(e.to_string().contains("Clone failed"), "{e}");
                assert!(!trash.0.exists());
                assert_eq!(dirsize_core::snapshot::file_info(&b).unwrap(), before);
            }
        }
        fs::write(&b, b"updated").unwrap();
        assert_eq!(fs::read(&a).unwrap(), data);
    }

    #[test]
    fn groups_content_ignores_aliases_and_supports_cancellation() {
        let dir = dirsize_core::temp_dir::TempDir::new().unwrap();
        let file = |s: &str| dir.path().join(s);
        for (name, data) in [("a", "one"), ("b", "one"), ("c", "two"), ("empty", "")] {
            fs::write(file(name), data).unwrap();
        }
        fs::hard_link(file("a"), file("alias")).unwrap();
        let scan = dirsize_scanner::scan_path(dir.path(), &Default::default()).unwrap();
        let found = find(candidates(&scan.store, NodeId::ROOT), &Progress::default()).unwrap();
        assert_eq!(found.groups.len(), 1);
        assert_eq!(found.groups[0].paths.len(), 2);
        assert_eq!(found.groups[0].bytes_per_file, 3);
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(find(candidates(&scan.store, NodeId::ROOT), &progress).is_err());
    }

    #[test]
    fn stop_during_verification_keeps_both_paths_intact() {
        let d = dirsize_core::temp_dir::TempDir::new().unwrap();
        let original = d.path().join("original");
        let copy = d.path().join("copy");
        fs::write(&original, vec![42; BLOCK * 3]).unwrap();
        fs::copy(&original, &copy).unwrap();
        for action in [Action::Trash, Action::Hardlink] {
            let mut chunks = 0;
            let result = execute_observed(
                &original,
                &copy,
                action,
                true,
                &TestTrash(d.path().join("trash")),
                || {
                    chunks += 1;
                    if chunks == 2 {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    Ok(())
                },
            );
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert!(copy.exists() && original.exists() && !d.path().join("trash").exists());
        }
    }

    #[test]
    fn preview_changed_files_trash_and_hardlink_replacement() {
        let dir = dirsize_core::temp_dir::TempDir::new().unwrap();
        let a = dir.path().join("keep");
        let b = dir.path().join("copy");
        let trash = TestTrash(dir.path().join("recycled"));
        fs::write(&a, b"first").unwrap();
        fs::write(&b, b"first").unwrap();
        execute(&a, &b, Action::Trash, false, &trash).unwrap();
        assert!(!trash.0.exists() && b.exists());
        fs::write(&b, b"other").unwrap();
        assert!(execute(&a, &b, Action::Hardlink, true, &trash).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"other");
        fs::write(&b, b"first").unwrap();
        execute(&a, &b, Action::Trash, true, &trash).unwrap();
        assert!(!b.exists());
        fs::rename(&trash.0, &b).unwrap();
        execute(&a, &b, Action::Hardlink, true, &trash).unwrap();
        fs::write(&a, b"linked").unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"linked");
        assert_eq!(fs::read(&trash.0).unwrap(), b"first");
        assert!(execute(&a, &b, Action::Trash, true, &trash).is_err());
        assert!(b.exists());
    }

    #[cfg(windows)]
    #[test]
    fn files_with_distinct_extra_streams_remain_intact() {
        let dir = dirsize_core::temp_dir::TempDir::new().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, "same").unwrap();
        fs::write(&b, "same").unwrap();
        let mut stream = b.as_os_str().to_os_string();
        stream.push(":extra");
        fs::write(stream, "more").unwrap();
        fs::write(dir.path().join("c"), "same").unwrap();
        let scan = dirsize_scanner::scan_path(dir.path(), &Default::default()).unwrap();
        let found = find(candidates(&scan.store, NodeId::ROOT), &Progress::default()).unwrap();
        assert_eq!(found.groups.len(), 1);
        assert_eq!(found.skipped, 1);
        assert!(!found.groups[0].paths.contains(&b));
        assert!(execute(
            &a,
            &b,
            Action::Trash,
            true,
            &TestTrash(dir.path().join("trash"))
        )
        .is_err());
        assert!(b.exists());
    }
}
