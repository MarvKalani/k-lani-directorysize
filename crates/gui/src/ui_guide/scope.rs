//! A read-only projection of the scan. The expert tree and its hard-link ownership stay intact.
use super::*;
use dirsize_core::{
    cleanup::safety,
    exclude::{ExcludeEntry, ExcludeSet},
    explain,
};
use std::path::Path;

#[derive(Default)]
pub(super) struct Scope {
    excluded: Vec<ExcludeEntry>,
    ignored: Vec<PathBuf>,
    hide_managed: bool,
    visible: Vec<bool>,
    // Only the ancestors of hidden entries need corrected totals.
    removed: HashMap<NodeId, (u64, u32)>,
    pub blocked_root: bool,
}

fn system(path: &Path) -> bool {
    explain::managed_folder(path).is_some()
        || [
            "/dev", "/proc", "/sys", "/boot", "/run", "/snap", "/lib32", "/libx32",
        ]
        .iter()
        .any(|p| path.starts_with(p))
}

impl Scope {
    pub fn current(&self, settings: &AppSettings) -> bool {
        self.excluded == settings.scan_excludes
            && self.ignored == settings.cleanup_ignored
            && self.hide_managed == settings.hide_managed_cleanup
    }

    pub fn build(store: &TreeStore, settings: &AppSettings) -> Self {
        let rules = ExcludeSet::new(&settings.scan_excludes);
        let root = store
            .root_path()
            .canonicalize()
            .unwrap_or_else(|_| store.root_path().to_owned());
        let hide = settings.hide_managed_cleanup;
        let mut ignored: HashSet<PathBuf> = settings.cleanup_ignored.iter().cloned().collect();
        if let Some(trash) = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| dirsize_core::cleanup::user_home().map(|p| p.join(".local/share")))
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
                .any(|p| rules.matches(p) || settings.cleanup_ignored.iter().any(|d| p == d));
        let mut result = Self {
            excluded: settings.scan_excludes.clone(),
            ignored: settings.cleanup_ignored.clone(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use dirsize_core::{
        exclude::{ExcludeEntry, ExcludeKind},
        temp_dir::TempDir,
    };
    use std::fs;

    #[test]
    fn hidden_descendants_are_subtracted_once_and_never_fill_the_top_list() {
        let d = TempDir::new().unwrap();
        let base = d.path();
        for (path, size) in [
            ("mixed/visible.jpg", 8192),
            ("mixed/omit/large.jpg", 262144),
            ("mixed/.git/blob", 131072),
            ("all-hidden/.ssh/key", 32768),
            ("manual/large.bin", 65536),
            ("pagefile.sys", 16384),
            ("nested/steamapps/name", 65536),
        ] {
            let p = base.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, vec![42u8; size]).unwrap();
        }
        let store = dirsize_scanner::scan_path(base, &Default::default())
            .unwrap()
            .store;
        let id = |name: &str| store.find_node_by_path(&base.join(name)).unwrap();
        let before = store.root().allocated_size;
        let mut settings = AppSettings::default();
        settings
            .scan_excludes
            .push(ExcludeEntry::new(ExcludeKind::Manual, "om*").unwrap());
        settings.cleanup_ignored.push(base.join("manual"));
        let view = Scope::build(&store, &settings);
        for p in [
            "mixed/omit",
            "mixed/omit/large.jpg",
            "mixed/.git",
            "all-hidden",
            "manual/large.bin",
            "pagefile.sys",
            "nested",
        ] {
            assert!(!view.contains(id(p)), "{p}");
        }
        let mut top = overview::Overview::default();
        top.files = true;
        top.update(&store, NodeId::ROOT, &view);
        assert_eq!(top.rows, [id("mixed/visible.jpg")]);
        assert!(!view.complete(id("mixed")));
        let expected = store.get(id("mixed")).unwrap().allocated_size
            - store.get(id("mixed/omit")).unwrap().allocated_size
            - store.get(id("mixed/.git")).unwrap().allocated_size;
        assert_eq!(view.totals(&store, id("mixed")), (expected, 1));
        assert_eq!(view.totals(&store, NodeId::ROOT).1, 1);
        assert_eq!(store.root().allocated_size, before);
        settings.cleanup_ignored.clear();
        assert!(!view.current(&settings));
        assert!(Scope::build(&store, &settings).contains(id("manual/large.bin")));
        settings.cleanup_ignored.push(base.to_path_buf());
        assert!(Scope::build(&store, &settings).blocked_root);
    }

    #[cfg(unix)]
    #[test]
    fn file_with_an_excluded_alias_does_not_inflate_savings() {
        let tmp = TempDir::new().unwrap();
        let d = tmp.path();
        fs::create_dir(d.join("keep")).unwrap();
        fs::write(d.join("visible"), vec![2u8; 65536]).unwrap();
        fs::hard_link(d.join("visible"), d.join("keep/link")).unwrap();
        let store = dirsize_scanner::scan_path(d, &Default::default())
            .unwrap()
            .store;
        let mut settings = AppSettings::default();
        settings.cleanup_ignored.push(d.join("keep"));
        let view = Scope::build(&store, &settings);
        assert_eq!(view.totals(&store, NodeId::ROOT), (0, 0));
    }

    #[test]
    fn operating_system_roots_are_hidden_by_default() {
        assert!(system(Path::new("/usr/lib")));
        assert!(system(Path::new(r"C:\Windows\System32")));
        assert!(system(Path::new(r"C:\Program Files\Vendor")));
        assert!(!system(Path::new("/home/test/Windows")));
    }
}
