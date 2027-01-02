//! Lists without the small stuff: rows below a minimum size are left out and summed up
//! per folder, so the sizes still add up.
use crate::{SizeMode, ViewModel, VisibleRow};
use dirsize_core::NodeId;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// What a folder holds besides its listed entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rest {
    pub entries: u64,
    pub bytes: u64,
}

#[derive(Debug, Default)]
pub struct LargeRows {
    pub rows: Arc<[VisibleRow]>,
    /// Left-out entries by parent folder; folders with nothing left out are missing.
    pub rest: HashMap<NodeId, Rest>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key {
    dir: NodeId,
    tree: bool,
    min: u64,
    keep: Option<NodeId>,
    epoch: u64,
    generation: u64,
}

pub(crate) type Cache = std::sync::Mutex<Option<(Key, Arc<LargeRows>)>>;

impl ViewModel {
    fn shown_size(&self, row: &VisibleRow) -> u64 {
        match self.size_mode {
            SizeMode::Allocated => row.allocated_size,
            SizeMode::Logical => row.logical_size,
        }
    }

    /// `keep` and the folders leading to it.
    fn kept(&self, keep: Option<NodeId>) -> HashSet<NodeId> {
        match (&self.store, keep) {
            (Some(store), Some(id)) => store.ancestors(id).into_iter().collect(),
            _ => HashSet::new(),
        }
    }

    /// Like [`ViewModel::result_rows`], but only entries of at least `min` bytes. `keep`
    /// stays listed whatever its size, so that a jump to a small file can show it.
    pub fn large_rows(
        &self,
        dir: NodeId,
        tree: bool,
        min: u64,
        keep: Option<NodeId>,
    ) -> Arc<LargeRows> {
        let key = Key {
            dir,
            tree,
            min,
            keep,
            epoch: self.rows_epoch,
            generation: self.tree_generation(),
        };
        let mut cache = self.large_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, rows)) = cache.as_ref().filter(|(k, _)| *k == key) {
            return Arc::clone(rows);
        }
        let kept = self.kept(keep);
        let mut rest: HashMap<NodeId, Rest> = HashMap::new();
        let mut rows = Vec::new();
        let mut skip_below = None;
        for row in self.result_rows(dir, tree).iter() {
            // Deeper rows are already part of the left-out folder above them.
            if skip_below.is_some_and(|depth| row.depth > depth) {
                continue;
            }
            skip_below = None;
            let size = self.shown_size(row);
            if size >= min || kept.contains(&row.id) {
                rows.push(*row);
                continue;
            }
            skip_below = Some(row.depth);
            if let Some(node) = self.store.as_ref().and_then(|s| s.get(row.id)) {
                let sum = rest.entry(node.parent).or_default();
                sum.entries += 1;
                sum.bytes = sum.bytes.saturating_add(size);
            }
        }
        let result = Arc::new(LargeRows {
            rows: rows.into(),
            rest,
        });
        *cache = Some((key, Arc::clone(&result)));
        result
    }

    /// Like [`ViewModel::nav_dir_rows`], but only folders of at least `min` bytes and the
    /// way to `keep`.
    pub fn large_nav_dir_rows(&self, min: u64, keep: NodeId) -> Vec<VisibleRow> {
        let mut rows = self.nav_dir_rows();
        let Some(store) = self.store.as_ref().filter(|_| min > 0) else {
            return rows;
        };
        let kept = self.kept(Some(keep));
        let mut skip_below = None;
        rows.retain(|row| {
            if skip_below.is_some_and(|depth| row.depth > depth) {
                return false;
            }
            let show = row.depth == 0 || self.shown_size(row) >= min || kept.contains(&row.id);
            skip_below = (!show).then_some(row.depth);
            show
        });
        for row in &mut rows {
            // No arrow on folders that would open to nothing.
            row.has_children = row.has_children
                && store.children(row.id).any(|id| {
                    store.get(id).is_some_and(|n| {
                        let size = match self.size_mode {
                            SizeMode::Allocated => n.allocated_size,
                            SizeMode::Logical => n.logical_size,
                        };
                        n.is_dir() && !n.is_deleted() && (size >= min || kept.contains(&id))
                    })
                });
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use dirsize_scanner::ScanOptions;
    use std::fs;

    #[test]
    fn small_entries_are_summed_up_and_jumps_stay_visible() {
        let base = std::env::temp_dir().join(format!("dirsize-min-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("big/tiny")).unwrap();
        fs::create_dir_all(base.join("small/sub")).unwrap();
        fs::write(base.join("big/movie"), vec![1; 900_000]).unwrap();
        fs::write(base.join("big/note"), vec![1; 5_000]).unwrap();
        fs::write(base.join("big/tiny/x"), vec![1; 6_000]).unwrap();
        fs::write(base.join("small/sub/y"), vec![1; 7_000]).unwrap();
        fs::write(base.join("z"), vec![1; 300]).unwrap();

        let mut vm = ViewModel::default();
        vm.dispatch(Command::ScanSync {
            path: base.clone(),
            options: ScanOptions::default(),
        })
        .unwrap();
        vm.dispatch(Command::SetSizeMode(SizeMode::Logical))
            .unwrap();
        vm.dispatch(Command::ExpandToDepth(3)).unwrap();
        let id = |p: &str| {
            vm.store()
                .unwrap()
                .find_node_by_path(&base.join(p))
                .unwrap()
        };
        let ids = |rows: &[VisibleRow]| rows.iter().map(|r| r.id).collect::<Vec<_>>();
        let min = 100_000;

        // Flat list: everything small counts once, folders with all they hold.
        let list = vm.large_rows(NodeId::ROOT, false, min, None);
        assert_eq!(ids(&list.rows), [id("big")]);
        let rest = list.rest[&NodeId::ROOT];
        assert_eq!((rest.entries, rest.bytes), (2, 7_300));

        // Tree: one sum per folder, nothing counted twice below `small`.
        let tree = vm.large_rows(NodeId::ROOT, true, min, None);
        assert_eq!(ids(&tree.rows), [id("big"), id("big/movie")]);
        assert_eq!(tree.rest[&NodeId::ROOT], rest);
        let inner = tree.rest[&id("big")];
        assert_eq!((inner.entries, inner.bytes), (2, 11_000));
        assert_eq!(tree.rest.len(), 2);
        assert!(Arc::ptr_eq(
            &tree,
            &vm.large_rows(NodeId::ROOT, true, min, None)
        ));

        // A jump target and the way to it stay visible and leave the sum.
        let y = id("small/sub/y");
        let jump = vm.large_rows(NodeId::ROOT, true, min, Some(y));
        for p in ["small", "small/sub", "small/sub/y"] {
            assert!(jump.rows.iter().any(|r| r.id == id(p)), "{p}");
        }
        assert_eq!(jump.rest[&NodeId::ROOT].entries, 1);

        // Folder tree on the left: no small folders, no arrow that opens to nothing.
        let nav = vm.large_nav_dir_rows(min, NodeId::ROOT);
        assert_eq!(ids(&nav), [NodeId::ROOT, id("big")]);
        assert!(nav[0].has_children && !nav[1].has_children);
        let nav = vm.large_nav_dir_rows(min, id("small/sub"));
        assert!(nav.iter().any(|r| r.id == id("small/sub")));
        assert_eq!(
            vm.large_nav_dir_rows(0, NodeId::ROOT).len(),
            vm.nav_dir_rows().len()
        );
        let _ = fs::remove_dir_all(&base);
    }
}
