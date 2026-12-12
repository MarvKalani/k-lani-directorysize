//! One-way folder sync ("Abgleich"), like a careful robocopy:
//!
//! 1. [`plan`] compares source and target and lists what would happen. Nothing is written.
//! 2. [`execute`] carries out a plan.
//!
//! Safety rules:
//! - Only one direction (source → target). Target and source may not contain each other.
//! - [`SyncMode::Update`] copies new files and files that are newer in the source. A file that
//!   is newer in the target is never overwritten (reported as skipped instead).
//! - [`SyncMode::Mirror`] makes the target an exact copy. Extra items in the target are not
//!   deleted but handed to the caller's `trash` function (normally the system trash), and only
//!   after all copies have finished.
//! - Every file is written to a temporary file next to the target first and only then renamed
//!   into place, so an interrupted run never leaves a half-written file under the real name.
//!   Running the same sync again resumes where it stopped (finished files compare equal).
//!
//! No guarantee: k-dirsize cannot detect failing disks, faulty USB cables or bad memory.
//! Verify important backups independently.

use crate::snapshot::{stamp, Stamp};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

/// Modification times within this many seconds count as equal (FAT/exFAT store 2-second steps).
const MTIME_TOLERANCE_SECS: i64 = 2;
const TMP_PREFIX: &str = ".k-dirsize-sync-";

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SyncMode {
    /// Copy what is new or newer in the source. Never deletes, never overwrites newer files.
    Update,
    /// Target becomes an exact copy; extra items go to the trash.
    Mirror,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SyncAction {
    CreateDir,
    CopyNew,
    Overwrite,
    /// Extra item in the target (mirror only) → trash.
    TrashExtra,
    /// The target's file is newer; left alone (update only).
    SkipTargetNewer,
    /// File in one place, folder in the other (update only; mirror replaces it).
    SkipTypeConflict,
    /// Symbolic link that cannot be reproduced here.
    SkipUnsupported,
}

impl SyncAction {
    pub fn is_skip(self) -> bool {
        matches!(
            self,
            Self::SkipTargetNewer | Self::SkipTypeConflict | Self::SkipUnsupported
        )
    }
}

#[derive(Clone, Debug)]
pub struct SyncItem {
    pub action: SyncAction,
    /// Path relative to the source/target root.
    pub rel: PathBuf,
    pub bytes: u64,
    pub is_dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SyncPlan {
    pub source: PathBuf,
    pub target: PathBuf,
    pub mode: Option<SyncMode>,
    pub items: Vec<SyncItem>,
    /// Folders that could not be read while comparing (their content is left out).
    pub read_errors: Vec<(PathBuf, String)>,
    source_state: BTreeMap<PathBuf, Entry>,
    target_state: BTreeMap<PathBuf, Entry>,
    source_root: Option<Stamp>,
    target_root: Option<Stamp>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncCounts {
    pub new_files: u64,
    pub new_dirs: u64,
    pub overwrite_files: u64,
    pub trash_items: u64,
    pub skipped: u64,
    /// Bytes to copy (new + overwritten files).
    pub copy_bytes: u64,
    pub trash_bytes: u64,
}

impl SyncPlan {
    pub fn counts(&self) -> SyncCounts {
        let mut c = SyncCounts::default();
        for it in &self.items {
            match it.action {
                SyncAction::CreateDir => c.new_dirs += 1,
                SyncAction::CopyNew => {
                    c.new_files += 1;
                    c.copy_bytes += it.bytes;
                }
                SyncAction::Overwrite => {
                    c.overwrite_files += 1;
                    c.copy_bytes += it.bytes;
                }
                SyncAction::TrashExtra => {
                    c.trash_items += 1;
                    c.trash_bytes += it.bytes;
                }
                _ => c.skipped += 1,
            }
        }
        c
    }

    /// True when running the plan would change nothing.
    pub fn is_in_sync(&self) -> bool {
        self.items.iter().all(|i| i.action.is_skip())
    }
}

/// Live progress of [`execute`], readable from another thread.
#[derive(Default)]
pub struct SyncProgress {
    pub bytes_done: AtomicU64,
    pub items_done: AtomicU64,
    pub current: Mutex<String>,
}

#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub created_dirs: u64,
    pub copied_files: u64,
    pub overwritten_files: u64,
    pub copied_bytes: u64,
    /// (path in the target, where the trash put it).
    pub trashed: Vec<(PathBuf, Option<PathBuf>)>,
    pub errors: Vec<(PathBuf, String)>,
    pub cancelled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    stamp: Stamp,
    is_dir: bool,
    is_symlink: bool,
    len: u64,
    mtime: i64,
}

/// Recursively lists `root` (symlinks are listed, never followed).
/// Returns `(entries, failed_relative_dirs)`. Fails immediately if `root` itself cannot be read.
fn walk(
    root: &Path,
    cancel: &AtomicBool,
    errors: &mut Vec<(PathBuf, String)>,
) -> Result<(BTreeMap<PathBuf, Entry>, Vec<PathBuf>), String> {
    let mut out = BTreeMap::new();
    let mut failed_dirs = Vec::new();
    let root_device = stamp(root).map_err(|e| e.to_string())?.volume;
    let mounts = crate::snapshot::mountpoints().map_err(|e| e.to_string())?;
    if mounts.iter().any(|m| m != root && m.starts_with(root)) {
        return Err(format!("Nested mount in sync tree: {}", root.display()));
    }
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let dir = root.join(&rel);
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                if rel.as_os_str().is_empty() {
                    return Err(format!("Ordner nicht lesbar ({}): {e}", dir.display()));
                }
                errors.push((dir, e.to_string()));
                failed_dirs.push(rel);
                continue;
            }
        };
        for entry in rd {
            let e = match entry {
                Ok(e) => e,
                Err(error) => {
                    errors.push((dir.clone(), error.to_string()));
                    failed_dirs.push(rel.clone());
                    break;
                }
            };
            let name = e.file_name();
            if name.to_string_lossy().starts_with(TMP_PREFIX) {
                continue; // leftovers of an interrupted run
            }
            let child = rel.join(&name);
            let meta = match stamp(&e.path()) {
                Ok(meta) => meta,
                Err(err) => {
                    errors.push((e.path(), err.to_string()));
                    failed_dirs.push(child);
                    continue;
                }
            };
            if meta.volume != root_device {
                return Err(format!("Cross-volume sync subtree: {}", e.path().display()));
            }
            let entry = Entry {
                is_dir: meta.dir,
                is_symlink: meta.link,
                len: if meta.dir || meta.link { 0 } else { meta.len },
                mtime: meta
                    .modified
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0),
                stamp: meta,
            };
            if entry.is_dir {
                stack.push(child.clone());
            }
            out.insert(child, entry);
        }
    }
    Ok((out, failed_dirs))
}

fn same_or_nested(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Resolves symlinks even when the target path itself does not exist yet (by canonicalizing
/// the nearest existing ancestor and re-appending the remaining components).
fn canonical_or_abs(p: &Path) -> PathBuf {
    if let Ok(c) = fs::canonicalize(p) {
        return c;
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let mut suffix = Vec::new();
    let mut cur = abs.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            suffix.push(name.to_os_string());
        }
        if let Ok(mut base) = fs::canonicalize(parent) {
            for part in suffix.into_iter().rev() {
                base.push(part);
            }
            return base;
        }
        if parent == cur {
            break;
        }
        cur = parent;
    }
    abs
}

/// Compares `source` with `target` and lists what a sync would do. Writes nothing.
pub fn plan(
    source: &Path,
    target: &Path,
    mode: SyncMode,
    cancel: &AtomicBool,
) -> Result<SyncPlan, String> {
    if !source.is_dir() {
        return Err(format!("Quelle ist kein Ordner: {}", source.display()));
    }
    if target.exists() && !target.is_dir() {
        return Err(format!("Ziel ist kein Ordner: {}", target.display()));
    }
    if target
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
        && !target.exists()
    {
        return Err("Missing sync target must not contain '..'".into());
    }
    let (cs, ct) = (canonical_or_abs(source), canonical_or_abs(target));
    if same_or_nested(&cs, &ct) {
        return Err("Quelle und Ziel dürfen nicht gleich sein oder ineinander liegen.".to_string());
    }
    let source_root = Some(stamp(&cs).map_err(|e| e.to_string())?);
    let target_root = match stamp(&ct) {
        Ok(st) => Some(st),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let mut read_errors = Vec::new();
    let (src, failed_src_dirs) = walk(&cs, cancel, &mut read_errors)?;
    let (dst, _) = if target.exists() {
        walk(&ct, cancel, &mut read_errors)?
    } else {
        (BTreeMap::new(), Vec::new())
    };
    if cancel.load(Ordering::Relaxed) {
        return Err("Abgebrochen".into());
    }

    let mut items = Vec::new();
    // Target folders replaced by a file (mirror): their content leaves with them.
    let mut replaced_dirs: Vec<PathBuf> = Vec::new();
    // Below a folder that is replaced or skipped as a whole, children need no own entries.
    let mut skip_below: Option<PathBuf> = None;
    for (rel, s) in &src {
        if let Some(p) = &skip_below {
            if rel.starts_with(p) {
                continue;
            }
            skip_below = None;
        }
        let d = dst.get(rel);
        let push = |items: &mut Vec<SyncItem>, action, bytes, is_dir| {
            items.push(SyncItem {
                action,
                rel: rel.clone(),
                bytes,
                is_dir,
            })
        };
        if s.is_symlink {
            // A skipped link cannot establish which children of an existing
            // destination directory are redundant.
            if d.is_some_and(|entry| entry.is_dir) {
                push(&mut items, SyncAction::SkipTypeConflict, 0, false);
                replaced_dirs.push(rel.clone());
                continue;
            }
            if cfg!(unix) {
                if d.is_none() {
                    push(&mut items, SyncAction::CopyNew, 0, false);
                }
            } else {
                push(&mut items, SyncAction::SkipUnsupported, 0, false);
            }
            continue;
        }
        match d {
            None => {
                if s.is_dir {
                    push(&mut items, SyncAction::CreateDir, 0, true);
                } else {
                    push(&mut items, SyncAction::CopyNew, s.len, false);
                }
            }
            Some(d) if d.is_dir != s.is_dir || d.is_symlink => match mode {
                SyncMode::Update => {
                    push(&mut items, SyncAction::SkipTypeConflict, s.len, s.is_dir);
                    if s.is_dir {
                        skip_below = Some(rel.clone());
                    }
                }
                SyncMode::Mirror => {
                    if d.is_dir {
                        replaced_dirs.push(rel.clone());
                    }
                    let bytes = dir_bytes(&dst, rel, d);
                    push(&mut items, SyncAction::TrashExtra, bytes, d.is_dir);
                    if s.is_dir {
                        push(&mut items, SyncAction::CreateDir, 0, true);
                    } else {
                        push(&mut items, SyncAction::CopyNew, s.len, false);
                    }
                }
            },
            Some(d) if s.is_dir => {
                let _ = d; // folder exists on both sides: compare its content
            }
            Some(d) => {
                let equal = d.len == s.len && (d.mtime - s.mtime).abs() <= MTIME_TOLERANCE_SECS;
                if equal {
                    continue;
                }
                let target_newer = d.mtime > s.mtime + MTIME_TOLERANCE_SECS;
                if mode == SyncMode::Update && target_newer {
                    push(&mut items, SyncAction::SkipTargetNewer, s.len, false);
                } else {
                    push(&mut items, SyncAction::Overwrite, s.len, false);
                }
            }
        }
    }
    if mode == SyncMode::Mirror {
        let mut extra_below: Option<PathBuf> = None;
        for (rel, d) in &dst {
            if let Some(p) = &extra_below {
                if rel.starts_with(p) {
                    continue;
                }
                extra_below = None;
            }
            if src.contains_key(rel)
                || replaced_dirs.iter().any(|r| rel.starts_with(r))
                // Never trash target entries inside a source folder that could not be read!
                || failed_src_dirs.iter().any(|f| rel.starts_with(f))
            {
                continue;
            }
            // Only the top-most extra folder is listed; it goes to the trash as a whole.
            let bytes = dir_bytes(&dst, rel, d);
            items.push(SyncItem {
                action: SyncAction::TrashExtra,
                rel: rel.clone(),
                bytes,
                is_dir: d.is_dir,
            });
            if d.is_dir {
                extra_below = Some(rel.clone());
            }
        }
    }
    Ok(SyncPlan {
        source: cs,
        target: ct,
        source_root,
        target_root,
        source_state: src,
        target_state: dst,
        mode: Some(mode),
        items,
        read_errors,
    })
}

fn dir_bytes(map: &BTreeMap<PathBuf, Entry>, rel: &Path, e: &Entry) -> u64 {
    if !e.is_dir {
        return e.len;
    }
    map.range(rel.to_path_buf()..)
        .take_while(|(k, _)| k.starts_with(rel))
        .map(|(_, v)| v.len)
        .sum()
}

// A nested edit does not necessarily change the top-level directory mtime.
fn target_unchanged(plan: &SyncPlan, item: &SyncItem, cancel: &AtomicBool) -> bool {
    let path = plan.target.join(&item.rel);
    let Some(old) = plan.target_state.get(&item.rel) else {
        return false;
    };
    if stamp(&path).as_ref().ok() != Some(&old.stamp) {
        return false;
    }
    if !old.is_dir {
        return true;
    }
    let mut errors = Vec::new();
    let Ok((current, _)) = walk(&path, cancel, &mut errors) else {
        return false;
    };
    if !errors.is_empty() || cancel.load(Ordering::Relaxed) {
        return false;
    }
    let expected = plan
        .target_state
        .range(item.rel.clone()..)
        .skip(1)
        .take_while(|(rel, _)| rel.starts_with(&item.rel));
    expected
        .map(|(rel, entry)| (rel.strip_prefix(&item.rel).unwrap(), entry))
        .eq(current.iter().map(|(rel, entry)| (rel.as_path(), entry)))
}

/// Carries out `plan`. `trash` removes an extra item from the target (normally the system
/// trash) and returns where it went. Stops early when `cancel` is set.
pub fn execute(
    plan: &SyncPlan,
    progress: &SyncProgress,
    cancel: &AtomicBool,
    trash: &dyn Fn(&Path) -> Result<Option<PathBuf>, String>,
) -> SyncReport {
    let mut rep = SyncReport::default();
    if cancel.load(Ordering::Relaxed) {
        rep.cancelled = true;
        return rep;
    }
    // A mirror plan is authoritative only for a complete and still current scan.
    if !plan.read_errors.is_empty() {
        rep.errors.clone_from(&plan.read_errors);
        return rep;
    }
    for (root, expected, state) in [
        (&plan.source, &plan.source_root, &plan.source_state),
        (&plan.target, &plan.target_root, &plan.target_state),
    ] {
        let valid = match (stamp(root), expected) {
            (Ok(actual), Some(old)) if old == &actual && actual.dir => {
                walk(root, cancel, &mut rep.errors)
                    .is_ok_and(|(current, _)| current == *state && rep.errors.is_empty())
            }
            (Err(e), None) => {
                e.kind() == io::ErrorKind::NotFound && canonical_or_abs(root) == *root
            }
            _ => false,
        };
        if cancel.load(Ordering::Relaxed) {
            rep.cancelled = true;
            return rep;
        }
        if !valid {
            rep.errors.push((
                root.clone(),
                "Sync plan is stale or incomplete. Compare again.".into(),
            ));
            return rep;
        }
    }
    let set_current = |p: &Path| {
        if let Ok(mut c) = progress.current.lock() {
            *c = p.display().to_string();
        }
    };
    if let Err(e) = fs::create_dir_all(&plan.target) {
        rep.errors.push((plan.target.clone(), e.to_string()));
        return rep;
    }
    // Type conflicts (mirror) must leave before the new item can take their place.
    let conflicts: Vec<&SyncItem> = plan
        .items
        .iter()
        .filter(|i| {
            i.action == SyncAction::TrashExtra
                && plan.items.iter().any(|o| {
                    o.rel == i.rel
                        && matches!(o.action, SyncAction::CreateDir | SyncAction::CopyNew)
                })
        })
        .collect();
    for it in &conflicts {
        if cancel.load(Ordering::Relaxed) {
            rep.cancelled = true;
            return rep;
        }
        let p = plan.target.join(&it.rel);
        if !plan.source_state.get(&it.rel).is_some_and(|entry| {
            stamp(&plan.source.join(&it.rel)).as_ref().ok() == Some(&entry.stamp)
        }) || !target_unchanged(plan, it, cancel)
        {
            rep.errors
                .push((p, "Sync conflict changed. Compare again.".into()));
            return rep;
        }
        match trash(&p) {
            Ok(dest) => rep.trashed.push((p, dest)),
            Err(e) => {
                rep.errors.push((p, e));
                return rep;
            }
        }
    }

    for it in &plan.items {
        if cancel.load(Ordering::Relaxed) {
            rep.cancelled = true;
            return rep;
        }
        let src = plan.source.join(&it.rel);
        let dst = plan.target.join(&it.rel);
        match it.action {
            SyncAction::CreateDir => {
                set_current(&dst);
                match fs::create_dir(&dst) {
                    Ok(()) => rep.created_dirs += 1,
                    Err(e) => rep.errors.push((dst, e.to_string())),
                }
            }
            SyncAction::CopyNew | SyncAction::Overwrite => {
                set_current(&src);
                let expected_target = if it.action == SyncAction::Overwrite {
                    plan.target_state.get(&it.rel).map(|e| &e.stamp)
                } else {
                    None
                };
                let Some(expected_source) = plan.source_state.get(&it.rel) else {
                    rep.errors.push((src, "Source missing from plan".into()));
                    return rep;
                };
                let res = copy_one(
                    &src,
                    &dst,
                    progress,
                    cancel,
                    &expected_source.stamp,
                    expected_target,
                );
                match res {
                    Ok(n) => {
                        rep.copied_bytes += n;
                        if it.action == SyncAction::CopyNew {
                            rep.copied_files += 1;
                        } else {
                            rep.overwritten_files += 1;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        rep.cancelled = true;
                        return rep;
                    }
                    Err(e) => rep.errors.push((src, e.to_string())),
                }
            }
            _ => continue,
        }
        if !rep.errors.is_empty() {
            return rep;
        }
        progress.items_done.fetch_add(1, Ordering::Relaxed);
    }

    // Deletions last: only once everything new is in place.
    for it in &plan.items {
        if it.action != SyncAction::TrashExtra || conflicts.iter().any(|c| c.rel == it.rel) {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            rep.cancelled = true;
            return rep;
        }
        let p = plan.target.join(&it.rel);
        if !matches!(fs::symlink_metadata(plan.source.join(&it.rel)),Err(e) if e.kind()==io::ErrorKind::NotFound)
            || !target_unchanged(plan, it, cancel)
        {
            rep.errors
                .push((p, "Sync target changed. Compare again.".into()));
            return rep;
        }
        set_current(&p);
        match trash(&p) {
            Ok(dest) => rep.trashed.push((p, dest)),
            Err(e) => rep.errors.push((p, e)),
        }
        progress.items_done.fetch_add(1, Ordering::Relaxed);
    }
    rep
}

/// Writes the run to the action log: one summary entry plus one undoable trash entry per
/// removed item (so mirror deletions can be restored from the log).
pub fn log_report(plan: &SyncPlan, report: &SyncReport) {
    use crate::audit::{ActionKind, ActionLog, ActionLogEntry};
    for (path, dest) in &report.trashed {
        let bytes = plan
            .items
            .iter()
            .find(|i| plan.target.join(&i.rel) == *path)
            .map_or(0, |i| i.bytes);
        let _ = ActionLog::append(&ActionLogEntry::now(
            ActionKind::Trash,
            bytes,
            1,
            path.clone(),
            dest.clone(),
        ));
    }
    let _ = ActionLog::append(&ActionLogEntry::now(
        ActionKind::Sync,
        report.copied_bytes,
        (report.copied_files + report.overwritten_files) as u32,
        plan.source.clone(),
        Some(plan.target.clone()),
    ));
}

/// The trash function for [`execute`] that uses the system trash.
pub fn system_trash(p: &Path) -> Result<Option<PathBuf>, String> {
    use crate::delete::{DeleteMode, DeleteProvider, SystemDeleteProvider};
    SystemDeleteProvider
        .delete(p, DeleteMode::Trash)
        .map(|r| r.trash_destination)
        .map_err(|e| e.to_string())
}

/// Copies one file (or symlink) via a temporary file and keeps its modification time.
fn copy_one(
    src: &Path,
    dst: &Path,
    progress: &SyncProgress,
    cancel: &AtomicBool,
    expected_source: &Stamp,
    expected_target: Option<&Stamp>,
) -> io::Result<u64> {
    let meta = fs::symlink_metadata(src)?;
    if stamp(src)? != *expected_source || (!meta.is_file() && !meta.is_symlink()) {
        return Err(io::Error::other("Source changed or unsupported file type"));
    }
    #[cfg(unix)]
    if meta.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        std::os::unix::fs::symlink(target, dst)?;
        return Ok(0);
    }
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    let pid = std::process::id();
    let mut tmp = PathBuf::new();
    let mut w_opt: Option<File> = None;
    for _ in 0..32 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let cand = dst.with_file_name(format!("{TMP_PREFIX}{pid}-{seq}.tmp"));
        // Sicherheit: `create_new(true)` (O_CREAT | O_EXCL) verhindert das Folgen
        // eines vorab im Ziel platzierten Symlinks (kein Überschreiben außerhalb des Ziels).
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand)
        {
            Ok(f) => {
                tmp = cand;
                w_opt = Some(f);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let mut w = w_opt.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "konnte keine eindeutige temporäre Sync-Datei anlegen",
        )
    })?;
    let result = (|| -> io::Result<u64> {
        let mut r = File::open(src)?;
        let mut buf = vec![0u8; 1 << 20];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
            total += n as u64;
            progress.bytes_done.fetch_add(n as u64, Ordering::Relaxed);
        }
        w.flush()?;
        w.sync_all()?;
        if let Ok(mt) = meta.modified() {
            let _ = w.set_modified(mt);
        }
        drop(w);
        let _ = fs::set_permissions(&tmp, meta.permissions());
        if cancel.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if total != expected_source.len || stamp(src)? != *expected_source {
            return Err(io::Error::other("Source changed during copy"));
        }
        if let Some(expected) = expected_target {
            if stamp(dst)? != *expected {
                return Err(io::Error::other("Destination changed during copy"));
            }
            fs::rename(&tmp, dst)?;
        } else {
            crate::delete::rename_planned(&tmp, dst)?;
        }
        Ok(total)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("k-dirsize-sync-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_aged(p: &Path, content: &[u8], age_secs: u64) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
        let t = SystemTime::now() - Duration::from_secs(age_secs);
        File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    fn no_trash(_: &Path) -> Result<Option<PathBuf>, String> {
        panic!("update must never delete")
    }

    #[test]
    fn update_copies_new_and_newer_but_keeps_newer_target() {
        let base = tmpdir("upd");
        let (s, t) = (base.join("src"), base.join("dst"));
        write_aged(&s.join("new.txt"), b"new", 100);
        write_aged(&s.join("sub/deep.bin"), &[7u8; 3000], 100);
        write_aged(&s.join("changed.txt"), b"version 2", 10);
        write_aged(&t.join("changed.txt"), b"version 1", 1000);
        write_aged(&s.join("edited-in-backup.txt"), b"old", 1000);
        write_aged(&t.join("edited-in-backup.txt"), b"edited later", 10);
        write_aged(&s.join("same.txt"), b"same", 500);
        write_aged(&t.join("same.txt"), b"same", 500);
        write_aged(&t.join("only-in-target.txt"), b"keep me", 10);

        let cancel = AtomicBool::new(false);
        let p = plan(&s, &t, SyncMode::Update, &cancel).unwrap();
        let c = p.counts();
        assert_eq!(
            (c.new_files, c.new_dirs, c.overwrite_files, c.trash_items),
            (2, 1, 1, 0)
        );
        assert_eq!(c.skipped, 1, "target newer is skipped");
        assert_eq!(c.copy_bytes, 3 + 3000 + 9);

        let prog = SyncProgress::default();
        let rep = execute(&p, &prog, &cancel, &no_trash);
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(fs::read(t.join("changed.txt")).unwrap(), b"version 2");
        assert_eq!(
            fs::read(t.join("edited-in-backup.txt")).unwrap(),
            b"edited later"
        );
        assert_eq!(fs::read(t.join("sub/deep.bin")).unwrap().len(), 3000);
        assert!(t.join("only-in-target.txt").exists());
        assert_eq!(prog.bytes_done.load(Ordering::Relaxed), 3012);
        // mtime preserved → a second run has nothing left to do (resume works the same way)
        let again = plan(&s, &t, SyncMode::Update, &cancel).unwrap();
        assert!(again.is_in_sync(), "{:?}", again.items);
        let leftovers: Vec<_> = fs::read_dir(&t)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(TMP_PREFIX))
            .collect();
        assert!(leftovers.is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn mirror_trashes_extras_last_and_replaces_type_conflicts() {
        let base = tmpdir("mir");
        let (s, t) = (base.join("src"), base.join("dst"));
        write_aged(&s.join("a.txt"), b"a", 100);
        write_aged(&s.join("x"), b"now a file", 100);
        write_aged(&t.join("x/inner.txt"), b"was a folder", 100);
        write_aged(&t.join("old/deep/f.txt"), b"12345", 100);
        write_aged(&t.join("stale.txt"), b"zz", 100);
        write_aged(&s.join("newer-in-target.txt"), b"src", 1000);
        write_aged(&t.join("newer-in-target.txt"), b"target!", 10);

        let cancel = AtomicBool::new(false);
        let p = plan(&s, &t, SyncMode::Mirror, &cancel).unwrap();
        let trash_rel: Vec<_> = p
            .items
            .iter()
            .filter(|i| i.action == SyncAction::TrashExtra)
            .map(|i| i.rel.clone())
            .collect();
        assert_eq!(
            trash_rel,
            vec![
                PathBuf::from("x"),
                PathBuf::from("old"),
                PathBuf::from("stale.txt")
            ]
        );
        assert_eq!(p.counts().trash_bytes, 12 + 5 + 2);

        let trashed = Mutex::new(Vec::new());
        let bin = base.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let fake_trash = |p: &Path| -> Result<Option<PathBuf>, String> {
            let dest = bin.join(p.file_name().unwrap());
            fs::rename(p, &dest).map_err(|e| e.to_string())?;
            trashed.lock().unwrap().push(p.to_path_buf());
            Ok(Some(dest))
        };
        let rep = execute(&p, &SyncProgress::default(), &cancel, &fake_trash);
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(rep.trashed.len(), 3);
        assert_eq!(fs::read(t.join("x")).unwrap(), b"now a file");
        assert_eq!(
            fs::read(t.join("newer-in-target.txt")).unwrap(),
            b"src",
            "mirror wins"
        );
        assert!(!t.join("old").exists() && !t.join("stale.txt").exists());
        assert!(
            bin.join("old/deep/f.txt").exists(),
            "went to the (fake) trash, not deleted"
        );
        assert!(plan(&s, &t, SyncMode::Mirror, &cancel)
            .unwrap()
            .is_in_sync());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn refuses_nested_or_identical_folders_and_respects_cancel() {
        let base = tmpdir("nest");
        let s = base.join("src");
        write_aged(&s.join("f.txt"), b"1", 10);
        let cancel = AtomicBool::new(false);
        assert!(plan(&s, &s.join("backup"), SyncMode::Update, &cancel).is_err());
        assert!(plan(&s, &base, SyncMode::Update, &cancel).is_err());
        assert!(plan(&s, &s, SyncMode::Mirror, &cancel).is_err());
        assert!(plan(
            &base.join("missing"),
            &base.join("t"),
            SyncMode::Update,
            &cancel
        )
        .is_err());

        let p = plan(&s, &base.join("t"), SyncMode::Update, &cancel).unwrap();
        cancel.store(true, Ordering::Relaxed);
        let rep = execute(&p, &SyncProgress::default(), &cancel, &no_trash);
        assert!(rep.cancelled);
        assert!(!base.join("t/f.txt").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_nested_target_and_blocks_tmp_symlink_overwrite() {
        use std::os::unix::fs::symlink;
        let base = tmpdir("sec");
        let s = base.join("src");
        let t = base.join("dst");
        let outside = base.join("secret.txt");
        write_aged(&s.join("data.txt"), b"from-src", 10);
        fs::create_dir_all(&t).unwrap();
        fs::write(&outside, b"KEEP-ME").unwrap();

        // 1. Symlinked non-existent target inside source must be refused as nested.
        let link_to_src = base.join("link_src");
        symlink(&s, &link_to_src).unwrap();
        let cancel = AtomicBool::new(false);
        assert!(plan(&s, &link_to_src.join("nested"), SyncMode::Update, &cancel).is_err());

        // 2. Planted symlink matching old predictable temp name must never overwrite outside file.
        symlink(&outside, t.join(format!("{TMP_PREFIX}data.txt.tmp"))).unwrap();
        let p = plan(&s, &t, SyncMode::Update, &cancel).unwrap();
        let rep = execute(&p, &SyncProgress::default(), &cancel, &no_trash);
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(fs::read(&outside).unwrap(), b"KEEP-ME");
        assert_eq!(fs::read(t.join("data.txt")).unwrap(), b"from-src");

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn mirror_preserves_target_when_source_subdir_unreadable() {
        use std::os::unix::fs::PermissionsExt;
        let base = tmpdir("unreadable");
        let s = base.join("src");
        let t = base.join("dst");
        write_aged(&s.join("locked/keep.txt"), b"v1", 10);
        write_aged(&t.join("locked/keep.txt"), b"v1", 10);
        write_aged(&t.join("extra.txt"), b"trash-me", 10);

        let locked = s.join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let cancel = AtomicBool::new(false);
        let p = plan(&s, &t, SyncMode::Mirror, &cancel).unwrap();
        // Restore permissions immediately so cleanup always works even if assertion fails.
        let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o755));

        // If running as non-root, `locked` failed to read and its target files must NOT be trashed.
        if !p.read_errors.is_empty() {
            assert!(
                !p.items
                    .iter()
                    .any(|i| i.action == SyncAction::TrashExtra && i.rel.starts_with("locked")),
                "mirror must not trash unreadable source subtree: {:?}",
                p.items
            );
        }
        assert!(p
            .items
            .iter()
            .any(|i| i.action == SyncAction::TrashExtra && i.rel == Path::new("extra.txt")));
        let _ = fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod data_safety {
    use super::*;
    use crate::temp_dir::TempDir;

    #[test]
    fn stale_mirror_or_failed_conflict_never_removes_extras() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        fs::create_dir_all(a.join("new")).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(a.join("new/content"), b"source").unwrap();
        fs::write(b.join("extra"), b"keep").unwrap();
        fs::write(b.join("new"), b"conflict").unwrap();
        let cancel = AtomicBool::new(false);
        let p = plan(&a, &b, SyncMode::Mirror, &cancel).unwrap();
        let result = execute(&p, &SyncProgress::default(), &cancel, &|path| {
            assert_eq!(path, p.target.join("new"));
            Err("busy".into())
        });
        assert!(!result.errors.is_empty());
        assert_eq!(fs::read(b.join("new")).unwrap(), b"conflict");
        assert_eq!(fs::read(b.join("extra")).unwrap(), b"keep");
        fs::write(a.join("extra"), b"arrived").unwrap();
        let result = execute(&p, &SyncProgress::default(), &cancel, &|_| {
            panic!("stale plan applied")
        });
        assert!(!result.errors.is_empty());
    }
    #[cfg(unix)]
    #[test]
    fn skipped_link_does_not_make_an_existing_folder_disposable() {
        let d = TempDir::new().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir_all(b.join("album")).unwrap();
        std::os::unix::fs::symlink("missing", a.join("album")).unwrap();
        fs::write(b.join("album/only-copy"), "keep").unwrap();
        let cancel = AtomicBool::new(false);
        let plan = plan(&a, &b, SyncMode::Mirror, &cancel).unwrap();
        assert_eq!(plan.counts().trash_items, 0);
        let result = execute(&plan, &SyncProgress::default(), &cancel, &|_| {
            panic!("unexpected removal")
        });
        assert!(result.errors.is_empty());
        assert_eq!(fs::read(b.join("album/only-copy")).unwrap(), b"keep");
    }

    #[test]
    fn mirror_rechecks_nested_changes_after_the_first_move() {
        let d = TempDir::new().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir_all(b.join("z/nested")).unwrap();
        fs::write(b.join("a"), b"extra").unwrap();
        let cancel = AtomicBool::new(false);
        let plan = plan(&a, &b, SyncMode::Mirror, &cancel).unwrap();
        let result = execute(&plan, &SyncProgress::default(), &cancel, &|path| {
            assert_eq!(path, plan.target.join("a"));
            fs::rename(path, d.path().join("trash")).unwrap();
            fs::write(b.join("z/nested/late"), b"keep").unwrap();
            Ok(None)
        });
        assert_eq!(result.errors.len(), 1);
        assert_eq!(fs::read(b.join("z/nested/late")).unwrap(), b"keep");
    }

    #[test]
    fn never_overwrite_data_added_after_preview() {
        let d = TempDir::new().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(a.join("new"), b"new").unwrap();
        let cancel = AtomicBool::new(false);
        let p = plan(&a, &b, SyncMode::Update, &cancel).unwrap();
        fs::write(b.join("new"), b"other").unwrap();
        let r = execute(&p, &SyncProgress::default(), &cancel, &|_| panic!());
        assert!(!r.errors.is_empty());
        assert_eq!(fs::read(b.join("new")).unwrap(), b"other");
    }
}
