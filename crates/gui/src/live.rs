//! Live refresh: notices when the open folder changes on disk (another program adds, deletes
//! or rewrites files) and tells the UI to refresh it.
//!
//! Deliberately simple and portable: a background thread lists the open folder(s) every
//! ~1.5 s and compares a fingerprint (names, sizes, mtimes of the direct entries). No OS
//! watch handles, no inotify limits, nothing to clean up; the UI thread never blocks on disk.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

/// Folders with more direct entries are not polled (too costly to list every few seconds).
const MAX_ENTRIES: usize = 20_000;
const INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Default)]
struct Slot {
    path: Option<PathBuf>,
    baseline: Option<u64>,
    changed: bool,
}

pub struct LiveWatcher {
    slots: Arc<Mutex<[Slot; 2]>>,
    enabled: Arc<AtomicBool>,
}

/// Fingerprint of a folder's direct entries (None = unreadable or too large).
pub fn fingerprint(dir: &Path) -> Option<u64> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut items: Vec<(std::ffi::OsString, u64, u64, bool)> = Vec::new();
    for e in rd.flatten() {
        if items.len() >= MAX_ENTRIES {
            return None;
        }
        let meta = e.metadata().ok();
        let (len, mtime, is_dir) = meta
            .map(|m| {
                let mt = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0);
                // Folder sizes are not meaningful; their mtime changes when entries change.
                (if m.is_dir() { 0 } else { m.len() }, mt, m.is_dir())
            })
            .unwrap_or((0, 0, false));
        items.push((e.file_name(), len, mtime, is_dir));
    }
    items.sort();
    let mut h = DefaultHasher::new();
    items.hash(&mut h);
    Some(h.finish())
}

impl LiveWatcher {
    pub fn spawn(repaint: impl Fn() + Send + 'static) -> Self {
        let slots: Arc<Mutex<[Slot; 2]>> = Arc::default();
        let enabled = Arc::new(AtomicBool::new(true));
        let (s2, e2) = (slots.clone(), enabled.clone());
        let _ = std::thread::Builder::new()
            .name("k-dirsize-live".into())
            .spawn(move || loop {
                std::thread::sleep(INTERVAL);
                if !e2.load(Ordering::Relaxed) {
                    continue;
                }
                let paths: Vec<Option<PathBuf>> = {
                    let g = s2.lock().unwrap_or_else(|p| p.into_inner());
                    g.iter().map(|s| s.path.clone()).collect()
                };
                let mut any = false;
                for (i, p) in paths.into_iter().enumerate() {
                    let Some(p) = p else { continue };
                    let fp = fingerprint(&p);
                    let mut g = s2.lock().unwrap_or_else(|p| p.into_inner());
                    let slot = &mut g[i];
                    if slot.path.as_deref() != Some(p.as_path()) {
                        continue; // folder switched meanwhile
                    }
                    match (slot.baseline, fp) {
                        (None, f) => slot.baseline = f,
                        (Some(old), Some(new)) if old != new => {
                            slot.baseline = Some(new);
                            slot.changed = true;
                            any = true;
                        }
                        _ => {}
                    }
                }
                if any {
                    repaint();
                }
            });
        Self { slots, enabled }
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    /// Folder to watch in `slot` (0 = left, 1 = right). A new folder starts a fresh baseline.
    pub fn watch(&self, slot: usize, path: Option<PathBuf>) {
        let mut g = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        let s = &mut g[slot];
        if s.path != path {
            *s = Slot {
                path,
                ..Slot::default()
            };
        }
    }

    /// Forget the current state of `slot` (after k-dirsize changed the folder itself).
    pub fn rebase(&self, slot: usize) {
        let mut g = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        g[slot].baseline = None;
        g[slot].changed = false;
    }

    pub fn take_changed(&self, slot: usize) -> bool {
        let mut g = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        std::mem::take(&mut g[slot].changed)
    }
}

#[cfg(test)]
mod tests {
    use super::fingerprint;

    #[test]
    fn fingerprint_changes_on_add_resize_and_remove() {
        let d = std::env::temp_dir().join(format!("k-dirsize-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let a = fingerprint(&d).unwrap();
        assert_eq!(fingerprint(&d), Some(a), "stable");
        std::fs::write(d.join("x"), b"1").unwrap();
        let b = fingerprint(&d).unwrap();
        assert_ne!(a, b);
        std::fs::write(d.join("x"), b"12345").unwrap();
        let c = fingerprint(&d).unwrap();
        assert_ne!(b, c);
        std::fs::remove_file(d.join("x")).unwrap();
        assert_ne!(fingerprint(&d).unwrap(), c);
        assert!(fingerprint(&d.join("missing")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
