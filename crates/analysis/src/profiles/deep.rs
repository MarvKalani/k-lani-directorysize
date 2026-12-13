use super::*;
use crate::duplicates::{self, Candidates, Progress};
use dirsize_core::{
    cleanup::{safety, Risk},
    snapshot,
};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

#[derive(Default, Debug)]
pub struct Report {
    pub disks: Vec<DiskInfo>,
    pub older: Vec<(PathBuf, PathBuf)>,
    pub comparisons: usize,
    pub skipped: usize,
    pub copies: Vec<CopyGroup>,
    pub caches: Vec<Cache>,
    pub logs: Vec<LogInfo>,
    pub related: usize,
    pub observed_secs: u64,
    pub busy_caches: usize,
}
#[derive(Debug)]
pub struct CopyGroup {
    pub paths: Vec<PathBuf>,
    pub bytes: u64,
}
#[derive(Debug)]
pub struct Cache {
    pub path: PathBuf,
    pub risk: Risk,
    pub bytes: u64,
}
#[derive(Debug)]
pub struct DiskInfo {
    pub path: PathBuf,
    pub bytes: u64,
    pub logical: u64,
    pub open: bool,
}
#[derive(Debug)]
pub struct LogInfo {
    pub path: PathBuf,
    pub bytes: u64,
    pub rotated: bool,
    pub age_days: Option<u64>,
    pub open: bool,
    pub growth: u64,
}
impl LogInfo {
    /// Filename clue only. Never infer the service's configuration from it.
    pub fn debug_hint(&self) -> bool {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| {
                s.split(['.', '-', '_']).any(|token| {
                    ["debug", "trace", "verbose"]
                        .iter()
                        .any(|w| token.eq_ignore_ascii_case(w))
                })
            })
    }
    pub fn worth_checking(&self) -> bool {
        self.growth > 0
            || self.bytes >= 100 * MIB
            || (self.debug_hint() && (self.open || self.age_days == Some(0)))
    }
}
pub type ResultSet = BTreeMap<Profile, Report>;
impl Report {
    pub fn redundant(&self) -> u64 {
        self.copies.iter().map(|g| g.bytes).sum()
    }
    pub fn low(&self) -> u64 {
        self.caches
            .iter()
            .filter(|c| c.risk == Risk::Low)
            .map(|c| c.bytes)
            .sum()
    }
}

struct LogSample {
    path: PathBuf,
    rotated: bool,
}
#[derive(Default)]
struct Work {
    disks: Vec<PathBuf>,
    installers: Vec<PathBuf>,
    caches: Vec<PathBuf>,
    compare: Vec<(u64, PathBuf)>,
    logs: Vec<LogSample>,
    related: usize,
}
pub struct Job {
    root: PathBuf,
    work: BTreeMap<Profile, Work>,
    pub steps: usize,
}

impl Detection {
    /// Keep a compact work list instead of cloning the full tree for the worker.
    pub fn prepare(
        &self,
        store: &TreeStore,
        area: &Scope,
        selected: &[Profile],
    ) -> io::Result<Job> {
        if self.root != store.root_path()
            || self.generation != store.generation()
            || self.tags.len() != store.len()
        {
            return Err(io::Error::other("Scan changed"));
        }
        let mut work: BTreeMap<_, _> = selected
            .iter()
            .map(|&kind| (kind, Work::default()))
            .collect();
        let mut sizes: HashMap<(Profile, u64), Vec<NodeId>> = HashMap::new();
        let mut raw = HashMap::new();
        let mut variants = HashMap::<_, HashSet<String>>::new();
        for (i, &tag) in self.tags.iter().enumerate() {
            let Some(kind) = tag.profile() else { continue };
            let Some(w) = work.get_mut(&kind) else {
                continue;
            };
            let id = NodeId(i as u32);
            if !area.contains(id) {
                continue;
            }
            let n = store.get(id).unwrap();
            if n.is_dir() {
                if tag == Cargo
                    && store.name_bytes(id) == b"incremental"
                    && n.file_count != 0
                    && area.complete(id)
                {
                    let path = store.full_path(id);
                    if safety::cache_target(&path).is_some() {
                        w.caches.push(path);
                    }
                }
                continue;
            }
            if kind == Profile::Disks {
                w.disks.push(store.full_path(id));
                continue;
            }
            if tag == Installer {
                w.installers.push(store.full_path(id));
            }
            if kind == Profile::Logs {
                w.logs.push(LogSample {
                    path: store.full_path(id),
                    rotated: tag == Rotated,
                });
                continue;
            }
            if kind == Profile::Photos
                && (tag == Raw || any(extension(store.name_bytes(id)), &[b"jpg", b"jpeg"]))
            {
                let name = store.name_lossy(id);
                if let Some((stem, _)) = name.rsplit_once('.') {
                    *raw.entry((n.parent, stem.to_lowercase())).or_insert(0u8) |=
                        if tag == Raw { 1 } else { 2 };
                }
            }
            if tag == Gguf {
                if let Some((family, quant)) = quantization(&store.name_lossy(id)) {
                    variants.entry(family).or_default().insert(quant);
                }
            }
            if tag.compare() && n.logical_size > 0 && !n.is_hardlink_primary() {
                sizes.entry((kind, n.logical_size)).or_default().push(id);
            }
        }
        if let Some(a) = work.get_mut(&Profile::Photos) {
            a.related = raw.values().filter(|&&v| v == 3).count();
        }
        if let Some(a) = work.get_mut(&Profile::Ai) {
            a.related = variants.values().filter(|v| v.len() > 1).count();
        }
        for ((kind, len), ids) in sizes {
            if ids.len() > 1 {
                work.get_mut(&kind)
                    .unwrap()
                    .compare
                    .extend(ids.into_iter().map(|id| (len, store.full_path(id))));
            }
        }
        let steps = work
            .values()
            .map(|w| w.caches.len() + w.compare.len() + w.logs.len() + w.disks.len())
            .sum();
        Ok(Job {
            root: store.root_path().to_owned(),
            work,
            steps,
        })
    }
}

fn quantization(name: &str) -> Option<(String, String)> {
    let s = name.rsplit_once('.')?.0.to_ascii_lowercase();
    let (pos, _) = s.match_indices(['-', '.', '_']).find(|(i, _)| {
        let rest = &s[i + 1..];
        rest.starts_with("f16")
            || rest.starts_with("bf16")
            || rest
                .strip_prefix("iq")
                .or_else(|| rest.strip_prefix('q'))
                .is_some_and(|v| v.as_bytes().first().is_some_and(u8::is_ascii_digit))
    })?;
    if pos == 0 {
        return None;
    }
    Some((s[..pos].into(), s[pos + 1..].split('-').next()?.into()))
}

fn check(progress: &Progress) -> io::Result<()> {
    if progress.cancel.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

fn inspect_cache(
    path: &Path,
    activity: &safety::Activity,
    mounts: &[PathBuf],
    progress: &Progress,
) -> io::Result<Cache> {
    let _lock = safety::cache_lock(path, activity).ok_or(io::ErrorKind::WouldBlock)?;
    let entries = snapshot::capture_for_plan(path, 128 * 1024 * 1024, mounts)?;
    let mut verified = safety::CacheCheck::default();
    let mut allocation = snapshot::Reclaimable::default();
    let mut bytes = 0;
    for entry in &entries {
        check(progress)?;
        if entry.stamp.link {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let time = entry
            .stamp
            .modified
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_secs() as i64);
        verified.observe(
            entry.rel.components().count(),
            entry.rel.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            entry.stamp.dir,
            time,
        );
        bytes += allocation.add(&entry.stamp);
    }
    Ok(Cache {
        path: path.to_owned(),
        risk: verified.result(safety::now()),
        bytes,
    })
}

impl Job {
    pub fn run(self, p: &Progress) -> io::Result<ResultSet> {
        check(p)?;
        let mut reports = ResultSet::new();
        let root = self.root.canonicalize()?;
        let inside = |path: &Path| {
            let Ok(rel) = path.strip_prefix(&self.root) else {
                return false;
            };
            path.canonicalize()
                .is_ok_and(|resolved| resolved == root.join(rel))
        };
        let activity = safety::Activity::current();
        let mut samples = Vec::new();
        let started = std::time::Instant::now();
        if let Some(logs) = self.work.get(&Profile::Logs) {
            for sample in &logs.logs {
                check(p)?;
                samples.push(if inside(&sample.path) {
                    snapshot::stamp(&sample.path).ok()
                } else {
                    None
                });
            }
        }
        for (kind, w) in self.work {
            check(p)?;
            let mut out = Report {
                related: w.related,
                ..Default::default()
            };
            out.older = dirsize_core::cleanup::superseded(&w.installers);
            for path in w.disks {
                check(p)?;
                p.checked.fetch_add(1, Ordering::Relaxed);
                if inside(&path) {
                    if let Ok(info) = snapshot::file_info(&path) {
                        if !info.stamp.link && !info.stamp.dir {
                            out.disks.push(DiskInfo {
                                open: activity.busy(&path),
                                bytes: info.allocated,
                                logical: info.stamp.len,
                                path,
                            });
                            continue;
                        }
                    }
                }
                out.skipped += 1;
            }
            out.disks.sort_by_key(|d| std::cmp::Reverse(d.bytes));
            if !w.caches.is_empty() {
                let mounts = snapshot::mountpoints()?;
                for path in w.caches {
                    check(p)?;
                    if inside(&path) {
                        match inspect_cache(&path, &activity, &mounts, p) {
                            Ok(c) => out.caches.push(c),
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => out.busy_caches += 1,
                            Err(_) => {
                                check(p)?;
                                out.skipped += 1;
                            }
                        }
                    } else {
                        out.skipped += 1;
                    }
                    p.checked.fetch_add(1, Ordering::Relaxed);
                }
                out.caches.sort_by_key(|c| std::cmp::Reverse(c.bytes));
            }
            let mut stamps = HashMap::new();
            for (size, path) in w.compare {
                check(p)?;
                if inside(&path) {
                    if let Ok(info) = snapshot::file_info(&path) {
                        if !info.stamp.link
                            && !info.stamp.dir
                            && info.links == 1
                            && info.stamp.len == size
                        {
                            stamps.insert(path, info);
                            continue;
                        }
                    }
                }
                out.skipped += 1;
                p.checked.fetch_add(1, Ordering::Relaxed);
            }
            let candidates =
                Candidates::from_paths(stamps.iter().map(|(path, i)| (i.stamp.len, path.clone())));
            out.comparisons = candidates.count;
            let duplicates = duplicates::find(candidates, p)?;
            out.skipped += duplicates.skipped;
            for g in duplicates.groups {
                check(p)?;
                if g.paths
                    .iter()
                    .any(|path| snapshot::file_info(path).as_ref().ok() != stamps.get(path))
                {
                    out.skipped += g.paths.len();
                    continue;
                }
                // Keep one copy. Excluding the largest allocation gives a lower bound among
                // the observed names. Sparse files and block clones can affect actual gains.
                let mut sum = 0;
                let mut largest = 0;
                for path in &g.paths {
                    let bytes = stamps[path].allocated;
                    sum += bytes;
                    largest = largest.max(bytes);
                }
                out.copies.push(CopyGroup {
                    paths: g.paths,
                    bytes: sum - largest,
                });
            }
            out.copies.sort_by_key(|g| std::cmp::Reverse(g.bytes));
            if kind == Profile::Logs {
                while !samples.is_empty() && started.elapsed().as_secs() == 0 {
                    check(p)?;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                let current = safety::Activity::current();
                out.observed_secs = started.elapsed().as_secs();
                for (log, before) in w.logs.into_iter().zip(samples.drain(..)) {
                    check(p)?;
                    p.checked.fetch_add(1, Ordering::Relaxed);
                    let Some(before) = before else {
                        out.skipped += 1;
                        continue;
                    };
                    let Ok(after) = snapshot::file_info(&log.path) else {
                        out.skipped += 1;
                        continue;
                    };
                    if !after.stamp.same_object(&before) || after.stamp.link || after.stamp.dir {
                        out.skipped += 1;
                        continue;
                    }
                    let age_days = after
                        .stamp
                        .modified
                        .elapsed()
                        .ok()
                        .map(|t| t.as_secs() / 86400);
                    let open = activity.busy(&log.path) || current.busy(&log.path);
                    out.logs.push(LogInfo {
                        path: log.path,
                        bytes: after.allocated,
                        rotated: log.rotated,
                        age_days,
                        open,
                        growth: after.stamp.len.saturating_sub(before.len),
                    });
                }
                out.logs.sort_by_key(|l| std::cmp::Reverse(l.bytes));
            }
            reports.insert(kind, out);
        }
        check(p)?;
        Ok(reports)
    }
}
