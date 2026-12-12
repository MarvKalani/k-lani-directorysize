//! Sammelkorb: Einträge, die der Nutzer zum Löschen vorgemerkt hat.
//!
//! Gespeichert werden Pfade statt `NodeId`s, damit der Korb Neu-Scans, Tab-Wechsel und
//! Navigation übersteht. Ein vorgemerkter Ordner deckt alles darunter ab: Kinder werden beim
//! Vormerken des Ordners aus dem Korb genommen und nicht doppelt gezählt.

use dirsize_core::NodeId;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BasketEntry {
    pub path: PathBuf,
    pub original: Option<dirsize_core::snapshot::Stamp>,
    /// Belegte Größe; wird aus dem aktuellen Scan nachgeführt, solange der Pfad darin liegt.
    pub bytes: u64,
    pub is_dir: bool,
    /// Knoten im aktuell angezeigten Scan; `None`, wenn der Pfad dort nicht vorkommt.
    /// Wird beim Abgleich mit dem Scan gesetzt, nur über ihn wird gelöscht.
    pub node: Option<NodeId>,
}

impl BasketEntry {
    pub fn new(path: PathBuf, bytes: u64, is_dir: bool) -> Self {
        Self {
            original: dirsize_core::snapshot::stamp(&path).ok(),
            path,
            bytes,
            is_dir,
            node: None,
        }
    }
}

/// Ergebnis von [`Basket::toggle_all`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ToggleOutcome {
    /// `added` Einträge neu vorgemerkt, `covered` lagen schon in einem vorgemerkten Ordner.
    Added { added: usize, covered: usize },
    /// Alle Einträge waren vorgemerkt und wurden aus dem Korb genommen.
    Removed(usize),
}

/// Wie ein Pfad zum Korb steht.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BasketMark {
    None,
    /// Der Pfad selbst ist vorgemerkt.
    Exact,
    /// Ein übergeordneter Ordner ist vorgemerkt.
    Covered,
}

#[derive(Default, Debug)]
pub struct Basket {
    entries: Vec<BasketEntry>,
}

impl Basket {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self) -> &[BasketEntry] {
        &self.entries
    }

    pub fn entries_mut(&mut self) -> &mut [BasketEntry] {
        &mut self.entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries
            .iter()
            .fold(0u64, |acc, e| acc.saturating_add(e.bytes))
    }

    pub fn mark(&self, path: &Path) -> BasketMark {
        let mut covered = false;
        for e in &self.entries {
            if e.path == path {
                return BasketMark::Exact;
            }
            if path.starts_with(&e.path) {
                covered = true;
            }
        }
        if covered {
            BasketMark::Covered
        } else {
            BasketMark::None
        }
    }

    /// Merkt einen Eintrag vor. Liefert `false`, wenn er (oder ein Ordner darüber) schon drin ist.
    pub fn add(&mut self, entry: BasketEntry) -> bool {
        if self.mark(&entry.path) != BasketMark::None {
            return false;
        }
        // Ein Ordner ersetzt bereits vorgemerkte Einträge darunter.
        self.entries.retain(|e| !e.path.starts_with(&entry.path));
        self.entries.push(entry);
        true
    }

    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.path != path);
        self.entries.len() != before
    }

    /// Schaltet eine Auswahl um: Sind alle genau so vorgemerkt, werden sie entfernt,
    /// sonst werden alle hinzugefügt.
    pub fn toggle_all(&mut self, items: Vec<BasketEntry>) -> ToggleOutcome {
        if !items.is_empty()
            && items
                .iter()
                .all(|it| self.mark(&it.path) == BasketMark::Exact)
        {
            let n = items.iter().filter(|it| self.remove(&it.path)).count();
            return ToggleOutcome::Removed(n);
        }
        let mut added = 0;
        let mut covered = 0;
        for it in items {
            if self.add(it) {
                added += 1;
            } else {
                covered += 1;
            }
        }
        ToggleOutcome::Added { added, covered }
    }

    pub fn retain(&mut self, f: impl FnMut(&BasketEntry) -> bool) {
        self.entries.retain(f);
    }

    /// Größte Einträge zuerst.
    pub fn sort_by_size(&mut self) {
        self.entries.sort_by_key(|e| std::cmp::Reverse(e.bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(p: &str, bytes: u64, is_dir: bool) -> BasketEntry {
        BasketEntry::new(PathBuf::from(p), bytes, is_dir)
    }

    #[test]
    fn add_and_total() {
        let mut b = Basket::default();
        assert!(b.add(entry("/a/file.bin", 10, false)));
        assert!(b.add(entry("/b", 32, true)));
        assert_eq!(b.len(), 2);
        assert_eq!(b.total_bytes(), 42);
        assert!(!b.add(entry("/a/file.bin", 10, false)), "kein Duplikat");
    }

    #[test]
    fn folder_replaces_children_and_covers_new_ones() {
        let mut b = Basket::default();
        b.add(entry("/p/target/debug/x", 5, false));
        b.add(entry("/p/target/release", 7, true));
        b.add(entry("/p/src/main.rs", 1, false));
        assert!(b.add(entry("/p/target", 100, true)));
        let paths: Vec<_> = b.entries().iter().map(|e| e.path.clone()).collect();
        assert_eq!(
            paths,
            vec![PathBuf::from("/p/src/main.rs"), PathBuf::from("/p/target")]
        );
        assert_eq!(b.total_bytes(), 101, "Kinder nicht doppelt gezählt");
        assert!(
            !b.add(entry("/p/target/debug", 50, true)),
            "liegt im Ordner"
        );
        assert_eq!(b.mark(Path::new("/p/target/debug")), BasketMark::Covered);
        assert_eq!(b.mark(Path::new("/p/target")), BasketMark::Exact);
    }

    #[test]
    fn prefix_is_component_based() {
        let mut b = Basket::default();
        b.add(entry("/p/target", 1, true));
        assert_eq!(b.mark(Path::new("/p/target2")), BasketMark::None);
        assert_eq!(b.mark(Path::new("/p/targetx/a")), BasketMark::None);
    }

    #[test]
    fn toggle_all_adds_then_removes() {
        let mut b = Basket::default();
        let sel = vec![entry("/a", 1, true), entry("/b", 2, false)];
        assert_eq!(
            b.toggle_all(sel.clone()),
            ToggleOutcome::Added {
                added: 2,
                covered: 0
            }
        );
        assert_eq!(b.toggle_all(sel), ToggleOutcome::Removed(2));
        assert!(b.is_empty());
    }

    #[test]
    fn toggle_mixed_selection_adds_missing() {
        let mut b = Basket::default();
        b.add(entry("/a", 1, true));
        let out = b.toggle_all(vec![entry("/a", 1, true), entry("/b", 2, false)]);
        assert_eq!(
            out,
            ToggleOutcome::Added {
                added: 1,
                covered: 1
            }
        );
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn toggle_covered_child_does_not_remove_parent() {
        let mut b = Basket::default();
        b.add(entry("/a", 10, true));
        let out = b.toggle_all(vec![entry("/a/x", 1, false)]);
        assert_eq!(
            out,
            ToggleOutcome::Added {
                added: 0,
                covered: 1
            }
        );
        assert_eq!(b.mark(Path::new("/a")), BasketMark::Exact);
    }

    #[test]
    fn sort_by_size_largest_first() {
        let mut b = Basket::default();
        b.add(entry("/s", 1, false));
        b.add(entry("/l", 100, false));
        b.add(entry("/m", 10, false));
        b.sort_by_size();
        let sizes: Vec<u64> = b.entries().iter().map(|e| e.bytes).collect();
        assert_eq!(sizes, vec![100, 10, 1]);
    }
}
