//! Only remove entries from the scan the user saw. Recheck after a pause,
//! including when an entry was replaced while the directory was being walked.
use dirsize_core::{
    snapshot::{self, Stamp},
    CoreError, DeleteProgress, NodeId, TreeStore,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(super) struct CheckedDelete<'a> {
    expected: HashMap<PathBuf, Stamp>,
    _cargo_guard: Option<std::fs::File>,
    progress: Option<&'a mut dyn DeleteProgress>,
    whole_tree: bool,
}

fn changed(path: &Path) -> CoreError {
    CoreError::Io(format!("Auswahl geändert oder unvollständig, erneut scannen / Selection changed or incomplete, rescan: {}",path.display()))
}

impl<'a> CheckedDelete<'a> {
    pub fn prepare(
        store: &TreeStore,
        id: NodeId,
        whole_tree: bool,
        mut progress: Option<&'a mut dyn DeleteProgress>,
    ) -> Result<Self, CoreError> {
        let target = store.full_path(id);
        dirsize_core::validate_safe_delete_path(&target)?;
        let root = store
            .root_path()
            .canonicalize()
            .map_err(|_| changed(&target))?;
        let path = std::path::absolute(&target).map_err(|_| changed(&target))?;
        let rel = target
            .strip_prefix(store.root_path())
            .map_err(|_| changed(&target))?;
        let parent = path
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .ok_or_else(|| changed(&target))?;
        if parent.join(path.file_name().ok_or_else(|| changed(&target))?) != root.join(rel) {
            return Err(changed(&target));
        }
        // An idle cache may have become active since the user reviewed it.
        use dirsize_core::cleanup::safety;
        let cargo_guard = if safety::cache_target(&path).is_some() {
            Some(
                safety::cache_lock(&path, &safety::Activity::current())
                    .ok_or_else(|| changed(&path))?,
            )
        } else {
            None
        };
        let mut expected = HashMap::new();
        let volume = snapshot::stamp(&path).map_err(|_| changed(&path))?.volume;
        let mut stack = vec![(id, path)];
        while let Some((id, path)) = stack.pop() {
            if let Some(observer) = progress.as_deref_mut() {
                observer.before(&path)?;
            }
            let n = store.get(id).ok_or(CoreError::InvalidNode(id))?;
            let st = snapshot::stamp(&path).map_err(|_| changed(&path))?;
            if st.volume != volume
                || n.is_deleted()
                || n.has_error()
                || store.is_excluded(id)
                || n.is_dir() != st.dir
                || n.is_symlink() != st.link
            {
                return Err(changed(&path));
            }
            if st.dir {
                let mut children: HashMap<_, _> = store
                    .children(id)
                    .map(|child| (store.file_name(child), child))
                    .collect();
                for e in std::fs::read_dir(&path).map_err(|_| changed(&path))? {
                    let child = e.map_err(|_| changed(&path))?;
                    let child_id = children
                        .remove(child.file_name().as_os_str())
                        .ok_or_else(|| changed(&child.path()))?;
                    stack.push((child_id, child.path()));
                }
                if !children.is_empty() || snapshot::stamp(&path).ok().as_ref() != Some(&st) {
                    return Err(changed(&path));
                }
            } else if !st.link {
                let modified = st
                    .modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                if (!n.is_hardlink_deduped() && n.logical_size != st.len)
                    || (n.mtime_secs > 0 && n.mtime_secs != modified)
                {
                    return Err(changed(&path));
                }
            }
            expected.insert(path, st);
        }
        Ok(Self {
            _cargo_guard: cargo_guard,
            expected,
            progress,
            whole_tree,
        })
    }
}
impl DeleteProgress for CheckedDelete<'_> {
    fn before(&mut self, path: &Path) -> Result<(), CoreError> {
        if let Some(observer) = self.progress.as_deref_mut() {
            observer.before(path)?;
        }
        let path = std::path::absolute(path).map_err(|_| changed(path))?;
        // A trash move changes a whole subtree at once. The last callback
        // can have waited for a paused job, so recheck every directory too.
        if self.whole_tree && self.expected.len() > 1 {
            for (p, old) in &self.expected {
                if snapshot::stamp(p).as_ref().ok() != Some(old) {
                    return Err(changed(p));
                }
            }
        }
        let old = self.expected.get(&path).ok_or_else(|| changed(&path))?;
        let now = snapshot::stamp(&path).map_err(|_| changed(&path))?;
        if !old.same_object(&now)
            || (!old.dir && (old.len != now.len || old.modified != now.modified))
        {
            return Err(changed(&path));
        }
        Ok(())
    }
    fn removed(&mut self) {
        if let Some(observer) = self.progress.as_deref_mut() {
            observer.removed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, ScanOptions, ViewModel};
    use dirsize_core::{temp_dir::TempDir, DeleteMode};
    use std::fs;

    fn scan(root: &Path) -> (ViewModel, NodeId) {
        let mut vm = ViewModel::default();
        vm.set_audit_log_enabled(false);
        vm.dispatch(Command::ScanSync {
            path: root.to_owned(),
            options: ScanOptions::default(),
        })
        .unwrap();
        let id = vm
            .store()
            .unwrap()
            .find_node_by_path(&root.join("selected"))
            .unwrap();
        (vm, id)
    }

    #[test]
    fn newly_added_files_stop_removal_before_the_first_change() {
        let d = TempDir::new().unwrap();
        let folder = d.path().join("selected");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("known"), b"1").unwrap();
        let (mut vm, id) = scan(d.path());
        fs::write(folder.join("late"), b"late").unwrap();
        for mode in [DeleteMode::Permanent, DeleteMode::Trash] {
            assert!(vm.dispatch(Command::DeleteNode { id, mode }).is_err());
            assert!(folder.join("known").exists() && folder.join("late").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn redirected_parent_cannot_escape_the_scan() {
        let d = TempDir::new().unwrap();
        let root = d.path().join("tree");
        let parent = root.join("selected");
        fs::create_dir_all(&parent).unwrap();
        let file = parent.join("file");
        fs::write(&file, b"KEEP").unwrap();
        let (mut vm, _) = scan(&root);
        let id = vm.store().unwrap().find_node_by_path(&file).unwrap();
        fs::rename(&parent, d.path().join("outside")).unwrap();
        std::os::unix::fs::symlink(d.path().join("outside"), parent).unwrap();
        assert!(vm
            .dispatch(Command::DeleteNode {
                id,
                mode: DeleteMode::Permanent
            })
            .is_err());
        assert_eq!(fs::read(&file).unwrap(), b"KEEP");
    }

    #[test]
    fn replacement_during_pause_is_not_deleted() {
        struct ReplaceOnResume(usize);
        impl DeleteProgress for ReplaceOnResume {
            fn before(&mut self, path: &Path) -> Result<(), CoreError> {
                self.0 += 1;
                if self.0 == 2 {
                    fs::rename(path, path.with_extension("old")).unwrap();
                    fs::write(path, b"NEW").unwrap();
                }
                Ok(())
            }
            fn removed(&mut self) {
                panic!("wrong file deleted");
            }
        }
        let d = TempDir::new().unwrap();
        let p = d.path().join("selected");
        fs::write(&p, b"OLD").unwrap();
        let (mut vm, id) = scan(d.path());
        assert!(vm
            .delete_node(id, DeleteMode::Permanent, Some(&mut ReplaceOnResume(0)))
            .is_err());
        assert_eq!(fs::read(p).unwrap(), b"NEW");
    }
}

#[cfg(test)]
mod mutation_tests {
    use super::*;
    use crate::{Command, ScanOptions, ViewModel};
    use dirsize_core::{temp_dir::TempDir, DeleteMode};
    use std::fs;

    #[test]
    fn late_child_is_not_removed_even_after_validation() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let dir = root.join("selected");
        fs::create_dir_all(dir.join("nested")).unwrap();
        fs::write(dir.join("nested/old"), "old").unwrap();
        let mut vm = ViewModel::default();
        vm.dispatch(Command::ScanSync {
            path: root.to_owned(),
            options: ScanOptions::default(),
        })
        .unwrap();
        let store = vm.store().unwrap();
        let id = store.find_node_by_path(&dir).unwrap();
        let mut checked = CheckedDelete::prepare(store, id, true, None).unwrap();
        fs::write(dir.join("nested/unseen"), "keep").unwrap();
        assert!(checked.before(&dir).is_err());
        assert!(checked.before(&dir.join("nested/unseen")).is_err());
    }

    #[test]
    fn excluded_subtree_blocks_permanent_delete() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("selected");
        fs::create_dir_all(dir.join("never-delete")).unwrap();
        fs::write(dir.join("never-delete/only-copy"), "keep").unwrap();
        let mut vm = ViewModel::default();
        vm.dispatch(Command::ScanSync {
            path: tmp.path().into(),
            options: ScanOptions::default(),
        })
        .unwrap();
        let store = vm.store.as_mut().unwrap();
        let selected = store.find_node_by_path(&dir).unwrap();
        let excluded = store.find_node_by_path(&dir.join("never-delete")).unwrap();
        store.mark_excluded(excluded);
        assert!(vm
            .dispatch(Command::DeleteNode {
                id: selected,
                mode: DeleteMode::Permanent
            })
            .is_err());
        assert_eq!(
            fs::read(dir.join("never-delete/only-copy")).unwrap(),
            b"keep"
        );
    }
}
