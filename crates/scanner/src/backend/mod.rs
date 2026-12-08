#[cfg(target_os = "linux")]
pub mod linux_iouring;
#[cfg(target_os = "linux")]
pub mod linux_posix;
pub mod portable;
#[cfg(windows)]
pub mod windows;

use std::path::{Path, PathBuf};

/// Einzelner protokollierter Zugriffsfehler (z. B. `Permission denied` auf `lost+found`).
#[derive(Clone, Debug)]
pub struct ScanErrorEntry {
    pub path: PathBuf,
    pub reason: String,
}

/// Wurzel-Metadaten für den Start eines Scans.
#[derive(Copy, Clone, Debug)]
pub struct RootMeta {
    pub allocated_size: u64,
    pub mtime_secs: i64,
    pub dev: u64,
}

/// Einzelner Eintrag innerhalb eines allokationsfreien `DirBatch`.
#[derive(Copy, Clone, Debug)]
pub struct BatchEntry {
    pub name_offset: u32,
    pub name_len: u16,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub has_error: bool,
    pub logical_size: u64,
    pub allocated_size: u64,
    pub mtime_secs: i64,
    pub dev: u64,
    pub ino: u64,
    pub nlink: u64,
}

/// Wiederverwendbarer, allokationsfreier Puffer pro Worker-Thread für ein Verzeichnis.
#[derive(Default, Debug)]
pub struct DirBatch {
    pub names: Vec<u8>,
    pub entries: Vec<BatchEntry>,
    pub errors: u64,
    pub error_samples: Vec<ScanErrorEntry>,
}

impl DirBatch {
    pub fn with_capacity(entries: usize) -> Self {
        Self {
            names: Vec::with_capacity(entries * 24),
            entries: Vec::with_capacity(entries),
            errors: 0,
            error_samples: Vec::new(),
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.names.clear();
        self.entries.clear();
        self.errors = 0;
        self.error_samples.clear();
    }

    #[inline]
    pub fn record_error(&mut self, path: PathBuf, reason: String) {
        self.errors += 1;
        if self.error_samples.len() < 16 {
            self.error_samples.push(ScanErrorEntry { path, reason });
        }
    }

    #[inline]
    pub fn push(&mut self, name: &[u8], mut entry: BatchEntry) {
        let len = name.len().min(u16::MAX as usize);
        entry.name_offset = self.names.len() as u32;
        entry.name_len = len as u16;
        self.names.extend_from_slice(&name[..len]);
        self.entries.push(entry);
    }

    #[inline]
    pub fn entry_name(&self, e: &BatchEntry) -> &[u8] {
        let start = e.name_offset as usize;
        let end = start + e.name_len as usize;
        &self.names[start..end]
    }
}

/// Thread-lokale Worker-Instanz eines `FsBackend` (hält z. B. `getdents64`-Puffer & `io_uring`-Ring).
pub trait WorkerScanner: Send {
    fn scan_dir(
        &mut self,
        dir_path: &Path,
        root_dev: Option<u64>,
        skip_pseudo_fs: bool,
        out: &mut DirBatch,
    );
}

/// Austauschbares Dateisystem-Backend-Trait (Ports & Adapters).
pub trait FsBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn stat_root(&self, path: &Path) -> Result<RootMeta, String>;
    fn new_worker(&self) -> Box<dyn WorkerScanner>;
}

/// Prüft, ob ein Pfad ein virtuelles Linux-Pseudo-Dateisystem ist (`/proc`, `/sys`, `/dev`, `/run`).
#[inline]
pub fn is_linux_pseudo_fs(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Some(s) = path.to_str() {
            return matches!(s, "/proc" | "/sys" | "/dev" | "/run")
                || s.starts_with("/proc/")
                || s.starts_with("/sys/")
                || s.starts_with("/dev/");
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}
