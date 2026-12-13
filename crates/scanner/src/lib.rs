pub mod backend;
pub mod ntfs;

pub use backend::ScanErrorEntry;
use backend::{DirBatch, FsBackend, NO_SLOT};
use dirsize_core::exclude::ExcludeSet;
use dirsize_core::{EntrySpec, NodeId, TreeStore};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Wählbares Scanner-Backend (jederzeit austauschbar).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum BackendKind {
    Auto,
    LinuxPosix,
    LinuxIoUring,
    #[cfg(windows)]
    WindowsDirectory,
    #[cfg(windows)]
    WindowsFind,
    #[cfg(windows)]
    WindowsMft,
    Portable,
}

impl BackendKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "posix" | "statx" | "linux-posix" => Some(Self::LinuxPosix),
            "io-uring" | "iouring" | "uring" => Some(Self::LinuxIoUring),
            #[cfg(windows)]
            "windows-directory" => Some(Self::WindowsDirectory),
            #[cfg(windows)]
            "windows-find" => Some(Self::WindowsFind),
            #[cfg(windows)]
            "windows-mft" => Some(Self::WindowsMft),
            "portable" | "std" => Some(Self::Portable),
            _ => None,
        }
    }
}

/// Konfiguration eines Scans.
#[derive(Clone, Debug)]
pub struct ScanOptions {
    /// Standard: `true` (`-x`, bleibt innerhalb desselben Dateisystems).
    pub one_file_system: bool,
    /// Standard: `true` (überspringt `/proc`, `/sys`, `/dev`, `/run`).
    pub skip_pseudo_fs: bool,
    /// Anzahl Worker-Threads (`0` = automatisch, siehe [`auto_threads`]).
    pub threads: usize,
    /// Gewünschtes Backend (`Auto` nutzt unter Linux `posix` – im Benchmark schneller als
    /// `io_uring` bei warmem Cache; `io_uring` nur explizit per `--backend io-uring`).
    pub backend: BackendKind,
    /// Geschätzte Knotenanzahl für Vorallokation.
    pub estimated_nodes: usize,
    /// Ordner, die nicht gelesen werden (der Startordner selbst wird immer gelesen).
    pub exclude: Arc<ExcludeSet>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            one_file_system: true,
            skip_pseudo_fs: true,
            threads: 0,
            backend: BackendKind::Auto,
            estimated_nodes: 4096,
            exclude: Arc::default(),
        }
    }
}

/// Atomarer Live-Fortschritt (lesbar von GUI/CLI während des Scans ohne Lock).
#[derive(Default, Debug)]
pub struct ScanProgress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub dirs_discovered: AtomicU64,
    pub dirs_completed: AtomicU64,
    pub logical_bytes: AtomicU64,
    pub allocated_bytes: AtomicU64,
    /// Optionaler Referenzwert für `%`-Anzeige (z. B. bekannte Ordnergröße bei Refresh oder Mount-Belegung).
    pub expected_bytes: AtomicU64,
    pub errors: AtomicU64,
    pub finished: AtomicBool,
    pub cancelled: AtomicBool,
    /// Workers stop taking new folders while set (the folder in progress is finished first).
    pub paused: AtomicBool,
    /// Set by the UI: the next worker that commits a folder copies the partial tree into `snapshot`.
    pub snapshot_wanted: AtomicBool,
    pub snapshot: Mutex<Option<TreeStore>>,
    /// How long the last snapshot copy took (µs), so the UI can space out its requests.
    pub snapshot_cost_us: AtomicU64,
}

impl ScanProgress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Asks the scanner for a copy of the tree scanned so far (picked up with `take_snapshot`).
    pub fn request_snapshot(&self) {
        self.snapshot_wanted.store(true, Ordering::Release);
    }

    pub fn take_snapshot(&self) -> Option<TreeStore> {
        self.snapshot.lock().ok()?.take()
    }

    /// Blocks while paused; returns `false` once the scan was cancelled.
    fn wait_while_paused(&self) -> bool {
        while self.paused.load(Ordering::Relaxed) {
            if self.cancelled.load(Ordering::Relaxed) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        !self.cancelled.load(Ordering::Relaxed)
    }

    /// Called with the store lock held, right after a folder was committed.
    fn maybe_snapshot(&self, store: &TreeStore) {
        if self.snapshot_wanted.swap(false, Ordering::AcqRel) {
            let t = Instant::now();
            let copy = store.clone();
            if let Ok(mut slot) = self.snapshot.lock() {
                *slot = Some(copy);
            }
            self.snapshot_cost_us
                .store(t.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
    }

    /// Schätzt den laufenden Fortschritt in `0.0..=1.0` (0 Extra-Kosten, lock-frei).
    pub fn progress_ratio(&self) -> f32 {
        if self.finished.load(Ordering::Acquire) {
            return 1.0;
        }
        let expected = self.expected_bytes.load(Ordering::Relaxed);
        if expected > 0 {
            let cur = self.allocated_bytes.load(Ordering::Relaxed);
            return ((cur as f64 / expected as f64) as f32).clamp(0.01, 0.99);
        }
        let discovered = self.dirs_discovered.load(Ordering::Relaxed).max(1);
        let completed = self.dirs_completed.load(Ordering::Relaxed);
        ((completed as f64 / discovered as f64) as f32).clamp(0.01, 0.99)
    }
}

/// Speicherplatz-Übersicht eines gemounteten Dateisystems (für Laufwerke-Tabelle & Scan-%).
#[derive(Copy, Clone, Debug)]
pub struct FilesystemSpace {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_bytes: u64,
}

impl FilesystemSpace {
    pub fn free_ratio(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.free_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        }
    }
}

/// Liefert unter Unix Gesamt-, Frei- und Belegt-Bytes eines Mountpoints via `statvfs` (0 Extra-Crates).
#[cfg(unix)]
// Die statvfs-Feldtypen unterscheiden sich je Plattform (u32/u64); die Casts sind nur auf manchen überflüssig.
#[allow(clippy::unnecessary_cast)]
pub fn filesystem_space(path: &Path) -> Option<FilesystemSpace> {
    use std::ffi::CString;
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt;
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut sv = MaybeUninit::<libc::statvfs>::zeroed();
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), sv.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    let sv = unsafe { sv.assume_init() };
    let frsize = if sv.f_frsize > 0 {
        sv.f_frsize as u64
    } else {
        sv.f_bsize as u64
    };
    let total_bytes = (sv.f_blocks as u64).saturating_mul(frsize);
    let free_bytes = (sv.f_bavail as u64).saturating_mul(frsize);
    let used_bytes = (sv.f_blocks as u64)
        .saturating_sub(sv.f_bfree as u64)
        .saturating_mul(frsize);
    Some(FilesystemSpace {
        total_bytes,
        free_bytes,
        used_bytes,
    })
}

#[cfg(windows)]
pub fn filesystem_space(path: &Path) -> Option<FilesystemSpace> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }

    let dir = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    wide.push(0);

    let mut avail = 0u64;
    let mut total = 0u64;
    let mut free = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok == 0 {
        return None;
    }
    Some(FilesystemSpace {
        total_bytes: total,
        free_bytes: avail,
        used_bytes: total.saturating_sub(free),
    })
}

#[cfg(not(any(unix, windows)))]
pub fn filesystem_space(_path: &Path) -> Option<FilesystemSpace> {
    None
}

/// Liefert unter Unix den belegten Speicherplatz (in Bytes) eines Mountpoints via `statvfs`.
pub fn filesystem_used_bytes(path: &Path) -> Option<u64> {
    filesystem_space(path).map(|s| s.used_bytes)
}

/// Is `path` the root of a drive (mount point, `C:\`)? Only then can a scan of it be compared
/// with what the drive reports as used.
pub fn is_volume_root(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        match path.parent() {
            None => true,
            Some(parent) => std::fs::metadata(parent).is_ok_and(|p| p.dev() != meta.dev()),
        }
    }
    #[cfg(windows)]
    {
        use std::path::Component;
        let mut c = path.components();
        matches!(
            (c.next(), c.next(), c.next()),
            (Some(Component::Prefix(_)), Some(Component::RootDir), None)
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        false
    }
}

/// The drive root that contains `path` (walks up to the last folder on the same device).
pub fn volume_root_of(path: &Path) -> Option<PathBuf> {
    let mut cur = path.to_path_buf();
    loop {
        if is_volume_root(&cur) {
            return Some(cur);
        }
        cur = cur.parent()?.to_path_buf();
    }
}

/// File system type of a drive root as the system names it (`ext4`, `btrfs`, `apfs`, `NTFS`).
pub fn filesystem_type(root: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let content = std::fs::read_to_string("/proc/self/mounts").ok()?;
        let want = root.to_string_lossy();
        // The last matching line wins (later mounts hide earlier ones).
        content
            .lines()
            .rev()
            .filter_map(|l| {
                let mut p = l.split_whitespace();
                let _dev = p.next()?;
                let mp = p.next()?.replace("\\040", " ");
                let fs = p.next()?;
                (mp == want).then(|| fs.to_string())
            })
            .next()
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{CStr, CString};
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(root.as_os_str().as_bytes()).ok()?;
        let mut sf = std::mem::MaybeUninit::<libc::statfs>::zeroed();
        if unsafe { libc::statfs(c.as_ptr(), sf.as_mut_ptr()) } != 0 {
            return None;
        }
        let sf = unsafe { sf.assume_init() };
        let name = unsafe { CStr::from_ptr(sf.f_fstypename.as_ptr()) };
        Some(name.to_string_lossy().into_owned())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetVolumeInformationW(
                root: *const u16,
                name: *mut u16,
                name_len: u32,
                serial: *mut u32,
                max_component: *mut u32,
                flags: *mut u32,
                fs_name: *mut u16,
                fs_name_len: u32,
            ) -> i32;
        }
        let mut wide: Vec<u16> = root.as_os_str().encode_wide().collect();
        if wide.last() != Some(&(b'\\' as u16)) {
            wide.push(b'\\' as u16);
        }
        wide.push(0);
        let mut fs = [0u16; 64];
        let ok = unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        let end = fs.iter().position(|&c| c == 0).unwrap_or(fs.len());
        Some(String::from_utf16_lossy(&fs[..end]))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = root;
        None
    }
}

/// Compares a finished scan of a whole drive with what the drive reports as used.
/// `None` unless `root` is a drive root (a scan of a subfolder cannot be compared).
/// Only call it for scans that finished and stayed on one file system.
pub fn space_check(
    root: &Path,
    scanned_allocated: u64,
    denied_dirs: usize,
    excluded: usize,
) -> Option<dirsize_core::hidden_space::SpaceCheck> {
    if !is_volume_root(root) {
        return None;
    }
    let space = filesystem_space(root)?;
    Some(dirsize_core::hidden_space::SpaceCheck {
        drive_used: space.used_bytes,
        drive_total: space.total_bytes,
        scanned: scanned_allocated,
        denied_dirs,
        excluded,
        fs_type: filesystem_type(root).unwrap_or_default(),
        os: dirsize_core::hidden_space::Os::CURRENT,
    })
}

/// Ergebnis eines vollständigen Scans inkl. Telemetrie.
#[derive(Debug)]
pub struct ScanResult {
    pub store: TreeStore,
    pub backend_name: &'static str,
    pub threads_used: usize,
    pub elapsed: Duration,
    pub errors: u64,
    pub error_samples: Vec<ScanErrorEntry>,
    /// Alle Ordner, die sich mangels Rechten nicht öffnen ließen.
    pub denied_dirs: Vec<DeniedDir>,
}

/// Ein Ordner ohne Lesezugriff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeniedDir {
    pub path: PathBuf,
    /// Vom System gesperrt, obwohl die Unix-Rechte passen würden (macOS: Datenschutz/SIP).
    /// Solche Zugriffe kosten jeweils Millisekunden und lohnen das Auslassen.
    pub protected: bool,
}

impl ScanResult {
    pub fn entries_per_sec(&self) -> f64 {
        let secs = self.elapsed.as_secs_f64();
        if secs <= 0.0 {
            0.0
        } else {
            self.store.live_nodes() as f64 / secs
        }
    }
}

/// Instanziiert das passende `FsBackend` (inkl. Runtime-Probe für `io_uring`).
pub fn resolve_backend(kind: BackendKind) -> Arc<dyn FsBackend> {
    #[cfg(target_os = "linux")]
    match kind {
        // Empirisch gemessen (Host Linux 7.0): `linux-posix-statx` ist im Warm-/Mixed-Cache
        // 20-35 % schneller als `io_uring` (kein io-wq-Scheduling-Overhead bei dcache-Hits).
        // `io_uring` bleibt explizit via `--backend io-uring` für Cold-Cache/NVMe-Benchmarks wählbar.
        BackendKind::Auto | BackendKind::LinuxPosix => {
            Arc::new(backend::linux_posix::LinuxPosixBackend)
        }
        BackendKind::LinuxIoUring => {
            if backend::linux_iouring::probe_io_uring() {
                Arc::new(backend::linux_iouring::LinuxIoUringBackend)
            } else {
                Arc::new(backend::linux_posix::LinuxPosixBackend)
            }
        }
        BackendKind::Portable => Arc::new(backend::portable::PortableStdBackend),
    }

    #[cfg(windows)]
    match kind {
        BackendKind::Portable => Arc::new(backend::portable::PortableStdBackend),
        BackendKind::WindowsFind => Arc::new(backend::windows::WindowsFindBackend),
        _ => Arc::new(backend::windows::WindowsQueryBackend),
    }

    // macOS: `open` + `readdir` + `fstatat` direkt; `portable` bleibt wählbar.
    #[cfg(target_os = "macos")]
    match kind {
        BackendKind::Portable => Arc::new(backend::portable::PortableStdBackend),
        _ => Arc::new(backend::macos::MacosPosixBackend),
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = kind;
        Arc::new(backend::portable::PortableStdBackend)
    }
}

/// Prüft, ob `io_uring` auf diesem Host verfügbar ist.
pub fn io_uring_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        backend::linux_iouring::probe_io_uring()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Obergrenze für die manuelle Worker-Zahl.
///
/// Linux/Windows: CPU-Threads minus einer (der Scan ist dort bei warmem Cache CPU-gebunden, der
/// Desktop soll flüssig bleiben). macOS: bis 128, denn dort wartet der Scan fast nur auf die SSD
/// (siehe [`auto_threads`]); wartende Threads kosten keine Rechenzeit.
pub fn max_threads() -> usize {
    if cfg!(target_os = "macos") {
        128
    } else if cfg!(windows) {
        cpu_safe_threads().max(64)
    } else {
        cpu_safe_threads()
    }
}

/// Anfangswert bei „automatisch“ (`threads = 0`).
/// Linux kann bei anhaltenden Wartezeiten und gefüllter Warteschlange auf
/// höchstens das Doppelte erhöhen. Explizite Threadzahlen bleiben unverändert.
///
/// macOS hält nur wenige Hunderttausend Dateieinträge im Kernel-Cache (`kern.maxvnodes`, z. B.
/// ~252 000 bei 16 GB RAM). Ein Scan von `/` mit Millionen Einträgen liest die Metadaten deshalb
/// jedes Mal neu von der SSD; mehr gleichzeitige Anfragen verkürzen ihn deutlich (gemessen auf
/// einem M-Mac, 2,1 Mio. Einträge: 8 Threads 22,8 s, 32 Threads 17,7 s, 48 Threads 16,8 s).
///
/// Windows: immer 8. Ein Laufwerks-Scan wartet dort meist auf die SSD (877 000 Einträge mit
/// einem Thread: 33,6 s auf einem Rechner mit 2 Kernen, wo „CPU-Kerne minus einer“ 1 ergab);
/// die Worker laufen mit niedriger Priorität, der Desktop bleibt flüssig.
pub fn auto_threads() -> usize {
    if cfg!(target_os = "macos") {
        48
    } else if cfg!(windows) {
        8
    } else {
        cpu_safe_threads().min(8)
    }
}

/// Senkt die Priorität des aktuellen Threads (Scanner-Worker) unter normal.
#[cfg(windows)]
fn lower_thread_priority() {
    type Handle = *mut core::ffi::c_void;
    const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> Handle;
        fn SetThreadPriority(thread: Handle, priority: i32) -> i32;
    }
    // SAFETY: GetCurrentThread liefert ein Pseudo-Handle auf den eigenen Thread, das nicht
    // geschlossen werden muss; SetThreadPriority ändert nur diesen Thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// CPU-Threads minus einer (mindestens 1), damit OS und Desktop Luft behalten.
fn cpu_safe_threads() -> usize {
    let avail = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    ((avail as f64) * 0.95)
        .floor()
        .min(avail.saturating_sub(1) as f64)
        .max(1.0) as usize
}

/// Warteschlange der noch zu lesenden Ordner: (Platz, Pfad). Der Platz verweist in
/// [`SlotTable`] auf den Baumknoten, sobald der Elternordner eingetragen ist.
struct WorkQueueState {
    queue: VecDeque<(u32, PathBuf)>,
    // Workers that own at least one folder (including their private queues).
    in_flight: usize,
    done: bool,
}

/// Verknüpft Warteschlangen-Plätze mit Baumknoten.
///
/// Unterordner werden schon beim Lesen eingereiht, also bevor ihr Elternordner im Baum steht.
/// Ist ein Unterordner fertig gelesen, bevor sein Knoten existiert, wartet sein Ergebnis in
/// `pending` und wird eingetragen, sobald der Elternordner eingetragen ist.
#[derive(Default)]
struct SlotTable {
    nodes: Vec<NodeId>,
    pending: HashMap<u32, (PathBuf, DirBatch)>,
}

impl SlotTable {
    fn node(&self, slot: u32) -> NodeId {
        self.nodes
            .get(slot as usize)
            .copied()
            .unwrap_or(NodeId::NONE)
    }

    fn set(&mut self, slot: u32, id: NodeId) {
        let i = slot as usize;
        if i >= self.nodes.len() {
            self.nodes.resize(i + 1, NodeId::NONE);
        }
        self.nodes[i] = id;
    }
}

// A bounded sample of directory reads only. Do not mistake queue waits,
// paused scans, or contention on the tree mutex for filesystem latency.
#[cfg(target_os = "linux")]
fn cpu_ns() -> Option<u64> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    (unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } == 0)
        .then(|| ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64)
}

#[cfg(target_os = "linux")]
fn stalled(samples: usize, elapsed: u64, busy: u64, queued: usize, threads: usize) -> bool {
    samples >= 16 && elapsed >= 20_000_000 && busy < elapsed / 3 && queued >= threads * 4
}

/// Führt einen parallelen Dateisystem-Scan durch und liefert den fertigen `TreeStore`.
pub fn scan_path(path: &Path, options: &ScanOptions) -> Result<ScanResult, String> {
    let progress = Arc::new(ScanProgress::default());
    scan_path_with_progress(path, options, progress)
}

/// Paralleler Scan mit Live-`ScanProgress` (für Background-Jobs & GUI).
pub fn scan_path_with_progress(
    path: &Path,
    options: &ScanOptions,
    progress: Arc<ScanProgress>,
) -> Result<ScanResult, String> {
    let started = Instant::now();
    // Ein explizit übergebener Symlink auf ein Verzeichnis (z. B. `~/Daten -> /mnt/hdd`) wird
    // aufgelöst – wie bei `du link/` bzw. ncdu. Innerhalb des Baums werden Symlinks weiterhin
    // NICHT verfolgt (O_NOFOLLOW), es gibt also keine Zyklen.
    let resolved;
    let path = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() && path.is_dir() => {
            resolved = std::fs::canonicalize(path)
                .map_err(|e| format!("Symlink nicht auflösbar ({}): {e}", path.display()))?;
            resolved.as_path()
        }
        _ => path,
    };
    #[cfg(windows)]
    if matches!(options.backend, BackendKind::Auto | BackendKind::WindowsMft) {
        match backend::windows::scan_mft(path, &progress, &options.exclude) {
            Ok(store) => {
                progress.finished.store(true, Ordering::Release);
                return Ok(ScanResult {
                    store,
                    backend_name: "windows-ntfs-mft",
                    threads_used: 1,
                    elapsed: started.elapsed(),
                    errors: 0,
                    error_samples: Vec::new(),
                    denied_dirs: Vec::new(),
                });
            }
            Err(error) if options.backend == BackendKind::WindowsMft => return Err(error),
            Err(_) => {}
        }
        // Counters may hold a partial read: start over for the folder-by-folder scan.
        for c in [
            &progress.files,
            &progress.dirs,
            &progress.allocated_bytes,
            &progress.logical_bytes,
        ] {
            c.store(0, Ordering::Relaxed);
        }
    }
    let backend = resolve_backend(options.backend);
    let root_meta = backend.stat_root(path)?;
    let root_dev = if options.one_file_system {
        Some(root_meta.dev)
    } else {
        None
    };

    let threads = if options.threads > 0 {
        options.threads.clamp(1, max_threads())
    } else {
        auto_threads()
    };

    let tree = TreeStore::with_capacity(
        path.to_path_buf(),
        root_meta.allocated_size,
        root_meta.mtime_secs,
        options.estimated_nodes,
    );
    let mut slots = SlotTable::default();
    slots.set(0, NodeId::ROOT);
    let store = Arc::new(Mutex::new((tree, slots)));
    let error_samples = Arc::new(Mutex::new(Vec::<ScanErrorEntry>::new()));
    let denied = Arc::new(Mutex::new(Vec::<DeniedDir>::new()));
    let exclude = Arc::clone(&options.exclude);

    let mut init_queue = VecDeque::with_capacity(256);
    init_queue.push_back((0u32, path.to_path_buf()));
    let next_slot = Arc::new(AtomicU32::new(1));

    let work = Arc::new((
        Mutex::new(WorkQueueState {
            queue: init_queue,
            in_flight: 0,
            done: false,
        }),
        Condvar::new(),
    ));

    let skip_pseudo = options.skip_pseudo_fs;
    progress.dirs_discovered.store(1, Ordering::Relaxed);

    let threads_used;
    // 1-Thread-Fast-Path vermeidet Thread-Spawn-Overhead (z. B. bei kleinen Subtree-Refreshes!)
    if threads == 1 {
        threads_used = 1;
        let mut worker = backend.new_worker();
        let mut batch = DirBatch::with_capacity(256);
        let mut local_queue = VecDeque::with_capacity(256);
        local_queue.push_back((NodeId::ROOT, path.to_path_buf()));
        let mut locked = store.lock().unwrap();
        let st = &mut locked.0;

        while let Some((dir_id, dir_path)) = local_queue.pop_front() {
            if !progress.wait_while_paused() {
                break;
            }
            if dir_id != NodeId::ROOT && exclude.matches(&dir_path) {
                batch.clear();
                batch.excluded = true;
            } else {
                worker.scan_dir(&dir_path, root_dev, skip_pseudo, &mut batch);
            }
            if let Some(protected) = batch.open_denied {
                denied.lock().unwrap().push(DeniedDir {
                    path: dir_path.clone(),
                    protected,
                });
            }
            if !batch.error_samples.is_empty() {
                let mut errs = error_samples.lock().unwrap();
                for sample in &batch.error_samples {
                    if errs.len() < 200 {
                        errs.push(sample.clone());
                    }
                }
            }
            let prev_len = local_queue.len();
            commit_batch(st, dir_id, &dir_path, &batch, &progress, &mut local_queue);
            progress.maybe_snapshot(st);
            let added_dirs = (local_queue.len() - prev_len) as u64;
            if added_dirs > 0 {
                progress
                    .dirs_discovered
                    .fetch_add(added_dirs, Ordering::Relaxed);
            }
            progress.dirs_completed.fetch_add(1, Ordering::Relaxed);
        }
    } else {
        let mut handles = Vec::with_capacity(threads);
        #[cfg(target_os = "linux")]
        let (mut probe, votes) = {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            ((options.threads == 0 && threads >= 4).then_some(tx), rx)
        };
        let limit = if cfg!(target_os = "linux") && options.threads == 0 && threads >= 4 {
            threads * 2
        } else {
            threads
        };
        for index in 0..limit {
            #[cfg(target_os = "linux")]
            if index == threads {
                // Closing the final sender wakes this thread on small, warm or cancelled scans.
                drop(probe.take());
                if votes.recv().is_err()
                    || votes.recv().is_err()
                    || progress.cancelled.load(Ordering::Relaxed)
                    || work.0.lock().unwrap().done
                {
                    break;
                }
            }
            #[cfg(not(target_os = "linux"))]
            let _ = index;
            #[cfg(target_os = "linux")]
            let mut sample = probe.clone();
            let backend_ref = Arc::clone(&backend);
            let work_ref = Arc::clone(&work);
            let store_ref = Arc::clone(&store);
            let progress_ref = Arc::clone(&progress);
            let errors_ref = Arc::clone(&error_samples);
            let denied_ref = Arc::clone(&denied);
            let exclude_ref = Arc::clone(&exclude);
            let next_slot_ref = Arc::clone(&next_slot);

            handles.push(std::thread::spawn(move || {
                // Linux: Scanner-Worker sanft auf nice +5 setzen, damit Desktop/UI/Audio nie ruckeln
                #[cfg(target_os = "linux")]
                unsafe {
                    let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 5);
                }
                // Windows: dasselbe über die Thread-Priorität (der Scan nutzt dort auch auf
                // kleinen Rechnern 8 Threads, siehe `auto_threads`).
                #[cfg(windows)]
                lower_thread_priority();
                #[cfg(target_os = "linux")]
                let (mut samples, mut elapsed, mut busy) = (0usize, 0u64, 0u64);
                let mut worker = backend_ref.new_worker();
                let mut batch = DirBatch::with_capacity(256);
                // Read folders wait here and go into the tree together, one lock per
                // `FLUSH_DIRS` folders instead of one per folder.
                let mut local: Vec<(u32, PathBuf, DirBatch)> = Vec::with_capacity(FLUSH_DIRS);
                let mut local_entries = 0usize;
                let mut spare: Vec<DirBatch> = Vec::new();
                let mut new_dirs: Vec<(u32, PathBuf)> = Vec::with_capacity(64);
                const LOCAL_TASKS: usize = 16;
                let mut tasks = VecDeque::with_capacity(LOCAL_TASKS);
                let flush = |local: &mut Vec<(u32, PathBuf, DirBatch)>,
                             spare: &mut Vec<DirBatch>| {
                    flush_local(&store_ref, local, spare, &progress_ref, &next_slot_ref);
                };

                loop {
                    if !progress_ref.wait_while_paused() {
                        flush(&mut local, &mut spare);
                        let (lock, cvar) = &*work_ref;
                        lock.lock().unwrap().done = true;
                        cvar.notify_all();
                        return;
                    }
                    let (slot, dir_path) = match tasks.pop_front() {
                        Some(task) => task,
                        None => {
                            let (lock, cvar) = &*work_ref;
                            let mut wq = lock.lock().unwrap();
                            loop {
                                if progress_ref.cancelled.load(Ordering::Relaxed)
                                    || (wq.queue.is_empty() && (wq.done || wq.in_flight == 0))
                                {
                                    wq.done = true;
                                    cvar.notify_all();
                                    drop(wq);
                                    flush(&mut local, &mut spare);
                                    return;
                                }
                                if let Some(task) = wq.queue.pop_front() {
                                    wq.in_flight += 1;
                                    break task;
                                }
                                if !local.is_empty() {
                                    // Nothing to read right now: put the waiting folders into
                                    // the tree first, so the live view does not lag behind.
                                    drop(wq);
                                    flush(&mut local, &mut spare);
                                    local_entries = 0;
                                    wq = lock.lock().unwrap();
                                    continue;
                                }
                                wq = cvar.wait(wq).unwrap();
                            }
                        }
                    };

                    // Ordner lesen; Backends mit `scan_dir_eager` reichen Unterordner sofort
                    // weiter, damit andere Worker nicht warten, bis dieser Ordner fertig ist.
                    if slot != 0 && exclude_ref.matches(&dir_path) {
                        batch.clear();
                        batch.excluded = true;
                    } else {
                        let mut sink = |name: &[u8]| -> u32 {
                            let s = next_slot_ref.fetch_add(1, Ordering::Relaxed);
                            let child = dir_path.join(bytes_to_os_str(name));
                            let (lock, cvar) = &*work_ref;
                            lock.lock().unwrap().queue.push_back((s, child));
                            cvar.notify_one();
                            progress_ref.dirs_discovered.fetch_add(1, Ordering::Relaxed);
                            s
                        };
                        #[cfg(target_os = "linux")]
                        let start = sample
                            .as_ref()
                            .and_then(|_| cpu_ns().map(|cpu| (Instant::now(), cpu)));
                        worker.scan_dir_eager(
                            &dir_path,
                            root_dev,
                            skip_pseudo,
                            &mut batch,
                            &mut sink,
                        );
                        #[cfg(target_os = "linux")]
                        if let Some((t, cpu)) = start {
                            samples += 1;
                            elapsed += t.elapsed().as_nanos() as u64;
                            busy += cpu_ns().unwrap_or(cpu + elapsed).saturating_sub(cpu);
                            if samples >= 16
                                && elapsed >= 20_000_000
                                && stalled(
                                    samples,
                                    elapsed,
                                    busy,
                                    work_ref.0.lock().unwrap().queue.len(),
                                    threads,
                                )
                            {
                                if let Some(tx) = sample.take() {
                                    let _ = tx.send(());
                                }
                            } else if samples >= 64 {
                                sample = None;
                            }
                        }
                    }

                    if let Some(protected) = batch.open_denied {
                        denied_ref.lock().unwrap().push(DeniedDir {
                            path: dir_path.clone(),
                            protected,
                        });
                    }
                    if !batch.error_samples.is_empty() {
                        let mut errs = errors_ref.lock().unwrap();
                        for sample in &batch.error_samples {
                            if errs.len() < 200 {
                                errs.push(sample.clone());
                            }
                        }
                    }

                    // Every subfolder gets its slot now, without the tree lock, and is queued
                    // at once: other workers can read it before this folder is in the tree.
                    new_dirs.clear();
                    for i in 0..batch.entries.len() {
                        if batch.entries[i].is_dir && batch.dir_slots[i] == NO_SLOT {
                            let s = next_slot_ref.fetch_add(1, Ordering::Relaxed);
                            batch.dir_slots[i] = s;
                            let name = batch.entry_name(&batch.entries[i]);
                            new_dirs.push((s, dir_path.join(bytes_to_os_str(name))));
                        }
                    }
                    progress_ref.dirs_completed.fetch_add(1, Ordering::Relaxed);
                    if tasks.is_empty() || !new_dirs.is_empty() {
                        let (lock, cvar) = &*work_ref;
                        let mut wq = lock.lock().unwrap();
                        let pushed = new_dirs.len();
                        if pushed > 0 {
                            progress_ref
                                .dirs_discovered
                                .fetch_add(pushed as u64, Ordering::Relaxed);
                            wq.queue.extend(new_dirs.drain(..));
                        }
                        if tasks.is_empty() {
                            if wq.queue.is_empty() {
                                wq.in_flight -= 1;
                                if wq.in_flight == 0 {
                                    wq.done = true;
                                    cvar.notify_all();
                                }
                            } else {
                                // Keep small queues available to idle workers. On a wide tree,
                                // take a fair share and scan consecutive leaves without locking.
                                let count = wq.queue.len().div_ceil(threads).min(LOCAL_TASKS);
                                tasks.extend(wq.queue.drain(..count));
                            }
                        }
                        for _ in 0..pushed.min(wq.queue.len()).min(threads) {
                            cvar.notify_one();
                        }
                    }

                    local_entries += batch.entries.len();
                    let fresh = spare.pop().unwrap_or_else(|| DirBatch::with_capacity(256));
                    local.push((slot, dir_path, std::mem::replace(&mut batch, fresh)));
                    if local.len() >= FLUSH_DIRS
                        || local_entries >= FLUSH_ENTRIES
                        || progress_ref.snapshot_wanted.load(Ordering::Relaxed)
                    {
                        flush(&mut local, &mut spare);
                        local_entries = 0;
                    }
                }
            }));
        }

        threads_used = handles.len();
        for h in handles {
            let _ = h.join();
        }
    }

    let (mut final_store, tbl) = Arc::try_unwrap(store)
        .unwrap_or_else(|_| panic!("alle Scanner-Worker müssen beendet sein"))
        .into_inner()
        .unwrap();
    debug_assert!(
        tbl.pending.is_empty() || progress.cancelled.load(Ordering::Relaxed),
        "every parked folder found its parent"
    );
    // Same hardlink owner whatever order the threads read the folders in.
    final_store.settle_hardlinks();
    progress.finished.store(true, Ordering::Release);

    let final_errors = Arc::try_unwrap(error_samples)
        .expect("alle Scanner-Worker beendet")
        .into_inner()
        .unwrap();

    Ok(ScanResult {
        store: final_store,
        backend_name: backend.name(),
        threads_used,
        elapsed: started.elapsed(),
        errors: progress.errors.load(Ordering::Relaxed),
        error_samples: final_errors,
        denied_dirs: {
            let mut d = Arc::try_unwrap(denied)
                .expect("alle Scanner-Worker beendet")
                .into_inner()
                .unwrap();
            d.sort_by(|a, b| a.path.cmp(&b.path));
            d
        },
    })
}

/// Folders a worker commits to the tree in one lock (multi-thread scan).
const FLUSH_DIRS: usize = 64;
/// ... or fewer, once their entries add up to this many.
const FLUSH_ENTRIES: usize = 16_384;

/// Puts a worker's waiting folders into the tree under one lock. Every subfolder already has
/// its slot, so a folder read before its parent is parked by `commit_slot` until the parent is in.
fn flush_local(
    store: &Mutex<(TreeStore, SlotTable)>,
    local: &mut Vec<(u32, PathBuf, DirBatch)>,
    spare: &mut Vec<DirBatch>,
    progress: &ScanProgress,
    next_slot: &AtomicU32,
) {
    if local.is_empty() {
        return;
    }
    let mut late = Vec::new();
    {
        let (st, tbl) = &mut *store.lock().unwrap();
        for (slot, path, batch) in local.iter_mut() {
            commit_slot(
                st,
                tbl,
                *slot,
                std::mem::take(path),
                batch,
                progress,
                next_slot,
                &mut late,
            );
        }
        progress.maybe_snapshot(st);
    }
    debug_assert!(
        late.is_empty(),
        "every subfolder got its slot before the commit"
    );
    for (_, _, mut batch) in local.drain(..) {
        batch.clear();
        spare.push(batch);
    }
}

/// Trägt die Einträge eines gelesenen Ordners unter `dir_id` ein, mit einem einzigen
/// Ahnen-Durchlauf für die Summen. `on_dir(index, knoten)` meldet jeden eingetragenen Unterordner.
fn insert_batch(
    store: &mut TreeStore,
    dir_id: NodeId,
    batch: &DirBatch,
    progress: &ScanProgress,
    mut on_dir: impl FnMut(usize, NodeId),
) {
    if batch.excluded {
        store.mark_excluded(dir_id);
    }
    let mut sum_logical = 0u64;
    let mut sum_allocated = 0u64;
    let mut sum_files = 0u32;
    let mut sum_dirs = 0u32;

    for (i, e) in batch.entries.iter().enumerate() {
        let name = batch.entry_name(e);
        let added = store.add_entry_unpropagated(
            dir_id,
            EntrySpec {
                name,
                is_dir: e.is_dir,
                is_symlink: e.is_symlink,
                has_error: e.has_error,
                logical_size: e.logical_size,
                allocated_size: e.allocated_size,
                mtime_secs: e.mtime_secs,
                dev: e.dev,
                ino: e.ino,
                nlink: e.nlink,
            },
        );
        sum_logical = sum_logical.saturating_add(added.counted_logical);
        sum_allocated = sum_allocated.saturating_add(added.counted_allocated);
        sum_files += added.counted_files;
        sum_dirs += added.counted_dirs;

        if e.is_dir {
            on_dir(i, added.id);
        }
    }

    store.propagate_delta(
        dir_id,
        sum_logical as i64,
        sum_allocated as i64,
        sum_files as i64,
        sum_dirs as i64,
    );

    if sum_files > 0 {
        progress
            .files
            .fetch_add(sum_files as u64, Ordering::Relaxed);
    }
    if sum_dirs > 0 {
        progress.dirs.fetch_add(sum_dirs as u64, Ordering::Relaxed);
    }
    if sum_logical > 0 {
        progress
            .logical_bytes
            .fetch_add(sum_logical, Ordering::Relaxed);
    }
    if sum_allocated > 0 {
        progress
            .allocated_bytes
            .fetch_add(sum_allocated, Ordering::Relaxed);
    }
    if batch.errors > 0 {
        progress.errors.fetch_add(batch.errors, Ordering::Relaxed);
    }
}

/// 1-Thread-Pfad: Ordner eintragen und seine Unterordner danach einreihen.
fn commit_batch(
    store: &mut TreeStore,
    dir_id: NodeId,
    dir_path: &Path,
    batch: &DirBatch,
    progress: &ScanProgress,
    out_dirs: &mut VecDeque<(NodeId, PathBuf)>,
) {
    insert_batch(store, dir_id, batch, progress, |i, id| {
        let name = batch.entry_name(&batch.entries[i]);
        out_dirs.push_back((id, dir_path.join(bytes_to_os_str(name))));
    });
}

/// Mehr-Thread-Pfad: trägt den Ordner auf Platz `slot` ein, sobald sein Knoten existiert.
///
/// Steht der Elternordner noch nicht im Baum, wird das Ergebnis geparkt. Nach dem Eintragen
/// bekommen die Unterordner ihre Knoten; schon geparkte Unterordner werden gleich mit
/// eingetragen. Unterordner, die das Backend nicht selbst eingereiht hat, landen in `late`.
#[allow(clippy::too_many_arguments)]
fn commit_slot(
    store: &mut TreeStore,
    tbl: &mut SlotTable,
    slot: u32,
    dir_path: PathBuf,
    batch: &mut DirBatch,
    progress: &ScanProgress,
    next_slot: &AtomicU32,
    late: &mut Vec<(u32, PathBuf)>,
) {
    let dir_id = tbl.node(slot);
    if !dir_id.is_some() {
        tbl.pending.insert(slot, (dir_path, std::mem::take(batch)));
        return;
    }
    let mut ready: Vec<u32> = Vec::new();
    commit_ready(
        store, tbl, dir_id, &dir_path, batch, progress, next_slot, late, &mut ready,
    );
    while let Some(s) = ready.pop() {
        let Some((p, b)) = tbl.pending.remove(&s) else {
            continue;
        };
        let id = tbl.node(s);
        commit_ready(
            store, tbl, id, &p, &b, progress, next_slot, late, &mut ready,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn commit_ready(
    store: &mut TreeStore,
    tbl: &mut SlotTable,
    dir_id: NodeId,
    dir_path: &Path,
    batch: &DirBatch,
    progress: &ScanProgress,
    next_slot: &AtomicU32,
    late: &mut Vec<(u32, PathBuf)>,
    ready: &mut Vec<u32>,
) {
    insert_batch(store, dir_id, batch, progress, |i, id| {
        let slot = batch.dir_slots[i];
        if slot == NO_SLOT {
            let s = next_slot.fetch_add(1, Ordering::Relaxed);
            tbl.set(s, id);
            let name = batch.entry_name(&batch.entries[i]);
            late.push((s, dir_path.join(bytes_to_os_str(name))));
        } else {
            tbl.set(slot, id);
            if tbl.pending.contains_key(&slot) {
                ready.push(slot);
            }
        }
    });
}

#[cfg(unix)]
fn bytes_to_os_str(bytes: &[u8]) -> &OsStr {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(bytes)
}

#[cfg(not(unix))]
fn bytes_to_os_str(bytes: &[u8]) -> &OsStr {
    OsStr::new(std::str::from_utf8(bytes).unwrap_or("?"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn volume_roots_are_found() {
        let tmp = std::env::temp_dir();
        let root = volume_root_of(&tmp).expect("temp dir lies on some drive");
        assert!(is_volume_root(&root));
        assert!(tmp.starts_with(&root));
        #[cfg(unix)]
        assert!(is_volume_root(Path::new("/")));
        #[cfg(windows)]
        assert!(is_volume_root(Path::new("C:\\")) && !is_volume_root(Path::new("C:\\Windows")));
    }

    use super::*;

    fn temp_tree(tag: &str, dirs: usize) -> PathBuf {
        let base = std::env::temp_dir().join(format!("dirsize-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in 0..dirs {
            let dir = base.join(format!("d{d}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("f.bin"), vec![1u8; 1000]).unwrap();
        }
        base
    }

    /// Pfad → (Ordner?, logisch, belegt, Dateien, Ordner) für jeden Knoten.
    fn tree_summary(store: &TreeStore) -> Vec<(PathBuf, bool, u64, u64, u32, u32)> {
        let mut out = Vec::new();
        let mut stack = vec![NodeId::ROOT];
        while let Some(id) = stack.pop() {
            let n = store.get(id).unwrap();
            out.push((
                store.full_path(id),
                n.is_dir(),
                n.logical_size,
                n.allocated_size,
                n.file_count,
                n.dir_count,
            ));
            stack.extend(store.children(id));
        }
        out.sort();
        out
    }

    /// Paralleles Einlesen (Unterordner werden schon beim Lesen eingereiht) liefert denselben
    /// Baum wie der einfache 1-Thread-Scan – auch bei tiefen, breiten Bäumen.
    #[test]
    fn parallel_scan_builds_same_tree_as_single_thread() {
        let base = std::env::temp_dir().join(format!("dirsize-par-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for a in 0..12 {
            for b in 0..6 {
                let mut dir = base.join(format!("a{a}")).join(format!("b{b}"));
                for c in 0..(a % 4) {
                    dir = dir.join(format!("deep{c}"));
                }
                std::fs::create_dir_all(&dir).unwrap();
                for f in 0..(a + b) {
                    std::fs::write(dir.join(format!("f{f}.dat")), vec![0u8; 100 * (f + 1)])
                        .unwrap();
                }
            }
            std::fs::write(base.join(format!("top{a}.txt")), b"x").unwrap();
        }
        let single = scan_path(
            &base,
            &ScanOptions {
                threads: 1,
                ..ScanOptions::default()
            },
        )
        .unwrap();
        let expected = tree_summary(&single.store);
        for _ in 0..5 {
            let multi = scan_path(
                &base,
                &ScanOptions {
                    threads: 8,
                    ..ScanOptions::default()
                },
            )
            .unwrap();
            assert_eq!(tree_summary(&multi.store), expected);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Ein Unterordner, der vor seinem Elternordner fertig gelesen ist, wird geparkt und mit dem
    /// Elternordner eingetragen.
    #[test]
    fn child_finished_before_parent_is_parked_then_inserted() {
        use backend::BatchEntry;
        let entry = |is_dir: bool, size: u64| BatchEntry {
            name_offset: 0,
            name_len: 0,
            is_dir,
            is_symlink: false,
            has_error: false,
            logical_size: size,
            allocated_size: size,
            mtime_secs: 0,
            dev: 1,
            ino: 0,
            nlink: 1,
        };
        let mut store = TreeStore::with_capacity(PathBuf::from("/r"), 0, 0, 16);
        let mut tbl = SlotTable::default();
        tbl.set(0, NodeId::ROOT);
        let progress = ScanProgress::default();
        let next = AtomicU32::new(10);
        let mut late = Vec::new();

        // Enkel (Platz 2) und Kind (Platz 1) kommen vor dem Elternordner (Platz 0).
        let mut grandchild = DirBatch::default();
        grandchild.push(b"g.bin", entry(false, 7));
        commit_slot(
            &mut store,
            &mut tbl,
            2,
            PathBuf::from("/r/sub/deep"),
            &mut grandchild,
            &progress,
            &next,
            &mut late,
        );
        let mut child = DirBatch::default();
        child.push(b"b.bin", entry(false, 30));
        child.push(b"deep", entry(true, 0));
        child.set_last_dir_slot(2);
        commit_slot(
            &mut store,
            &mut tbl,
            1,
            PathBuf::from("/r/sub"),
            &mut child,
            &progress,
            &next,
            &mut late,
        );
        assert_eq!(tbl.pending.len(), 2);
        assert_eq!(store.live_nodes(), 1);

        let mut parent = DirBatch::default();
        parent.push(b"a.bin", entry(false, 5));
        parent.push(b"sub", entry(true, 0));
        parent.set_last_dir_slot(1);
        parent.push(b"later", entry(true, 0)); // vom Backend nicht eingereiht
        commit_slot(
            &mut store,
            &mut tbl,
            0,
            PathBuf::from("/r"),
            &mut parent,
            &progress,
            &next,
            &mut late,
        );
        assert!(tbl.pending.is_empty());
        assert_eq!(store.live_nodes(), 7);
        let root = store.get(NodeId::ROOT).unwrap();
        assert_eq!(root.logical_size, 42);
        assert_eq!(root.file_count, 3);
        assert_eq!(late, vec![(10, PathBuf::from("/r/later"))]);
        let deep = tbl.node(2);
        assert_eq!(store.full_path(deep), PathBuf::from("/r/sub/deep"));
        assert_eq!(store.get(deep).unwrap().logical_size, 7);
    }

    /// Ausgelassene Ordner werden nicht gelesen, aber als Knoten markiert; Ordner ohne
    /// Leserechte landen in `denied_dirs`.
    #[cfg(unix)]
    #[test]
    fn excluded_dirs_are_skipped_and_denied_dirs_reported() {
        use dirsize_core::exclude::{ExcludeEntry, ExcludeKind};
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("dirsize-excl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["keep/sub", "skipme/deep", "x/node_modules/pkg", "locked"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("keep/sub/a.bin"), vec![1u8; 3000]).unwrap();
        std::fs::write(base.join("skipme/deep/b.bin"), vec![1u8; 5000]).unwrap();
        std::fs::write(base.join("x/node_modules/pkg/c.js"), vec![1u8; 700]).unwrap();
        std::fs::set_permissions(base.join("locked"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        // Als root greifen Unix-Rechte nicht; dann nur das Auslassen prüfen.
        let can_be_denied = std::fs::read_dir(base.join("locked")).is_err();

        let entries = [
            ExcludeEntry::new(ExcludeKind::Manual, base.join("skipme").to_str().unwrap()).unwrap(),
            ExcludeEntry::new(ExcludeKind::Manual, "node_modules").unwrap(),
        ];
        let exclude = Arc::new(dirsize_core::exclude::ExcludeSet::new(&entries));
        for threads in [1, 8] {
            let res = scan_path(
                &base,
                &ScanOptions {
                    threads,
                    exclude: Arc::clone(&exclude),
                    ..ScanOptions::default()
                },
            )
            .unwrap();
            let st = &res.store;
            let skip = st.find_node_by_path(&base.join("skipme")).unwrap();
            assert!(st.is_excluded(skip), "threads={threads}");
            assert_eq!(st.children(skip).count(), 0);
            let nm = st.find_node_by_path(&base.join("x/node_modules")).unwrap();
            assert!(st.is_excluded(nm));
            assert_eq!(st.excluded_count(), 2);
            let keep = st.find_node_by_path(&base.join("keep")).unwrap();
            assert!(!st.is_excluded(keep));
            assert_eq!(st.get(NodeId::ROOT).unwrap().logical_size, 3000);
            if can_be_denied {
                assert_eq!(
                    res.denied_dirs,
                    vec![DeniedDir {
                        path: base.join("locked"),
                        protected: false
                    }]
                );
            }
        }
        // Der Startordner selbst wird gelesen, auch wenn er auf der Liste steht.
        let only_root = Arc::new(dirsize_core::exclude::ExcludeSet::new(&[
            ExcludeEntry::new(ExcludeKind::Manual, base.join("skipme").to_str().unwrap()).unwrap(),
        ]));
        let res = scan_path(
            &base.join("skipme"),
            &ScanOptions {
                threads: 4,
                exclude: only_root,
                ..ScanOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.store.get(NodeId::ROOT).unwrap().logical_size, 5000);
        std::fs::set_permissions(base.join("locked"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn pause_holds_workers_and_stop_returns_partial_tree() {
        let base = temp_tree("pause", 40);
        for threads in [1, 4] {
            let progress = Arc::new(ScanProgress::default());
            progress.set_paused(true);
            let p2 = Arc::clone(&progress);
            let b2 = base.clone();
            let opts = ScanOptions {
                threads,
                ..ScanOptions::default()
            };
            let h = std::thread::spawn(move || scan_path_with_progress(&b2, &opts, p2));
            std::thread::sleep(Duration::from_millis(150));
            assert_eq!(progress.dirs_completed.load(Ordering::Relaxed), 0, "paused");
            progress.cancel();
            let res = h
                .join()
                .unwrap()
                .expect("stopped scan still returns a tree");
            assert_eq!(res.store.root().file_count, 0);
            assert!(progress.cancelled.load(Ordering::Relaxed));
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn snapshot_is_a_prefix_of_the_final_tree() {
        let base = temp_tree("snap", 30);
        for threads in [1, 4] {
            let progress = Arc::new(ScanProgress::default());
            progress.request_snapshot();
            let opts = ScanOptions {
                threads,
                ..ScanOptions::default()
            };
            let res = scan_path_with_progress(&base, &opts, Arc::clone(&progress)).unwrap();
            let snap = progress
                .take_snapshot()
                .expect("snapshot taken after first folder");
            assert!(snap.len() <= res.store.len());
            // Node ids of the copy point at the same entries in the final tree.
            for i in 0..snap.len() as u32 {
                let id = NodeId(i);
                assert_eq!(snap.full_path(id), res.store.full_path(id));
            }
            assert_eq!(res.store.root().file_count, 30);
            assert!(progress.take_snapshot().is_none());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn reclaimable_follows_selected_names_including_out_of_scan_links() {
        use std::{fs, os::unix::fs::MetadataExt};
        let tmp = dirsize_core::temp_dir::TempDir::new().unwrap();
        let base = tmp.path().join("tree");
        let a = base.join("a");
        let b = base.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let file = a.join("payload");
        fs::write(&file, vec![42u8; 65536]).unwrap();
        fs::hard_link(&file, a.join("second")).unwrap();
        fs::hard_link(&file, b.join("third")).unwrap();
        let blocks = |p: &std::path::Path| fs::metadata(p).unwrap().blocks() * 512;
        let size = blocks(&file);
        assert!(size > 0);
        let mut store = scan_path(&base, &Default::default()).unwrap().store;
        let left = store.find_node_by_path(&a).unwrap();
        let right = store.find_node_by_path(&b).unwrap();
        let estimate = |store: &TreeStore, ids: &[NodeId]| {
            store.reclaimable_sizes(ids).into_iter().sum::<u64>()
        };
        assert_eq!(estimate(&store, &[left]), blocks(&a));
        assert_eq!(estimate(&store, &[right]), blocks(&b));
        assert_eq!(
            estimate(&store, &[right, left]),
            blocks(&a) + blocks(&b) + size
        );
        let local = scan_path(&a, &Default::default()).unwrap().store;
        assert_eq!(local.root().allocated_size, blocks(&a) + size);
        assert_eq!(estimate(&local, &[NodeId::ROOT]), blocks(&a));
        store.replace_subtree(left, &local).unwrap();
        assert_eq!(
            estimate(&store, &[left, right]),
            blocks(&a) + blocks(&b) + size
        );
        let mut moved = store.clone();
        moved.forget_subtree(right).unwrap();
        assert_eq!(estimate(&moved, &[left]), blocks(&a));
        assert_eq!(
            moved.delete_subtree(left).unwrap().freed_allocated,
            blocks(&a)
        );
        store.delete_subtree(right).unwrap();
        assert_eq!(estimate(&store, &[left]), blocks(&a) + size);
        assert_eq!(
            store.delete_subtree(left).unwrap().freed_allocated,
            blocks(&a) + size
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_root_directory_is_followed() {
        let base = std::env::temp_dir().join(format!("dirsize-symroot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        std::fs::write(real.join("sub").join("a.bin"), vec![1u8; 10_000]).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // Symlinks *innerhalb* des Baums dürfen nicht verfolgt werden (kein Zyklus)
        std::os::unix::fs::symlink(&real, real.join("loop")).unwrap();

        for backend in [BackendKind::Auto, BackendKind::Portable] {
            let opts = ScanOptions {
                backend,
                ..ScanOptions::default()
            };
            let via_link = scan_path(&link, &opts).expect("Symlink-Root muss scannbar sein");
            let direct = scan_path(&real, &opts).unwrap();
            assert_eq!(
                via_link.store.root().logical_size,
                direct.store.root().logical_size
            );
            assert!(via_link.store.root().logical_size >= 10_000);
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[derive(Clone, Debug)]
pub struct MountInfo {
    pub label: String,
    pub path: PathBuf,
    pub space: Option<FilesystemSpace>,
}

/// Zero-Dependency Erkennung realer Laufwerke / Mountpoints + Home-Verzeichnis
/// (geteilt von GUI-Laufwerksliste und MCP-Server).
pub fn discover_mounts() -> Vec<MountInfo> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let home_dir = std::env::var("HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|s| !s.is_empty()));
    if let Some(home) = home_dir {
        let p = PathBuf::from(home);
        if p.exists() && seen.insert(p.clone()) {
            let space = filesystem_space(&p);
            out.push(MountInfo {
                label: "Home".into(),
                path: p,
                space,
            });
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(content) = std::fs::read_to_string("/proc/mounts") {
            const REAL_FS: &[&str] = &[
                "ext4", "ext3", "ext2", "btrfs", "xfs", "zfs", "ntfs", "ntfs3", "fuseblk", "vfat",
                "exfat", "f2fs", "reiserfs",
            ];
            for line in content.lines() {
                let mut parts = line.split_whitespace();
                let _dev = parts.next();
                let Some(mp) = parts.next() else { continue };
                let Some(fs_type) = parts.next() else {
                    continue;
                };
                if !REAL_FS.contains(&fs_type) {
                    continue;
                }
                // Ignoriere Snap/Boot/Container-Untermounts
                if mp.starts_with("/snap/")
                    || mp.starts_with("/boot")
                    || mp.starts_with("/var/lib/docker")
                    || mp.starts_with("/run/")
                {
                    continue;
                }
                let decoded = mp.replace("\\040", " ");
                let p = PathBuf::from(&decoded);
                if p.exists() && seen.insert(p.clone()) {
                    let label = if decoded == "/" { "/".into() } else { decoded };
                    let space = filesystem_space(&p);
                    out.push(MountInfo {
                        label,
                        path: p,
                        space,
                    });
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let root = PathBuf::from("/");
        if seen.insert(root.clone()) {
            let space = filesystem_space(&root);
            out.push(MountInfo {
                label: "/".into(),
                path: root,
                space,
            });
        }
        if let Ok(rd) = std::fs::read_dir("/Volumes") {
            for e in rd.flatten() {
                let p = e.path();
                if seen.insert(p.clone()) {
                    let space = filesystem_space(&p);
                    out.push(MountInfo {
                        label: e.file_name().to_string_lossy().into_owned(),
                        path: p,
                        space,
                    });
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        for letter in b'C'..=b'Z' {
            let s = format!("{}:\\", letter as char);
            let p = PathBuf::from(&s);
            if p.exists() && seen.insert(p.clone()) {
                let space = filesystem_space(&p);
                out.push(MountInfo {
                    label: s,
                    path: p,
                    space,
                });
            }
        }
    }

    out
}

#[cfg(target_os = "linux")]
#[test]
fn adaptive_reads_require_sustained_waits_and_a_backlog() {
    assert!(stalled(32, 40_000_000, 5_000_000, 100, 8));
    assert!(!stalled(32, 40_000_000, 35_000_000, 100, 8));
    assert!(!stalled(32, 40_000_000, 5_000_000, 4, 8));
    assert!(!stalled(8, 40_000_000, 5_000_000, 100, 8));
}
