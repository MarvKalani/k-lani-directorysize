//! Session-local, immutable cleanup manifests. Discovery sends only a tool schema.
mod bins;
mod wire;
use dirsize_core::{
    cleanup::{safety, Risk},
    snapshot,
};
pub(super) use wire::definition;
use wire::render;

use super::*;
use bins::Bin;
use snapshot::{capture, stamp, Entry, Reclaimable, Stamp};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

const MAX_PLANS: usize = 4;

const PAGE: usize = 10;
const BYTES_PER_MB: u64 = 1_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Cargo,
    Trash,
}
impl Kind {
    fn parse(args: &Json) -> Result<Self, String> {
        match args.get("kind").and_then(Json::as_str) {
            Some("cargo_target") => Ok(Self::Cargo),
            Some("trash") => Ok(Self::Trash),
            _ => Err("kind must be cargo_target or trash".into()),
        }
    }
    fn operation(self) -> &'static str {
        match self {
            Self::Cargo => "move_to_trash",
            Self::Trash => "empty_trash",
        }
    }
}
struct Unit {
    path: PathBuf,
    basename: String,
    display: PathBuf,
    entries: Vec<Entry>,
    first: usize,
    bin: Option<Arc<Bin>>,
    sidecar: Option<(PathBuf, Stamp)>,
}
impl Unit {
    fn path(&self, i: usize) -> PathBuf {
        if i == 0 {
            self.path.clone()
        } else {
            self.path.join(&self.entries[i].rel)
        }
    }
    fn name(&self, i: usize) -> &str {
        if i == 0 {
            &self.basename
        } else {
            self.entries[i].rel.file_name().unwrap().to_str().unwrap()
        }
    }
}
struct Manifest {
    min_candidate_bytes: u64,
    kind: Kind,
    base: String,
    units: Vec<Unit>,
    len: usize,
    unavailable: usize,
    withheld: [usize; 3],
}
struct Plan {
    manifest: Arc<Manifest>,
    selected: Vec<bool>,
    receipt: Option<(Vec<bool>, Report)>,
}
#[derive(Default)]
pub(super) struct Plans {
    items: VecDeque<(String, Plan)>,
    counter: u64,
    session: RandomState,
}
impl Plans {
    fn save(&mut self, manifest: Arc<Manifest>, selected: Vec<bool>) -> String {
        self.counter += 1;
        let id = format!("p_{:016x}", self.session.hash_one(self.counter));
        if self.items.len() == MAX_PLANS {
            self.items.pop_front();
        }
        self.items.push_back((
            id.clone(),
            Plan {
                manifest,
                selected,
                receipt: None,
            },
        ));
        id
    }
    fn get(&mut self, id: &str) -> Result<&Plan, String> {
        // Keep a repeatedly inspected parent plan alive while trying different filters.
        let pos = self
            .items
            .iter()
            .position(|(key, _)| key == id)
            .ok_or("unknown or expired plan_id; preview again")?;
        let plan = self.items.remove(pos).expect("position from same queue");
        self.items.push_back(plan);
        Ok(&self.items.back().unwrap().1)
    }
}

fn number(args: &Json, key: &str, default: usize, max: usize) -> Result<usize, String> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= max)
            .ok_or_else(|| format!("invalid {key} (maximum {max})")),
    }
}
fn ids(args: &Json, key: &str, len: usize) -> Result<Option<HashSet<usize>>, String> {
    let Some(value) = args.get(key) else {
        return Ok(None);
    };
    let list = value
        .as_array()
        .ok_or_else(|| format!("{key} must be an array"))?;
    list.iter()
        .map(|v| {
            v.as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n > 0 && *n <= len)
                .ok_or_else(|| format!("unknown {key} ID"))
        })
        .collect::<Result<_, _>>()
        .map(Some)
}
fn selection(m: &Manifest, base: &[bool], args: &Json) -> Result<Vec<bool>, String> {
    let include = ids(args, "include_only", m.len)?;
    let exclude = ids(args, "exclude_ids", m.len)?.unwrap_or_default();
    let mut patterns = Vec::new();
    if let Some(v) = args.get("exclude_patterns") {
        let arr = v.as_array().ok_or("exclude_patterns must be an array")?;
        if arr.len() > 128 {
            return Err("at most 128 exclude_patterns".into());
        }
        for p in arr {
            let p = p
                .as_str()
                .filter(|s| !s.is_empty() && !s.contains(['/', '\\']) && s.len() <= 255)
                .ok_or("patterns must be basename globs (1..255 bytes)")?;
            patterns.push(p);
        }
    }
    let mut result = base.to_vec();
    for u in &m.units {
        let mut allowed = vec![false; u.entries.len()];
        let mut blocked = vec![false; u.entries.len()];
        for (i, e) in u.entries.iter().enumerate() {
            let id = u.first + i;
            allowed[i] = include.as_ref().is_none_or(|v| v.contains(&id))
                || e.parent.is_some_and(|p| allowed[p]);
            blocked[i] = e.parent.is_some_and(|p| blocked[p])
                || exclude.contains(&id)
                || patterns
                    .iter()
                    .any(|pat| dirsize_core::wildcard_match(pat, u.name(i)));
            result[id - 1] &= allowed[i] && !blocked[i];
        }
        // A directory can only be moved or removed whole if all descendants are eligible.
        // The per-candidate minimum cannot depend on the order of other units.
        let mut allocation = Reclaimable::default();
        let mut selected_bytes = 0u64;
        for (i, e) in u.entries.iter().enumerate().rev() {
            if result[u.first + i - 1] {
                selected_bytes = selected_bytes.saturating_add(allocation.add(&e.stamp));
            } else if let Some(parent) = e.parent {
                result[u.first + parent - 1] = false;
            }
        }
        // Gate the whole candidate after exclusions. Small children still count
        // towards a qualifying directory, and preview and apply share this mask.
        if selected_bytes < m.min_candidate_bytes {
            result[u.first - 1..u.first - 1 + u.entries.len()].fill(false);
        }
    }
    Ok(result)
}

#[derive(Clone)]
struct Row {
    id: usize,
    path: PathBuf,
    bytes: u64,
    count: usize,
    status: Option<String>,
}
struct Report {
    rows: Vec<Row>,
    free_delta: Option<i128>,
}

fn relative(u: &Unit, i: usize) -> PathBuf {
    if i == 0 {
        u.display.clone()
    } else if u.display == Path::new(".") {
        u.entries[i].rel.clone()
    } else {
        u.display.join(&u.entries[i].rel)
    }
}
fn row<'a>(
    u: &'a Unit,
    i: usize,
    selected: &[bool],
    allocation: &mut Reclaimable<'a>,
) -> Option<Row> {
    let mut bytes = 0u64;
    let mut count = 0;
    for j in i..u.entries[i].end {
        if selected[u.first + j - 1] {
            bytes = bytes.saturating_add(allocation.add(&u.entries[j].stamp));
            count += 1;
        }
    }
    (count > 0).then(|| Row {
        id: u.first + i,
        path: relative(u, i),
        bytes,
        count,
        status: None,
    })
}

// Reserve room for rescans, filters and other session plans. Count actual
// path storage as well as entries instead of limiting the whole drive to 1M paths.
fn memory_budget() -> usize {
    let available = fs::read_to_string("/proc/meminfo").ok().and_then(|s| {
        s.lines()
            .find(|line| line.starts_with("MemAvailable:"))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
    });
    let bytes = available.map_or(512 * 1024 * 1024, |kb| kb.saturating_mul(1024) / 8);
    bytes.min((usize::MAX / 8) as u64) as usize
}

fn directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.is_symlink())
}

/// Only inspect compiler caches, never snapshot a whole target as a discardable unit.
fn caches(target: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut result = Vec::new();
    for e in fs::read_dir(target)? {
        let e = e?;
        if !e.file_type()?.is_dir() {
            continue;
        }
        let name = e.file_name();
        let Some(n) = name.to_str() else { continue };
        if safety::profile_name(n) {
            result.push(e.path().join("incremental"));
        } else if safety::triple(n) {
            for profile in ["debug", "release"] {
                let p = e.path().join(profile);
                if directory(&p) {
                    result.push(p.join("incremental"));
                }
            }
        }
    }
    result.retain(|p| directory(p));
    Ok(result)
}

fn assess(entries: &[Entry]) -> Risk {
    let mut check = safety::CacheCheck::default();
    for e in entries {
        if e.stamp.link {
            return Risk::Protected;
        }
        let time = e
            .stamp
            .modified
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        check.observe(
            e.rel.components().count(),
            e.rel.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            e.stamp.dir,
            time as i64,
        );
    }
    check.result(safety::now())
}

impl Server {
    fn build_cleanup(
        &mut self,
        args: &Json,
        kind: Kind,
        min_candidate_bytes: u64,
    ) -> Result<Manifest, String> {
        let mounts = snapshot::mountpoints().map_err(|e| e.to_string())?;
        let rules =
            dirsize_core::exclude::ExcludeSet::new(&dirsize_core::exclude::load_from_settings());
        let ignored = dirsize_core::cleanup::load_ignored();
        let mut items = Vec::new();
        let mut unavailable = 0;
        let mut withheld = [0usize; 3];
        let activity = safety::Activity::current();
        let base = match kind {
            Kind::Cargo => {
                let path = arg_path(args, "path")?;
                self.check_allowed(&path)?;
                let root_meta = stamp(&path).map_err(|e| e.to_string())?;
                if !root_meta.dir {
                    return Err("expected directory".into());
                }
                let xdg_trash = std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .or_else(|| home_dir().map(|p| p.join(".local/share")))
                    .map(|p| p.join("Trash"));
                let home = home_dir().and_then(|p| p.canonicalize().ok());
                let mounted: HashSet<_> = mounts.iter().collect();
                let mut dirs = vec![path.clone()];
                while let Some(dir) = dirs.pop() {
                    if safety::protected_path(&dir)
                        || rules.matches(&dir)
                        || ignored.iter().any(|p| dir.starts_with(p))
                        || (dir.file_name().is_some_and(|s| s == "target")
                            && dirsize_core::cleanup::overlaps_ignored(&dir, &ignored))
                        || xdg_trash.as_ref().is_some_and(|p| dir.starts_with(p))
                        || dir.components().any(|c| {
                            let n = c.as_os_str().to_string_lossy();
                            matches!(n.as_ref(), ".Trash" | ".Trashes" | "$Recycle.Bin")
                                || n.starts_with(".Trash-")
                        })
                    {
                        continue;
                    }
                    if dir != path
                        && (mounted.contains(&dir)
                            || home
                                .as_ref()
                                .is_some_and(|h| dir != *h && sensitive_location(&dir, h))
                            || dirsize_core::explain::managed_folder(&dir).is_some())
                    {
                        continue;
                    }
                    let meta = match stamp(&dir) {
                        Ok(meta) => meta,
                        Err(_) => {
                            unavailable += 1;
                            continue;
                        }
                    };
                    if !meta.dir || meta.volume != root_meta.volume {
                        continue;
                    }
                    if dir.file_name().is_some_and(|s| s == "target")
                        && !is_sensitive_user_path(&dir)
                        && dirsize_core::explain::managed_folder(&dir).is_none()
                        && safety::cargo_root(&dir)
                    {
                        match caches(&dir) {
                            Err(_) => unavailable += 1,
                            Ok(list) => {
                                for cache in list {
                                    if mounted.iter().any(|m| {
                                        cache.starts_with(m.as_path()) && m.starts_with(&dir)
                                    }) || cache
                                        .ancestors()
                                        .take_while(|d| *d != dir)
                                        .any(|p| rules.matches(p))
                                        || safety::cache_lock(&cache, &activity).is_none()
                                    {
                                        withheld[2] += 1;
                                        continue;
                                    }
                                    let rel = cache
                                        .strip_prefix(&path)
                                        .map_err(|_| "invalid scan path")?
                                        .to_owned();
                                    items.push((cache, rel, None, None));
                                }
                            }
                        }
                        continue;
                    }
                    match fs::read_dir(&dir) {
                        Ok(children) => {
                            for child in children {
                                match child.and_then(|e| Ok((e.file_type()?, e.path()))) {
                                    Ok((t, p)) if t.is_dir() && !t.is_symlink() => dirs.push(p),
                                    Ok(_) => {}
                                    Err(_) => unavailable += 1,
                                }
                            }
                        }
                        Err(_) => unavailable += 1,
                    }
                }
                path.to_str().ok_or("base is not UTF-8")?.to_owned()
            }
            Kind::Trash => {
                let scope = args
                    .get("path")
                    .map(|_| arg_path(args, "path"))
                    .transpose()?;
                if let Some(p) = &scope {
                    self.check_allowed(p)?;
                }
                let (bins, missed) = bins::discover(&self.allowed_roots, scope.as_deref())?;
                unavailable += missed;
                for bin in bins {
                    let bin = Arc::new(bin);
                    let entries = match bin.items() {
                        Ok(it) => it,
                        Err(_) => {
                            unavailable += 1;
                            continue;
                        }
                    };
                    for item in entries {
                        let Ok(item) = item else {
                            unavailable += 1;
                            continue;
                        };
                        let p = item.path();
                        match bin.describe(&p) {
                            Ok(Some((name, sidecar))) => items.push((
                                p,
                                PathBuf::from(&bin.label).join(name),
                                Some(bin.clone()),
                                sidecar,
                            )),
                            Ok(None) => {}
                            Err(_) => unavailable += 1,
                        }
                    }
                }
                "trash:/".to_string()
            }
        };
        items.sort_by(|a, b| a.0.cmp(&b.0));
        let mut units = Vec::new();
        let mut len: usize = 0;
        let mut remaining = memory_budget();
        let mut names = HashSet::new();
        for (path, mut display, bin, sidecar) in items {
            if display.to_str().is_none()
                || !path
                    .to_str()
                    .and_then(|s| resolve_no_follow(s).ok())
                    .is_some_and(|p| p == path)
            {
                unavailable += 1;
                continue;
            }
            self.check_allowed(&path)?;
            let entries = match snapshot::capture_for_plan(&path, remaining, &mounts) {
                Ok(v) => v,
                Err(e)
                    if e.kind() == std::io::ErrorKind::OutOfMemory
                        || e.to_string() == "plan capacity exceeded" =>
                {
                    return Err(e.to_string())
                }
                Err(_) => {
                    unavailable += 1;
                    continue;
                }
            };
            if kind == Kind::Cargo
                && (!entries[0].stamp.dir
                    || !rules.is_empty()
                        && entries.iter().any(|e| rules.matches(&path.join(&e.rel))))
            {
                unavailable += 1;
                continue;
            }
            if kind == Kind::Cargo {
                if entries.len() == 1 {
                    continue;
                }
                match assess(&entries) {
                    Risk::Low => {}
                    Risk::Rebuild => {
                        withheld[0] += 1;
                        continue;
                    }
                    Risk::Review => {
                        withheld[1] += 1;
                        continue;
                    }
                    Risk::Protected => {
                        withheld[2] += 1;
                        continue;
                    }
                }
            }
            remaining = remaining
                .checked_sub(snapshot::storage_bytes(&entries))
                .ok_or("insufficient memory for a complete cleanup plan")?;
            let basename = if display == Path::new(".") {
                path.file_name()
            } else {
                display.file_name()
            }
            .and_then(|s| s.to_str())
            .ok_or("invalid candidate name")?
            .to_owned();
            while !names.insert(display.clone()) {
                display.set_file_name(format!(
                    "{}~{}",
                    display.file_name().unwrap_or_default().to_string_lossy(),
                    len + 1
                ));
            }
            let first = len + 1;
            len += entries.len();
            units.push(Unit {
                basename,
                path,
                display,
                entries,
                first,
                bin,
                sidecar,
            });
        }
        Ok(Manifest {
            min_candidate_bytes,
            kind,
            base,
            units,
            len,
            unavailable,
            withheld,
        })
    }
}

#[derive(Default)]
struct Applied<'a> {
    allocation: Reclaimable<'a>,
    // Never edit the preview or its receipt. Only the exact version observed
    // through our held handle can supersede an earlier link's snapshot.
    updated: std::collections::HashMap<&'a Stamp, Stamp>,
}
impl<'a> Applied<'a> {
    fn expected<'b>(&'b self, original: &'b Stamp) -> &'b Stamp {
        self.updated.get(original).unwrap_or(original)
    }
    fn record(&mut self, original: &'a Stamp, held: Option<snapshot::HeldLink>, unlinked: bool) {
        if let Some(after) = held.and_then(|h| h.after(self.expected(original), unlinked)) {
            self.updated.insert(original, after);
        }
    }
}

/// Guard each unlink with the private snapshot. Directory times change as children
/// are removed; the original identity must still match and rmdir requires emptiness.
struct Guard<'a, 'b> {
    applied: &'b mut Applied<'a>,
    held: Option<snapshot::HeldLink>,
    unit: &'a Unit,
    indices: BTreeMap<&'a Path, usize>,
    selected: &'b [bool],
    current: usize,
    removed: usize,
    bytes: u64,
}
impl dirsize_core::DeleteProgress for Guard<'_, '_> {
    fn before(&mut self, path: &Path) -> Result<(), dirsize_core::CoreError> {
        let check = || -> Option<usize> {
            let rel = path.strip_prefix(&self.unit.path).ok()?;
            let i = *self.indices.get(rel)?;
            let expected = self.applied.expected(&self.unit.entries[i].stamp);
            let actual = stamp(path).ok()?;
            (self.selected[self.unit.first + i - 1]
                && if expected.dir {
                    expected.same_object(&actual)
                } else {
                    *expected == actual
                })
            .then_some(i)
        };
        self.current =
            check().ok_or_else(|| dirsize_core::CoreError::Io("changed since preview".into()))?;
        self.held = snapshot::HeldLink::pin(
            path,
            self.applied
                .expected(&self.unit.entries[self.current].stamp),
        )
        .map_err(|e| dirsize_core::CoreError::Io(e.to_string()))?;
        Ok(())
    }
    fn removed(&mut self) {
        self.removed += 1;
        let original = &self.unit.entries[self.current].stamp;
        self.applied.record(original, self.held.take(), true);
        self.bytes = self
            .bytes
            .saturating_add(self.applied.allocation.add(original));
    }
}

impl Server {
    fn apply_unit<'a>(
        &mut self,
        unit: &'a Unit,
        applied: &mut Applied<'a>,
        kind: Kind,
        selected: &[bool],
        mounts: &[PathBuf],
    ) -> Row {
        let mut result = Row {
            id: unit.first,
            path: unit.display.clone(),
            bytes: 0,
            count: 0,
            status: Some("changed".into()),
        };
        let path = &unit.path;
        let allowed_path = |s: &Server, p: &Path| -> bool {
            p.to_str()
                .and_then(|raw| resolve_no_follow(raw).ok())
                .is_some_and(|resolved| resolved == p && s.check_allowed(&resolved).is_ok())
        };
        if self.allowed_roots.contains(path)
            || !allowed_path(self, path)
            || is_sensitive_user_path(path)
            || unit.bin.as_ref().is_some_and(|b| !b.valid())
            || unit.sidecar.as_ref().is_some_and(|(p, old)| {
                !allowed_path(self, p) || stamp(p).as_ref().ok() != Some(old)
            })
        {
            return result;
        }
        let _lock = if kind == Kind::Cargo {
            let Some(lock) = safety::cache_lock(path, &safety::Activity::current()) else {
                return result;
            };
            if assess(&unit.entries) != Risk::Low {
                return result;
            }
            Some(lock)
        } else {
            None
        };
        if !capture(path, unit.entries.len(), mounts).is_ok_and(|new| {
            new.len() == unit.entries.len()
                && new.iter().zip(&unit.entries).all(|(a, b)| {
                    a.rel == b.rel
                        && a.parent == b.parent
                        && a.end == b.end
                        && &a.stamp == applied.expected(&b.stamp)
                })
        }) {
            return result;
        }
        let mut guard = Guard {
            applied,
            held: None,
            unit,
            indices: if kind == Kind::Cargo {
                BTreeMap::new()
            } else {
                unit.entries
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (e.rel.as_path(), i))
                    .collect()
            },
            selected,
            current: 0,
            removed: 0,
            bytes: 0,
        };
        let mut failed = false;
        for (i, e) in unit.entries.iter().enumerate() {
            if !selected[unit.first + i - 1]
                || e.parent.is_some_and(|p| selected[unit.first + p - 1])
            {
                continue;
            }
            let p = unit.path(i);
            if !allowed_path(self, &p)
                || !stamp(&p).is_ok_and(|s| &s == guard.applied.expected(&e.stamp))
            {
                failed = true;
                break;
            }
            match kind {
                Kind::Cargo => {
                    if is_sensitive_user_path(&p) {
                        failed = true;
                        break;
                    }
                    // Another selected branch may already have moved. Recheck a whole
                    // subdirectory immediately before handing it to the native trash.
                    if i != 0
                        && e.stamp.dir
                        && !capture(&p, e.end - i, mounts).is_ok_and(|fresh| {
                            fresh.len() == e.end - i
                                && fresh.iter().zip(&unit.entries[i..e.end]).all(|(a, b)| {
                                    b.rel.strip_prefix(&e.rel).ok() == Some(a.rel.as_path())
                                        && &a.stamp == guard.applied.expected(&b.stamp)
                                })
                        })
                    {
                        failed = true;
                        break;
                    }
                    let Ok(held) = snapshot::HeldLink::pin(&p, guard.applied.expected(&e.stamp))
                    else {
                        failed = true;
                        break;
                    };
                    #[cfg(unix)]
                    let moved = SystemDeleteProvider.trash_planned(&p);
                    #[cfg(windows)]
                    let moved = SystemDeleteProvider.delete(&p, DeleteMode::Trash);
                    #[cfg(not(any(unix, windows)))]
                    let moved: Result<dirsize_core::DeleteReport, _> = Err("no recoverable trash");
                    let Ok(report) = moved else {
                        failed = true;
                        break;
                    };
                    guard.applied.record(&e.stamp, held, false);
                    let bytes = unit.entries[i..e.end]
                        .iter()
                        .map(|e| guard.applied.allocation.add(&e.stamp))
                        .sum::<u64>();
                    let _ = ActionLog::append(&ActionLogEntry::now(
                        ActionKind::Trash,
                        bytes,
                        (e.end - i) as u32,
                        p,
                        report.trash_destination,
                    ));
                    result.count += e.end - i;
                    result.bytes = result.bytes.saturating_add(bytes);
                }
                Kind::Trash => {
                    if SystemDeleteProvider
                        .delete_observed(&p, DeleteMode::Permanent, &mut guard)
                        .is_err()
                    {
                        failed = true;
                        break;
                    }
                }
            }
        }
        if kind == Kind::Trash {
            result.count = guard.removed;
            result.bytes = guard.bytes;
            if !failed && selected[unit.first - 1] {
                if let Some((info, expected)) = &unit.sidecar {
                    failed = !matches!(fs::symlink_metadata(path),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
                        || !allowed_path(self, info)
                        || stamp(info).as_ref().ok() != Some(expected)
                        || fs::remove_file(info).is_err();
                }
            }
            if result.count > 0 {
                let action = if failed || !selected[unit.first - 1] {
                    ActionKind::PartialPermanent
                } else {
                    ActionKind::Permanent
                };
                let _ = ActionLog::append(&ActionLogEntry::now(
                    action,
                    result.bytes,
                    result.count.min(u32::MAX as usize) as u32,
                    path.clone(),
                    None,
                ));
            }
        }
        result.status = Some(
            if failed {
                if result.count == 0 {
                    "skipped"
                } else {
                    "partial"
                }
            } else if kind == Kind::Cargo {
                "trashed"
            } else {
                "removed"
            }
            .into(),
        );
        result
    }

    fn perform_cleanup(&mut self, m: &Manifest, selected: &[bool]) -> Result<Report, String> {
        let mounts = snapshot::mountpoints().map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        let ignored = dirsize_core::cleanup::load_ignored();
        let scan_rules =
            dirsize_core::exclude::ExcludeSet::new(&dirsize_core::exclude::load_from_settings());
        if m.kind == Kind::Cargo
            && !scan_rules.is_empty()
            && m.units.iter().any(|u| {
                u.path.ancestors().any(|p| scan_rules.matches(p))
                    || u.entries
                        .iter()
                        .any(|e| scan_rules.matches(&u.path.join(&e.rel)))
            })
        {
            return Err("scan exclusions changed; request a fresh preview".into());
        }
        if m.kind == Kind::Cargo
            && m.units
                .iter()
                .any(|u| dirsize_core::cleanup::overlaps_ignored(&u.path, &ignored))
        {
            return Err("cleanup exceptions changed; request a fresh preview".into());
        }
        // Compare free space once per affected volume. Other system activity can affect this number.
        let mut volumes = BTreeMap::new();
        let mut applied = Applied::default();
        for u in &m.units {
            if selected[u.first - 1..u.first - 1 + u.entries.len()]
                .iter()
                .any(|b| *b)
            {
                if let Some(parent) = u.path.parent() {
                    volumes
                        .entry(u.entries[0].stamp.volume)
                        .or_insert_with(|| (parent, dirsize_scanner::filesystem_space(parent)));
                }
            }
        }
        for u in &m.units {
            if selected[u.first - 1..u.first - 1 + u.entries.len()]
                .iter()
                .any(|b| *b)
            {
                rows.push(self.apply_unit(u, &mut applied, m.kind, selected, &mounts));
            }
        }
        if rows.iter().any(|r| r.count > 0) {
            // Both the sources and the trash payload/metadata trees have changed.
            self.cache.clear();
        }
        let free_delta = volumes.values().try_fold(0i128, |acc, (p, before)| {
            Some(
                acc + i128::from(dirsize_scanner::filesystem_space(p)?.free_bytes)
                    - i128::from(before.as_ref()?.free_bytes),
            )
        });
        let _ = dirsize_core::cleanup::history::record(
            rows.iter().map(|r| r.count).sum(),
            rows.iter().map(|r| r.bytes).sum(),
            free_delta,
        );
        Ok(Report { rows, free_delta })
    }

    /// Read-only GUI recommendations. This response deliberately contains no action IDs.
    fn suggestions(&self, args: &Json, limit: usize, offset: usize) -> ToolResult {
        use dirsize_core::cleanup;
        let path = arg_path(args, "path")?;
        self.check_allowed(&path)?;
        // arg_path is canonical, while HOME on macOS may start with /var instead of /private/var.
        let home = home_dir().and_then(|p| p.canonicalize().ok());
        if !path.is_dir()
            || home
                .as_ref()
                .is_some_and(|h| path != *h && sensitive_location(&path, h))
        {
            return Err("expected a non-sensitive directory".into());
        }
        let scan = dirsize_scanner::scan_path(
            &path,
            &ScanOptions {
                exclude: Arc::new(dirsize_core::exclude::ExcludeSet::new(
                    &dirsize_core::exclude::load_from_settings(),
                )),
                ..ScanOptions::default()
            },
        )?;
        let rules = cleanup::configured_rules();
        let findings = cleanup::find(
            &scan.store,
            &rules,
            cleanup::user_home().as_deref(),
            safety::now(),
        );
        let mut rows = Vec::new();
        let mut count = 0usize;
        let mut low = 0u64;
        for f in findings {
            if f.bytes < BYTES_PER_MB {
                continue;
            }
            let full = scan.store.full_path(f.node);
            if dirsize_core::explain::managed_folder(&full).is_some()
                || is_sensitive_user_path(&full)
            {
                continue;
            }
            let tier = match f.risk {
                Risk::Low => {
                    low += f.bytes;
                    "low"
                }
                Risk::Rebuild => "rebuild",
                Risk::Review => "review",
                Risk::Protected => continue,
            };
            if count >= offset && rows.len() < limit {
                rows.push(Json::Arr(vec![
                    path_json(
                        full.strip_prefix(&path)
                            .map_err(|_| "invalid suggestion path")?,
                    ),
                    Json::from(f.bytes / BYTES_PER_MB),
                    Json::str(tier),
                    Json::str(&rules[f.rule].id),
                ]));
            }
            count += 1;
        }
        let end = offset.saturating_add(rows.len());
        let mut fields = vec![
            ("state", Json::str("read_only")),
            ("base", path_json(&path)),
            ("total_candidates", count.into()),
            ("low_mb", Json::from(low / BYTES_PER_MB)),
            ("unavailable", Json::from(scan.errors)),
            ("paths", Json::Arr(rows)),
        ];
        if limit > 0 && end < count {
            fields.push(("next_cursor", Json::from(end)));
        }
        Ok(Json::obj(fields))
    }

    pub(super) fn cleanup(&mut self, args: &Json) -> ToolResult {
        let Json::Obj(fields) = args else {
            return Err("arguments must be an object".into());
        };
        let mut seen = HashSet::new();
        for (k, _) in fields {
            if !matches!(
                k.as_str(),
                "action"
                    | "kind"
                    | "path"
                    | "plan_id"
                    | "include_only"
                    | "exclude_ids"
                    | "exclude_patterns"
                    | "format"
                    | "cursor"
                    | "limit"
                    | "expand"
            ) || !seen.insert(k)
            {
                return Err(format!("invalid or duplicate field: {k}"));
            }
        }
        let string = |key, default: &'static str| -> Result<&str, String> {
            args.get(key)
                .map(|v| v.as_str().ok_or_else(|| format!("{key} must be a string")))
                .unwrap_or(Ok(default))
        };
        let action = string("action", "preview")?;
        if !matches!(action, "preview" | "apply" | "empty_trash") {
            return Err("invalid cleanup action".into());
        }
        let format = string("format", "auto")?;
        if !matches!(format, "auto" | "list" | "tree") {
            return Err("invalid format".into());
        }
        let limit = number(args, "limit", PAGE, 100)?;
        let offset = number(args, "cursor", 0, usize::MAX)?;
        if args.get("kind").and_then(Json::as_str) == Some("suggestions") {
            if action != "preview"
                || format == "tree"
                || fields.iter().any(|(k, _)| {
                    !matches!(
                        k.as_str(),
                        "action" | "kind" | "format" | "path" | "cursor" | "limit"
                    )
                })
            {
                return Err("suggestions are a read-only list without plan IDs".into());
            }
            return self.suggestions(args, limit, offset);
        }
        let expand = args
            .get("expand")
            .map(|_| number(args, "expand", 0, usize::MAX))
            .transpose()?;
        if expand.is_some() && action != "preview" {
            return Err("expand is only valid for preview".into());
        }
        let mut id = string("plan_id", "")?.to_owned();
        if action == "apply" && id.is_empty() {
            return Err("apply requires plan_id".into());
        }
        if action == "empty_trash"
            && (!id.is_empty() || !self.allow_empty_trash || args.get("kind").is_some())
        {
            return Err(
                "direct empty_trash requires --allow-empty-trash and no plan_id or kind".into(),
            );
        }
        let (manifest, mask) = if id.is_empty() {
            if args.get("include_only").is_some()
                || args.get("exclude_ids").is_some()
                || expand.is_some()
            {
                return Err("IDs require an existing plan_id".into());
            }
            let kind = if action == "empty_trash" {
                Kind::Trash
            } else {
                Kind::parse(args)?
            };
            let minimum = if action == "empty_trash" {
                0
            } else {
                BYTES_PER_MB
            };
            let m = Arc::new(self.build_cleanup(args, kind, minimum)?);
            let mask = selection(&m, &vec![true; m.len], args)?;
            id = self.cleanup_plans.save(m.clone(), mask.clone());
            (m, mask)
        } else {
            if args.get("path").is_some() || args.get("kind").is_some() {
                return Err("plan scope is immutable".into());
            }
            let plan = self.cleanup_plans.get(&id)?;
            if action == "preview" && plan.receipt.is_some() {
                return Err(
                    "already applied; use apply for its receipt, or start a fresh preview".into(),
                );
            }
            let m = plan.manifest.clone();
            let mask = selection(&m, &plan.selected, args)?;
            if expand.is_some_and(|n| n == 0 || n > m.len) {
                return Err("unknown expand ID".into());
            }
            if action == "preview" && mask != plan.selected {
                id = self.cleanup_plans.save(m.clone(), mask.clone());
            }
            (m, mask)
        };
        if action == "preview" {
            let mut allocation = Reclaimable::default();
            let mut rows = Vec::new();
            for u in &manifest.units {
                if let Some(parent) = expand {
                    if (u.first..u.first + u.entries.len()).contains(&parent) {
                        let p = parent - u.first;
                        let mut i = p + 1;
                        while i < u.entries[p].end {
                            if let Some(r) = row(u, i, &mask, &mut allocation) {
                                rows.push(r);
                            }
                            i = u.entries[i].end;
                        }
                    }
                } else if let Some(r) = row(u, 0, &mask, &mut allocation) {
                    rows.push(r);
                }
            }
            rows.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
            let mut out = render(&rows, &manifest, &id, format, offset, limit, false);
            if let Some(parent) = expand {
                let mut allocation = Reclaimable::default();
                let whole: Vec<_> = manifest
                    .units
                    .iter()
                    .filter_map(|u| row(u, 0, &mask, &mut allocation))
                    .collect();
                if let Json::Obj(fields) = &mut out {
                    for (key, value) in fields.iter_mut() {
                        match key.as_str() {
                            "total_candidates" => *value = Json::from(whole.len()),
                            "total_mb" => *value = wire::total_mb(&whole),
                            "total_entries" => {
                                *value = Json::from(whole.iter().map(|r| r.count).sum::<usize>())
                            }
                            _ => {}
                        }
                    }
                    fields.push(("expanded_id".into(), Json::from(parent)));
                    fields.push(("children".into(), Json::from(rows.len())));
                }
            }
            return Ok(out);
        }
        match manifest.kind {
            Kind::Cargo if !self.allow_trash && !self.allow_cargo_trash => {
                return Err(
                    "applying cargo cleanup requires --allow-trash or --allow-cargo-trash".into(),
                )
            }
            Kind::Trash if !self.allow_empty_trash => {
                return Err("emptying the bin requires --allow-empty-trash".into())
            }
            _ => {}
        }
        if self.cleanup_plans.get(&id)?.receipt.is_none() {
            let report = self.perform_cleanup(&manifest, &mask)?;
            let plan = self
                .cleanup_plans
                .items
                .iter_mut()
                .find(|(k, _)| *k == id)
                .unwrap();
            plan.1.receipt = Some((mask.clone(), report));
        }
        let (applied, report) = self.cleanup_plans.get(&id)?.receipt.as_ref().unwrap();
        if *applied != mask
            && ["include_only", "exclude_ids", "exclude_patterns"]
                .iter()
                .any(|k| args.get(k).is_some())
        {
            return Err("already applied with a different selection; preview again".into());
        }
        let mut out = render(&report.rows, &manifest, &id, format, offset, limit, true);
        if let Json::Obj(v) = &mut out {
            let skipped = report
                .rows
                .iter()
                .filter(|r| !matches!(r.status.as_deref(), Some("trashed" | "removed")))
                .count();
            v.push(("skipped_or_partial".into(), Json::from(skipped)));
            if let Some(n) = report.free_delta {
                v.push(("observed_free_delta_mb".into(), wire::free_delta_mb(n)));
            }
        }
        Ok(out)
    }
}
