#[cfg(target_os = "linux")]
pub mod linux_iouring;
#[cfg(target_os = "linux")]
pub mod linux_posix;
#[cfg(target_os = "macos")]
pub mod macos;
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

/// Kennzeichnet in [`DirBatch::dir_slots`] einen Unterordner, der noch nicht eingereiht ist.
pub const NO_SLOT: u32 = u32::MAX;

/// Wiederverwendbarer, allokationsfreier Puffer pro Worker-Thread für ein Verzeichnis.
#[derive(Default, Debug)]
pub struct DirBatch {
    pub names: Vec<u8>,
    pub entries: Vec<BatchEntry>,
    /// Parallel zu `entries`: Warteschlangen-Platz eines schon beim Lesen eingereihten
    /// Unterordners, sonst [`NO_SLOT`] (dann reiht der Scanner ihn nach dem Ordner ein).
    pub dir_slots: Vec<u32>,
    pub errors: u64,
    pub error_samples: Vec<ScanErrorEntry>,
    /// Der Ordner selbst ließ sich mangels Rechten nicht öffnen: `Some(geschützt)`.
    /// `geschützt` heißt, das System hat ihn trotz passender Unix-Rechte gesperrt (macOS:
    /// Datenschutz/SIP, `EPERM`); solche Zugriffe sind langsam.
    pub open_denied: Option<bool>,
    /// Der Ordner wurde wegen der Ausschlussliste nicht gelesen.
    pub excluded: bool,
}

impl DirBatch {
    pub fn with_capacity(entries: usize) -> Self {
        Self {
            names: Vec::with_capacity(entries * 24),
            entries: Vec::with_capacity(entries),
            dir_slots: Vec::with_capacity(entries),
            errors: 0,
            error_samples: Vec::new(),
            open_denied: None,
            excluded: false,
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.names.clear();
        self.entries.clear();
        self.dir_slots.clear();
        self.errors = 0;
        self.error_samples.clear();
        self.open_denied = None;
        self.excluded = false;
    }

    /// Fehler beim Öffnen des Ordners selbst; merkt sich zusätzlich verweigerte Zugriffe.
    pub fn record_open_error(&mut self, path: &Path, err: &std::io::Error) {
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            #[cfg(unix)]
            let protected = err.raw_os_error() == Some(libc::EPERM);
            #[cfg(not(unix))]
            let protected = false;
            self.open_denied = Some(protected);
        }
        self.record_error(path.to_path_buf(), err.to_string());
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
        self.dir_slots.push(NO_SLOT);
    }

    /// Merkt sich für den zuletzt per [`push`](Self::push) angefügten Unterordner seinen
    /// Warteschlangen-Platz.
    #[inline]
    pub fn set_last_dir_slot(&mut self, slot: u32) {
        if let Some(last) = self.dir_slots.last_mut() {
            *last = slot;
        }
    }

    #[inline]
    pub fn entry_name(&self, e: &BatchEntry) -> &[u8] {
        let start = e.name_offset as usize;
        let end = start + e.name_len as usize;
        &self.names[start..end]
    }
}

/// Reiht einen gerade gefundenen Unterordner (Name relativ zum gelesenen Ordner) sofort ein und
/// liefert seinen Warteschlangen-Platz.
pub type SubdirSink<'a> = dyn FnMut(&[u8]) -> u32 + 'a;

/// Thread-lokale Worker-Instanz eines `FsBackend` (hält z. B. `getdents64`-Puffer & `io_uring`-Ring).
pub trait WorkerScanner: Send {
    fn scan_dir(
        &mut self,
        dir_path: &Path,
        root_dev: Option<u64>,
        skip_pseudo_fs: bool,
        out: &mut DirBatch,
    );

    /// Wie [`scan_dir`](Self::scan_dir), reicht aber jeden Unterordner schon beim Lesen über
    /// `sink` weiter, damit andere Worker sofort darin weitermachen können. Das zählt, wenn der
    /// Scan auf das Laufwerk wartet (macOS): je mehr Anfragen gleichzeitig laufen, desto
    /// schneller. Backends ohne eigene Umsetzung lesen erst den ganzen Ordner.
    fn scan_dir_eager(
        &mut self,
        dir_path: &Path,
        root_dev: Option<u64>,
        skip_pseudo_fs: bool,
        out: &mut DirBatch,
        sink: &mut SubdirSink<'_>,
    ) {
        let _ = sink;
        self.scan_dir(dir_path, root_dev, skip_pseudo_fs, out);
    }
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
