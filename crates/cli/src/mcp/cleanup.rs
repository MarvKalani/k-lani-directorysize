//! Session-local, immutable cleanup manifests. Discovery sends only a tool schema.
mod bins;
mod wire;
use dirsize_core::snapshot;
pub(super) use wire::definition;
use wire::render;

use super::*;
use bins::Bin;
use snapshot::{capture, stamp, Entry, Stamp};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

const MAX_PLANS: usize = 4;
const MAX_ENTRIES: usize = 1_000_000;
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
    fn get(&self, id: &str) -> Result<&Plan, String> {
        self.items
            .iter()
            .find(|(k, _)| k == id)
            .map(|p| &p.1)
            .ok_or_else(|| "unknown or expired plan_id; preview again".into())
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
        let mut selected_bytes = 0u64;
        for (i, e) in u.entries.iter().enumerate().rev() {
            if result[u.first + i - 1] {
                selected_bytes = selected_bytes.saturating_add(e.stamp.bytes);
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
fn row(u: &Unit, i: usize, selected: &[bool]) -> Option<Row> {
    let mut bytes = 0u64;
    let mut count = 0;
    for j in i..u.entries[i].end {
        if selected[u.first + j - 1] {
            bytes = bytes.saturating_add(u.entries[j].stamp.bytes);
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

fn cargo_target(path: &Path) -> bool {
    let regular = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && !m.is_symlink());
    path.file_name().is_some_and(|n| n == "target")
        && path
            .parent()
            .is_some_and(|p| regular(&p.join("Cargo.toml")))
        && (regular(&path.join(".rustc_info.json")) || dirsize_core::cleanup::cargo_cache_tag(path))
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
        let mut items = Vec::new();
        let mut unavailable = 0;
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
                    if rules.matches(&dir)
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
                        && cargo_target(&dir)
                    {
                        let rel = dir.strip_prefix(&path).map_err(|_| "invalid scan path")?;
                        let rel = if rel.as_os_str().is_empty() {
                            PathBuf::from(".")
                        } else {
                            rel.to_owned()
                        };
                        items.push((dir, rel, None, None));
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
        let mut len = 0;
        let mut names = HashSet::new();
        for (path, mut display, bin, sidecar) in items {
            if len >= MAX_ENTRIES {
                return Err("plan too large; choose a smaller scope".into());
            }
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
            let entries = match capture(&path, MAX_ENTRIES - len, &mounts) {
                Ok(v) => v,
                Err(e) if e.to_string() == "plan capacity exceeded" => return Err(e.to_string()),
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
        })
    }
}

/// Guard each unlink with the private snapshot. Directory times change as children
/// are removed; the original identity must still match and rmdir requires emptiness.
struct Guard<'a> {
    unit: &'a Unit,
    indices: BTreeMap<&'a Path, usize>,
    selected: &'a [bool],
    current: usize,
    removed: usize,
    bytes: u64,
}
impl dirsize_core::DeleteProgress for Guard<'_> {
    fn before(&mut self, path: &Path) -> Result<(), dirsize_core::CoreError> {
        let check = || -> Option<usize> {
            let rel = path.strip_prefix(&self.unit.path).ok()?;
            let i = *self.indices.get(rel)?;
            let expected = &self.unit.entries[i].stamp;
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
        Ok(())
    }
    fn removed(&mut self) {
        self.removed += 1;
        self.bytes = self
            .bytes
            .saturating_add(self.unit.entries[self.current].stamp.bytes);
    }
}

impl Server {
    fn apply_unit(
        &mut self,
        unit: &Unit,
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
            || kind == Kind::Cargo && !cargo_target(path)
        {
            return result;
        }
        if !capture(path, unit.entries.len(), mounts).is_ok_and(|new| new == unit.entries) {
            return result;
        }
        let mut guard = Guard {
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
            if !allowed_path(self, &p) || !stamp(&p).is_ok_and(|s| s == e.stamp) {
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
                                        && a.stamp == b.stamp
                                })
                        })
                    {
                        failed = true;
                        break;
                    }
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
                    let bytes = unit.entries[i..e.end]
                        .iter()
                        .map(|e| e.stamp.bytes)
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
        // Compare free space once per affected volume. Other system activity can affect this number.
        let mut volumes = BTreeMap::new();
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
                rows.push(self.apply_unit(u, m.kind, selected, &mounts));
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
        Ok(Report { rows, free_delta })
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
            let mut rows = Vec::new();
            for u in &manifest.units {
                if let Some(parent) = expand {
                    if (u.first..u.first + u.entries.len()).contains(&parent) {
                        let p = parent - u.first;
                        let mut i = p + 1;
                        while i < u.entries[p].end {
                            if let Some(r) = row(u, i, &mask) {
                                rows.push(r);
                            }
                            i = u.entries[i].end;
                        }
                    }
                } else if let Some(r) = row(u, 0, &mask) {
                    rows.push(r);
                }
            }
            rows.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
            let mut out = render(&rows, &manifest, &id, format, offset, limit, false);
            if let Some(parent) = expand {
                let whole: Vec<_> = manifest
                    .units
                    .iter()
                    .filter_map(|u| row(u, 0, &mask))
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
            Kind::Cargo if !self.allow_trash => {
                return Err("applying cargo cleanup requires --allow-trash".into())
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
