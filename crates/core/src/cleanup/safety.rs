//! Conservative, shared cleanup policy. A cache tag is a hint, never a deletion grant.
use super::*;
use std::fs::{self, File};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Rebuild,
    Review,
    Protected,
}

impl Risk {
    pub fn label(self, de: bool) -> &'static str {
        match (self, de) {
            (Self::Low, true) => "Risikoarm",
            (Self::Low, false) => "Low risk",
            (Self::Rebuild, true) => "Neu erzeugbar",
            (Self::Rebuild, false) => "Rebuildable",
            (Self::Review, true) => "Einzeln prüfen",
            (Self::Review, false) => "Review individually",
            (Self::Protected, true) => "Geschützt",
            (Self::Protected, false) => "Protected",
        }
    }
}

pub fn protected_path(path: &Path) -> bool {
    path.components().any(|c| {
        let n = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        matches!(
            n.as_str(),
            "backup"
                | "backups"
                | "sicherung"
                | "sicherungen"
                | "snapshot"
                | "snapshots"
                | ".snapshots"
                | "backups.backupdb"
                | ".git"
                | ".hg"
                | ".svn"
                | ".ssh"
                | ".gnupg"
                | ".aws"
                | ".kube"
                | ".trash"
                | ".trashes"
                | "$recycle.bin"
        ) || n.starts_with("directorysize-backup-")
            || n.starts_with(".trash-")
            || ["backup-", "sicherung-", "backup_", "sicherung_"]
                .iter()
                .any(|p| n.starts_with(p))
    })
}

/// An open descriptor or executable is a veto, not proof of idleness when absent.
#[derive(Default)]
pub struct Activity(Vec<PathBuf>);
impl Activity {
    pub fn current() -> Self {
        #[cfg(target_os = "linux")]
        {
            let mut paths = Vec::new();
            if let Ok(procs) = fs::read_dir("/proc") {
                for p in procs
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
                {
                    let pid = p.path();
                    let Ok(fds) = fs::read_dir(pid.join("fd")) else {
                        continue;
                    };
                    for link in fds
                        .flatten()
                        .map(|f| f.path())
                        .chain([pid.join("exe"), pid.join("cwd")])
                    {
                        if let Ok(path) = fs::read_link(link) {
                            if path.is_absolute() {
                                paths.push(path);
                            }
                        }
                    }
                }
            }
            paths.sort_unstable();
            paths.dedup();
            Self(paths)
        }
        #[cfg(not(target_os = "linux"))]
        Self::default()
    }
    pub fn busy(&self, dir: &Path) -> bool {
        let at = self.0.partition_point(|p| p.as_path() < dir);
        self.0.get(at).is_some_and(|p| p.starts_with(dir))
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn cargo_root(path: &Path) -> bool {
    let regular = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && !m.is_symlink());
    path.file_name().is_some_and(|n| n == "target")
        && path
            .parent()
            .is_some_and(|p| regular(&p.join("Cargo.toml")))
        && (regular(&path.join(".rustc_info.json")) || cargo_cache_tag(path))
}

/// Relative to a Cargo target, only these two incremental cache layouts qualify.
pub fn cache_target(cache: &Path) -> Option<&Path> {
    let profile = cache.parent()?;
    if cache.file_name()? != "incremental" || !profile_name(profile.file_name()?.to_str()?) {
        return None;
    }
    let parent = profile.parent()?;
    let target = if triple(parent.file_name()?.to_str()?) {
        parent.parent()?
    } else {
        parent
    };
    (target.file_name()? == "target").then_some(target)
}

pub fn cache_lock(cache: &Path, activity: &Activity) -> Option<File> {
    let target = cache_target(cache)?;
    let profile = cache.parent()?;
    if protected_path(cache) || activity.busy(profile) || !cargo_root(target) {
        return None;
    }
    idle_lock(profile)
}

/// Retain a shared lock while applying a plan. Never create or truncate Cargo's lock file.
fn idle_lock(profile: &Path) -> Option<File> {
    let p = profile.join(".cargo-lock");
    if !fs::symlink_metadata(&p).ok()?.is_file() {
        return None;
    }
    let file = File::open(p).ok()?;
    file.try_lock_shared().ok()?;
    Some(file)
}

pub fn profile_name(name: &str) -> bool {
    matches!(name, "debug" | "release")
}
pub fn triple(name: &str) -> bool {
    name.split('-').count() >= 3
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

/// Accept only the rustc cache layout. Unknown formats must be reviewed after a compiler change.
/// Depth 1 is a crate, 2 a session directory or its lock, 3 a compiler output.
fn compiler_entry(depth: usize, name: &str, dir: bool) -> bool {
    let token = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    match (depth, dir) {
        (1, true) => name
            .rsplit_once('-')
            .is_some_and(|(krate, id)| !krate.is_empty() && id.len() == 13 && token(id)),
        (2, _) => {
            let Some(key) = name.strip_prefix("s-") else {
                return false;
            };
            let key = if dir {
                key
            } else {
                let Some(k) = key.strip_suffix(".lock") else {
                    return false;
                };
                k
            };
            let parts = key.split('-');
            parts.clone().count() == (if dir { 3 } else { 2 }) && parts.into_iter().all(token)
        }
        (3, false) => {
            matches!(
                name,
                "dep-graph.part.bin"
                    | "dep-graph.bin"
                    | "work-products.bin"
                    | "query-cache.bin"
                    | "thin-lto-past-keys.bin"
                    | "metadata.rmeta"
            ) || name.split_once('.').is_some_and(|(id, ext)| {
                id.len() == 25
                    && token(id)
                    && matches!(ext, "o" | "dwo" | "bc" | "pre-lto.bc" | "obj")
            })
        }
        _ => false,
    }
}

#[derive(Default)]
pub struct CacheCheck {
    newest: i64,
    graph: bool,
    unknown: bool,
}
impl CacheCheck {
    pub fn observe(&mut self, depth: usize, name: &str, dir: bool, mtime: i64) {
        self.newest = self.newest.max(mtime);
        if depth == 0 {
            return;
        }
        self.graph |= depth == 3 && name == "dep-graph.bin";
        self.unknown |= !compiler_entry(depth, name, dir);
    }
    pub fn result(&self, now: i64) -> Risk {
        if self.unknown || !self.graph || self.newest <= 0 {
            Risk::Review
        } else if now.saturating_sub(self.newest) < DAY {
            Risk::Rebuild
        } else {
            Risk::Low
        }
    }
}

pub(super) fn profiles(store: &TreeStore, root: NodeId) -> Vec<NodeId> {
    let mut result = Vec::new();
    for child in store.children(root) {
        if !store
            .get(child)
            .is_some_and(|n| n.is_dir() && !n.is_symlink() && !n.has_error())
        {
            continue;
        }
        let name = store.name_lossy(child);
        if profile_name(&name) {
            result.push(child);
        } else if triple(&name) {
            result.extend(store.children(child).filter(|id| {
                profile_name(&store.name_lossy(*id))
                    && store
                        .get(*id)
                        .is_some_and(|n| n.is_dir() && !n.has_error() && !n.is_symlink())
            }));
        }
    }
    result
}

pub(super) fn rust_risk(store: &TreeStore, cache: NodeId, now: i64, activity: &Activity) -> Risk {
    let path = store.full_path(cache);
    if cache_lock(&path, activity).is_none() {
        return Risk::Protected;
    }
    let mut check = CacheCheck::default();
    let mut stack = vec![(cache, 0)];
    while let Some((id, level)) = stack.pop() {
        let Some(n) = store.get(id) else {
            return Risk::Protected;
        };
        if n.is_symlink() || n.is_deleted() || n.has_error() || store.is_excluded(id) {
            return Risk::Protected;
        }
        check.observe(level, &store.name_lossy(id), n.is_dir(), n.mtime_secs);
        if n.is_dir() {
            stack.extend(store.children(id).map(|child| (child, level + 1)));
        }
    }
    check.result(now)
}

pub(super) fn risk(
    store: &TreeStore,
    id: NodeId,
    rule: &Rule,
    last: i64,
    now: i64,
    activity: &Activity,
) -> Risk {
    let path = store.full_path(id);
    if protected_path(&path) || activity.busy(&path) {
        return Risk::Protected;
    }
    match rule.matcher {
        Matcher::RustTarget => rust_risk(store, id, now, activity),
        Matcher::CacheDirTag => {
            let font = path.ends_with("var/cache/fontconfig");
            let pytest = path.ends_with(".pytest_cache");
            if !(font || pytest) {
                return Risk::Review;
            }
            let mut stack = vec![id];
            while let Some(child) = stack.pop() {
                let Some(n) = store.get(child) else {
                    return Risk::Protected;
                };
                if n.has_error() || store.is_excluded(child) || n.is_symlink() {
                    return Risk::Protected;
                }
                if child != id {
                    let name = store.name_lossy(child);
                    let ok = if font {
                        !n.is_dir()
                            && (name == "CACHEDIR.TAG"
                                || name.split_once('-').is_some_and(|(hash, suffix)| {
                                    hash.len() == 32
                                        && hash.bytes().all(|c| c.is_ascii_hexdigit())
                                        && suffix.starts_with("le64.cache-")
                                        && suffix[11..].parse::<u32>().is_ok()
                                }))
                    } else {
                        matches!(
                            store
                                .full_path(child)
                                .strip_prefix(&path)
                                .ok()
                                .and_then(Path::to_str),
                            Some(
                                "CACHEDIR.TAG"
                                    | ".gitignore"
                                    | "README.md"
                                    | "v"
                                    | "v/cache"
                                    | "v/cache/nodeids"
                                    | "v/cache/lastfailed"
                                    | "v/cache/stepwise"
                            )
                        )
                    };
                    if !ok {
                        return Risk::Review;
                    }
                }
                stack.extend(store.children(child));
            }
            if last > 0 && now.saturating_sub(last) >= DAY {
                Risk::Low
            } else {
                Risk::Rebuild
            }
        }
        Matcher::DirWithSibling { .. } | Matcher::DirContaining { .. } => Risk::Rebuild,
        _ => Risk::Review,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_marker_is_never_sufficient() {
        let mut state = CacheCheck::default();
        assert_eq!(state.result(200000), Risk::Review);
        state.observe(1, "demo-abcdef0123456", true, 1);
        state.observe(2, "s-abc-abc-xyz", true, 1);
        state.observe(3, "dep-graph.bin", false, 1);
        state.observe(3, "0123456789abcdefghijklmno.pre-lto.bc", false, 1);
        assert_eq!(state.result(DAY), Risk::Rebuild);
        assert_eq!(state.result(DAY + 1), Risk::Low);
        state.observe(3, "installation.toml", false, 1);
        assert_eq!(state.result(DAY + 1), Risk::Review);
        for file in [
            "app.exe",
            "profile.ini",
            "secret.key",
            "data.db",
            "file.pdf",
            "demo.xml",
            "custom.bin",
        ] {
            assert!(!compiler_entry(3, file, false));
        }
    }
    #[test]
    fn backup_names_are_components() {
        for p in [
            "/d/Backup/a",
            "/d/Sicherungen/foo",
            "/d/.snapshots/xyz",
            "/d/backup-2026/cache",
        ] {
            assert!(protected_path(Path::new(p)));
        }
        assert!(!protected_path(Path::new("/d/normal/no-backup-needed")));
    }
}
