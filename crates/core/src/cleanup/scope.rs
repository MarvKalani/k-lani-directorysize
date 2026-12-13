//! Shared, non-mutating scope for the guided view and profile analysis.
use crate::{
    cleanup::safety,
    exclude::{ExcludeEntry, ExcludeSet},
    explain, NodeId, TreeStore,
};
use std::path::Path;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

#[derive(Default)]
pub struct Scope {
    excluded: Vec<ExcludeEntry>,
    ignored: Vec<PathBuf>,
    hide_managed: bool,
    visible: Vec<bool>,
    // Only the ancestors of hidden entries need corrected totals.
    removed: HashMap<NodeId, (u64, u32)>,
    pub blocked_root: bool,
}

pub fn system(path: &Path) -> bool {
    explain::managed_folder(path).is_some()
        || [
            "/dev", "/proc", "/sys", "/boot", "/run", "/snap", "/lib32", "/libx32",
        ]
        .iter()
        .any(|p| path.starts_with(p))
}

impl Scope {
    pub fn current(&self, exclude: &[ExcludeEntry], ignored: &[PathBuf], hide: bool) -> bool {
        self.excluded == exclude && self.ignored == ignored && self.hide_managed == hide
    }

    pub fn build(
        store: &TreeStore,
        exclude: &[ExcludeEntry],
        exceptions: &[PathBuf],
        hide: bool,
    ) -> Self {
        let rules = ExcludeSet::new(exclude);
        let root = store
            .root_path()
            .canonicalize()
            .unwrap_or_else(|_| store.root_path().to_owned());

        let mut ignored: HashSet<PathBuf> = exceptions.iter().cloned().collect();
        if let Some(trash) = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| crate::cleanup::user_home().map(|p| p.join(".local/share")))
        {
            ignored.insert(trash.join("Trash"));
        }
        let ignored_names: HashSet<_> = ignored.iter().filter_map(|p| p.file_name()).collect();
        let hidden = |p: &Path| {
            rules.matches(p)
                || (hide && system(p))
                || explain::keep_or_use_tool(p)
                || ignored.contains(p)
        };
        let blocked_root = safety::protected_path(&root)
            || root.ancestors().any(hidden)
            || store
                .root_path()
                .ancestors()
                .any(|p| rules.matches(p) || exceptions.iter().any(|d| p == d));
        let mut result = Self {
            excluded: exclude.to_owned(),
            ignored: exceptions.to_owned(),
            hide_managed: hide,
            blocked_root,
            ..Default::default()
        };
        if blocked_root {
            return result;
        }
        result.visible = vec![false; store.len()];
        result.visible[0] = true;
        let check_dirs = !rules.is_empty() || (hide && cfg!(windows));
        let mount_root = root.parent().is_none();
        // Parents always precede their children in the arena, including after a refresh.
        for i in 1..store.len() {
            let id = NodeId(i as u32);
            let n = store.get(id).unwrap();
            if n.is_deleted() || !result.contains(n.parent) {
                continue;
            }
            let name = store.file_name(id);
            let skip = n.has_error()
                || n.is_symlink()
                || store.is_excluded(id)
                || (n.is_dir() && safety::protected_name(name))
                || (((n.is_dir() && (check_dirs || (mount_root && n.parent == NodeId::ROOT)))
                    || ignored_names.contains(name)
                    || explain::needs_managed_check(name))
                    && {
                        let p = store.full_path(id);
                        let canonical = if root == store.root_path() {
                            None
                        } else {
                            p.strip_prefix(store.root_path())
                                .ok()
                                .map(|rel| root.join(rel))
                        };
                        hidden(&p) || canonical.as_deref().is_some_and(hidden)
                    });
            result.visible[i] = !skip;
        }
        // A visible alias of a file in a protected subtree cannot release that file.
        for (names, count) in store.hardlink_groups() {
            if names.len() as u64 == count && names.iter().all(|&id| result.contains(id)) {
                continue;
            }
            for &id in names {
                if result.contains(id) {
                    result.visible[id.index()] = false;
                }
            }
        }
        // Post-order: forward a subtree's excluded bytes once. If it has no
        // visible files, also omit its own directory blocks from the parent.
        for i in (1..store.len()).rev() {
            let id = NodeId(i as u32);
            let n = store.get(id).unwrap();
            if n.is_deleted() || !result.contains(n.parent) {
                continue;
            }
            let delta = if !result.visible[i] {
                (n.allocated_size, if n.is_dir() { n.file_count } else { 1 })
            } else if n.is_dir() {
                let Some(&diff) = result.removed.get(&id) else {
                    continue;
                };
                if diff.1 == n.file_count {
                    result.visible[i] = false;
                    (n.allocated_size, n.file_count)
                } else {
                    diff
                }
            } else {
                continue;
            };
            let total = result.removed.entry(n.parent).or_default();
            total.0 = total.0.saturating_add(delta.0);
            total.1 = total.1.saturating_add(delta.1);
        }
        result
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.visible.get(id.index()).copied().unwrap_or(false)
    }

    pub fn complete(&self, id: NodeId) -> bool {
        self.contains(id) && !self.removed.contains_key(&id)
    }

    pub fn totals(&self, store: &TreeStore, id: NodeId) -> (u64, u32) {
        if !self.contains(id) {
            return (0, 0);
        }
        let n = store.get(id).unwrap();
        let (bytes, files) = self.removed.get(&id).copied().unwrap_or_default();
        let remaining = if n.is_dir() {
            n.file_count.saturating_sub(files)
        } else {
            1
        };
        if remaining == 0 {
            return (0, 0);
        }
        (n.allocated_size.saturating_sub(bytes), remaining)
    }
}
