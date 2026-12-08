pub mod backend;
pub mod ntfs;

pub use backend::ScanErrorEntry;
use backend::{DirBatch, FsBackend};
use dirsize_core::{EntrySpec, NodeId, TreeStore};
use std::collections::{HashSet, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Wählbares Scanner-Backend (jederzeit austauschbar).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum BackendKind {
    Auto,
    LinuxPosix,
    LinuxIoUring,
    Portable,
}

impl BackendKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "posix" | "statx" | "linux-posix" => Some(Self::LinuxPosix),
            "io-uring" | "iouring" | "uring" => Some(Self::LinuxIoUring),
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
    /// Anzahl Worker-Threads (`0` = automatisch `min(available_parallelism, 8)`).
    pub threads: usize,
    /// Gewünschtes Backend (`Auto` nutzt unter Linux `posix` – im Benchmark schneller als
    /// `io_uring` bei warmem Cache; `io_uring` nur explizit per `--backend io-uring`).
    pub backend: BackendKind,
    /// Geschätzte Knotenanzahl für Vorallokation.
    pub estimated_nodes: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            one_file_system: true,
            skip_pseudo_fs: true,
            threads: 0,
            backend: BackendKind::Auto,
            estimated_nodes: 4096,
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

/// Ergebnis eines vollständigen Scans inkl. Telemetrie.
#[derive(Debug)]
pub struct ScanResult {
    pub store: TreeStore,
    pub backend_name: &'static str,
    pub threads_used: usize,
    pub elapsed: Duration,
    pub errors: u64,
    pub error_samples: Vec<ScanErrorEntry>,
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

    // Windows: native `FindFirstFileExW` listing (no per-file open), `portable` stays selectable.
    #[cfg(windows)]
    match kind {
        BackendKind::Portable => Arc::new(backend::portable::PortableStdBackend),
        _ => Arc::new(backend::windows::WindowsFindBackend),
    }

    #[cfg(not(any(target_os = "linux", windows)))]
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

struct WorkQueueState {
    queue: VecDeque<(NodeId, PathBuf)>,
    in_flight: usize,
    done: bool,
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
    // Windows, whole drive, run as administrator: NTFS master file table instead of listing.
    #[cfg(windows)]
    if options.backend == BackendKind::Auto {
        if let Some(store) = backend::windows::try_mft_scan(path, &progress) {
            progress.finished.store(true, Ordering::Release);
            return Ok(ScanResult {
                store,
                backend_name: "windows-ntfs-mft",
                threads_used: 1,
                elapsed: started.elapsed(),
                errors: 0,
                error_samples: Vec::new(),
            });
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

    let avail = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    // System-Schutz: maximal ~95 % der CPU-Threads (mindestens 1 Thread für OS/Desktop frei lassen!)
    let safe_max = ((avail as f64) * 0.95)
        .floor()
        .min(avail.saturating_sub(1) as f64)
        .max(1.0) as usize;
    let threads = if options.threads > 0 {
        options.threads.clamp(1, safe_max)
    } else {
        safe_max.min(8)
    };

    let store = Arc::new(Mutex::new(TreeStore::with_capacity(
        path.to_path_buf(),
        root_meta.allocated_size,
        root_meta.mtime_secs,
        options.estimated_nodes,
    )));
    let error_samples = Arc::new(Mutex::new(Vec::<ScanErrorEntry>::new()));

    let mut init_queue = VecDeque::with_capacity(256);
    init_queue.push_back((NodeId::ROOT, path.to_path_buf()));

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

    // 1-Thread-Fast-Path vermeidet Thread-Spawn-Overhead (z. B. bei kleinen Subtree-Refreshes!)
    if threads == 1 {
        let mut worker = backend.new_worker();
        let mut batch = DirBatch::with_capacity(256);
        let mut local_queue = VecDeque::with_capacity(256);
        local_queue.push_back((NodeId::ROOT, path.to_path_buf()));
        let mut st = store.lock().unwrap();

        while let Some((dir_id, dir_path)) = local_queue.pop_front() {
            if !progress.wait_while_paused() {
                break;
            }
            worker.scan_dir(&dir_path, root_dev, skip_pseudo, &mut batch);
            if !batch.error_samples.is_empty() {
                let mut errs = error_samples.lock().unwrap();
                for sample in &batch.error_samples {
                    if errs.len() < 200 {
                        errs.push(sample.clone());
                    }
                }
            }
            let prev_len = local_queue.len();
            commit_batch(
                &mut st,
                dir_id,
                &dir_path,
                &batch,
                &progress,
                &mut local_queue,
            );
            progress.maybe_snapshot(&st);
            let added_dirs = (local_queue.len() - prev_len) as u64;
            if added_dirs > 0 {
                progress
                    .dirs_discovered
                    .fetch_add(added_dirs, Ordering::Relaxed);
            }
            progress.dirs_completed.fetch_add(1, Ordering::Relaxed);
        }
        drop(st);
    } else {
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            let backend_ref = Arc::clone(&backend);
            let work_ref = Arc::clone(&work);
            let store_ref = Arc::clone(&store);
            let progress_ref = Arc::clone(&progress);
            let errors_ref = Arc::clone(&error_samples);

            handles.push(std::thread::spawn(move || {
                // Linux: Scanner-Worker sanft auf nice +5 setzen, damit Desktop/UI/Audio nie ruckeln
                #[cfg(target_os = "linux")]
                unsafe {
                    let _ = libc::setpriority(libc::PRIO_PROCESS, 0, 5);
                }
                let mut worker = backend_ref.new_worker();
                let mut batch = DirBatch::with_capacity(256);
                let mut child_dirs: Vec<(NodeId, PathBuf)> = Vec::with_capacity(64);

                loop {
                    if !progress_ref.wait_while_paused() {
                        let (lock, cvar) = &*work_ref;
                        lock.lock().unwrap().done = true;
                        cvar.notify_all();
                        return;
                    }
                    let (dir_id, dir_path) = {
                        let (lock, cvar) = &*work_ref;
                        let mut wq = lock.lock().unwrap();
                        loop {
                            if progress_ref.cancelled.load(Ordering::Relaxed) {
                                wq.done = true;
                                cvar.notify_all();
                                return;
                            }
                            if let Some(task) = wq.queue.pop_front() {
                                wq.in_flight += 1;
                                break task;
                            }
                            if wq.done || wq.in_flight == 0 {
                                wq.done = true;
                                cvar.notify_all();
                                return;
                            }
                            wq = cvar.wait(wq).unwrap();
                        }
                    };

                    // 100 % lock-freier paralleler I/O-Scan dieses Verzeichnisses
                    worker.scan_dir(&dir_path, root_dev, skip_pseudo, &mut batch);

                    if !batch.error_samples.is_empty() {
                        let mut errs = errors_ref.lock().unwrap();
                        for sample in &batch.error_samples {
                            if errs.len() < 200 {
                                errs.push(sample.clone());
                            }
                        }
                    }

                    // Ein einzelner ultrakurzer Lock-Commit pro ganzem Verzeichnis
                    child_dirs.clear();
                    {
                        let mut st = store_ref.lock().unwrap();
                        commit_batch_vec(
                            &mut st,
                            dir_id,
                            &dir_path,
                            &batch,
                            &progress_ref,
                            &mut child_dirs,
                        );
                        progress_ref.maybe_snapshot(&st);
                    }

                    // Entdeckte Unterverzeichnisse einreihen & Worker-Status aktualisieren
                    {
                        let (lock, cvar) = &*work_ref;
                        let mut wq = lock.lock().unwrap();
                        let pushed = child_dirs.len();
                        if pushed > 0 {
                            progress_ref
                                .dirs_discovered
                                .fetch_add(pushed as u64, Ordering::Relaxed);
                        }
                        progress_ref.dirs_completed.fetch_add(1, Ordering::Relaxed);
                        for item in child_dirs.drain(..) {
                            wq.queue.push_back(item);
                        }
                        wq.in_flight -= 1;
                        if pushed > 0 {
                            if pushed == 1 {
                                cvar.notify_one();
                            } else {
                                cvar.notify_all();
                            }
                        } else if wq.queue.is_empty() && wq.in_flight == 0 {
                            wq.done = true;
                            cvar.notify_all();
                        }
                    }
                }
            }));
        }

        for h in handles {
            let _ = h.join();
        }
    }

    progress.finished.store(true, Ordering::Release);
    let final_store = Arc::try_unwrap(store)
        .expect("alle Scanner-Worker beendet")
        .into_inner()
        .unwrap();

    let final_errors = Arc::try_unwrap(error_samples)
        .expect("alle Scanner-Worker beendet")
        .into_inner()
        .unwrap();

    Ok(ScanResult {
        store: final_store,
        backend_name: backend.name(),
        threads_used: threads,
        elapsed: started.elapsed(),
        errors: progress.errors.load(Ordering::Relaxed),
        error_samples: final_errors,
    })
}

fn commit_batch(
    store: &mut TreeStore,
    dir_id: NodeId,
    dir_path: &Path,
    batch: &DirBatch,
    progress: &ScanProgress,
    out_dirs: &mut VecDeque<(NodeId, PathBuf)>,
) {
    let mut sum_logical = 0u64;
    let mut sum_allocated = 0u64;
    let mut sum_files = 0u32;
    let mut sum_dirs = 0u32;

    for e in &batch.entries {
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
            out_dirs.push_back((added.id, dir_path.join(bytes_to_os_str(name))));
        }
    }

    // Nur 1 einziger Ancestor-Walk pro ganzem Verzeichnis!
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

fn commit_batch_vec(
    store: &mut TreeStore,
    dir_id: NodeId,
    dir_path: &Path,
    batch: &DirBatch,
    progress: &ScanProgress,
    out_dirs: &mut Vec<(NodeId, PathBuf)>,
) {
    let mut sum_logical = 0u64;
    let mut sum_allocated = 0u64;
    let mut sum_files = 0u32;
    let mut sum_dirs = 0u32;

    for e in &batch.entries {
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
            out_dirs.push((added.id, dir_path.join(bytes_to_os_str(name))));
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
