mod checked_delete;
mod min_size;
use dirsize_core::{
    copy_path_to_dir, move_path_to_dir, undo_action, ActionKind, ActionLog, ActionLogEntry,
    DeleteDelta, DeleteMode, DeleteProvider, MemoryStats, NodeId, RefreshDelta,
    SystemDeleteProvider, TreeStore,
};
use dirsize_scanner::{
    scan_path, scan_path_with_progress, ScanErrorEntry, ScanOptions, ScanProgress, ScanResult,
};
pub use min_size::{LargeRows, Rest};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Anzeigemodus der Größen (Standard: `Allocated` = belegter Speicherplatz wie `du` / TreeSize).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SizeMode {
    Allocated,
    Logical,
}

/// Sortierkriterium innerhalb jedes aufgeklappten Ordners.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SortKey {
    Allocated,
    Logical,
    Name,
    Files,
    Dirs,
    Modified,
}

/// Start-Sortierung aus den Einstellungen (`default_sort=size|name|modified`).
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum DefaultSort {
    /// Größte zuerst (Analyse-Standard); folgt dem Größenmodus belegt/logisch.
    #[default]
    Size,
    /// Ordner zuerst, dann A–Z (Dateimanager-Standard).
    Name,
    /// Neueste zuerst.
    Modified,
}

impl DefaultSort {
    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "size" => Some(Self::Size),
            "name" => Some(Self::Name),
            "modified" => Some(Self::Modified),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Size => "size",
            Self::Name => "name",
            Self::Modified => "modified",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Size => Self::Name,
            Self::Name => Self::Modified,
            Self::Modified => Self::Size,
        }
    }

    /// Passendes `Command::SetSort` für den aktuellen Größenmodus.
    pub fn command(self, size_mode: SizeMode) -> Command {
        let (key, descending) = match (self, size_mode) {
            (Self::Size, SizeMode::Allocated) => (SortKey::Allocated, true),
            (Self::Size, SizeMode::Logical) => (SortKey::Logical, true),
            (Self::Name, _) => (SortKey::Name, false),
            (Self::Modified, _) => (SortKey::Modified, true),
        };
        Command::SetSort { key, descending }
    }
}

/// Eine flache, sofort renderbare Zeile im virtuellen Tree-Table der View.
#[derive(Copy, Clone, Debug)]
pub struct VisibleRow {
    pub id: NodeId,
    pub depth: u16,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_hardlink_deduped: bool,
    pub is_expanded: bool,
    pub has_children: bool,
    pub logical_size: u64,
    pub allocated_size: u64,
    pub mtime_secs: i64,
    pub file_count: u32,
    pub dir_count: u32,
    pub percent_of_parent: f32,
    pub percent_of_root: f32,
}

/// Unidirectional Data Flow: alle UI-Aktionen laufen als explizite Commands ins ViewModel.
#[derive(Clone, Debug)]
pub enum Command {
    ScanSync { path: PathBuf, options: ScanOptions },
    RefreshSubtree { id: NodeId, options: ScanOptions },
    DeleteNode { id: NodeId, mode: DeleteMode },
    MoveNode { id: NodeId, target_dir: PathBuf },
    CopyNode { id: NodeId, target_dir: PathBuf },
    UndoLogEntry(ActionLogEntry),
    ToggleExpand(NodeId),
    ExpandToDepth(u16),
    CollapseAll,
    RevealNode(NodeId),
    SetSort { key: SortKey, descending: bool },
    SetSizeMode(SizeMode),
    SetFilter(String),
    SetShowHidden(bool),
    Select(Option<NodeId>),
}

/// Ergebnis einer ausgeführten ViewModel-Aktion (inkl. gemessener Latenz).
#[derive(Debug)]
pub enum CommandOutcome {
    Scanned {
        backend: &'static str,
        threads: usize,
        elapsed: Duration,
        nodes: usize,
        errors: u64,
        error_samples: Vec<ScanErrorEntry>,
        /// Ordner ohne Lesezugriff (für „Ordner ohne Zugriff auslassen“).
        denied_dirs: Vec<dirsize_scanner::DeniedDir>,
    },
    Refreshed {
        id: NodeId,
        delta: RefreshDelta,
        scan_elapsed: Duration,
        merge_elapsed: Duration,
    },
    Deleted {
        id: NodeId,
        delta: DeleteDelta,
        os_elapsed: Duration,
        tree_elapsed: Duration,
    },
    Moved {
        id: NodeId,
        destination: PathBuf,
        delta: DeleteDelta,
        os_elapsed: Duration,
        tree_elapsed: Duration,
        target_dir_node: Option<NodeId>,
    },
    Copied {
        id: NodeId,
        destination: PathBuf,
        bytes: u64,
        items: u32,
        os_elapsed: Duration,
        target_dir_node: Option<NodeId>,
    },
    Undone {
        restored_path: PathBuf,
        refresh_dirs: Vec<NodeId>,
    },
    ViewUpdated,
    /// Live view: a newer copy of the tree scanned so far was loaded (`first` = first one of
    /// this scan, which replaced the previous tree).
    LiveSnapshot {
        first: bool,
    },
}

/// Laufender asynchroner Hintergrund-Scan (bereit für 60-FPS-GUI-Polling in Meilenstein 2).
pub struct AsyncScanHandle {
    pub progress: Arc<ScanProgress>,
    pub started: Instant,
    rx: mpsc::Receiver<Result<ScanResult, String>>,
}

impl AsyncScanHandle {
    pub fn try_finish(&self) -> Option<Result<ScanResult, String>> {
        self.rx.try_recv().ok()
    }
}

/// Laufender asynchroner Subtree-Refresh (blockiert die GUI nicht).
pub struct AsyncRefreshHandle {
    pub target_id: NodeId,
    pub progress: Arc<ScanProgress>,
    pub started: Instant,
    rx: mpsc::Receiver<Result<ScanResult, String>>,
}

impl AsyncRefreshHandle {
    pub fn try_finish(&self) -> Option<Result<ScanResult, String>> {
        self.rx.try_recv().ok()
    }
}

/// Maximale Anzahl gecachter Ordner-Zeilenlisten (Hauptansicht, Tastaturnavigation, Navbar …).
const CHILDREN_CACHE_SLOTS: usize = 4;

struct ChildRowsCacheEntry {
    tree: bool,
    dir: NodeId,
    epoch: u64,
    generation: u64,
    rows: Arc<[VisibleRow]>,
}

/// Read-Optimized ViewModel: trennt Geschäftslogik & Projektion strikt von der GUI/CLI/FFI.
pub struct ViewModel {
    store: Option<TreeStore>,
    cached_memory_stats: Option<(u64, MemoryStats)>,
    delete_provider: Arc<dyn DeleteProvider>,
    audit_log_enabled: bool,
    expanded: HashSet<NodeId>,
    selected: Option<NodeId>,
    sort_key: SortKey,
    sort_desc: bool,
    size_mode: SizeMode,
    filter: String,
    show_hidden: bool,
    visible_rows: Vec<VisibleRow>,
    projected_generation: u64,
    projection_dirty: bool,
    /// Wird bei jeder Zustandsänderung erhöht, die Zeilen beeinflusst (Sortierung, Filter,
    /// Aufklappen, neuer Baum, Löschen …) – Schlüssel für den `children_rows`-Cache.
    rows_epoch: u64,
    children_cache: std::sync::Mutex<Vec<ChildRowsCacheEntry>>,
    large_cache: min_size::Cache,
    last_projection_elapsed: Duration,
    active_scan: Option<AsyncScanHandle>,
    active_refresh: Option<AsyncRefreshHandle>,
    /// Show the tree while a full scan is still running (copies of the partial tree).
    live_scan: bool,
    /// A partial tree of the running scan is loaded (node ids stay valid until it ends).
    live_shown: bool,
    last_snapshot_request: Option<Instant>,
    last_scan_stopped: bool,
    last_scan_live: bool,
}

impl Default for ViewModel {
    fn default() -> Self {
        Self::new(Arc::new(SystemDeleteProvider))
    }
}

impl ViewModel {
    pub fn new(delete_provider: Arc<dyn DeleteProvider>) -> Self {
        Self {
            store: None,
            cached_memory_stats: None,
            delete_provider,
            audit_log_enabled: true,
            expanded: HashSet::new(),
            selected: None,
            sort_key: SortKey::Allocated,
            sort_desc: true,
            size_mode: SizeMode::Allocated,
            filter: String::new(),
            show_hidden: true,
            visible_rows: Vec::new(),
            projected_generation: 0,
            projection_dirty: true,
            rows_epoch: 0,
            children_cache: std::sync::Mutex::new(Vec::new()),
            large_cache: Default::default(),
            last_projection_elapsed: Duration::ZERO,
            active_scan: None,
            active_refresh: None,
            live_scan: false,
            live_shown: false,
            last_snapshot_request: None,
            last_scan_stopped: false,
            last_scan_live: false,
        }
    }

    /// Turns the live view of running full scans on or off (off by default).
    pub fn set_live_scan(&mut self, on: bool) {
        self.live_scan = on;
    }

    /// `true` if the last finished full scan was stopped early (the tree is partial).
    pub fn last_scan_stopped(&self) -> bool {
        self.last_scan_stopped
    }

    /// `true` if the last finished full scan had been shown live (the view was kept).
    pub fn last_scan_was_live(&self) -> bool {
        self.last_scan_live
    }

    /// `true` while the tree shown is a partial copy of a scan that is still running.
    pub fn is_live_partial(&self) -> bool {
        self.live_shown && self.active_scan.is_some()
    }

    /// Pauses or resumes the running scan or refresh.
    pub fn set_scan_paused(&mut self, paused: bool) {
        if let Some(h) = &self.active_scan {
            h.progress.set_paused(paused);
        }
        if let Some(h) = &self.active_refresh {
            h.progress.set_paused(paused);
        }
    }

    pub fn scan_paused(&self) -> bool {
        self.active_scan_progress()
            .is_some_and(|(p, _)| p.is_paused())
    }

    /// Loads a newer tree of the same scan; node ids are stable while a scan only adds
    /// entries, so expanded folders and the selection stay as they are.
    fn install_same_scan_tree(&mut self, mut store: TreeStore) {
        if let Some(old) = &self.store {
            store.ensure_generation_above(old.generation());
        }
        let len = store.len();
        self.expanded.retain(|id| (id.0 as usize) < len);
        if self.selected.is_some_and(|id| (id.0 as usize) >= len) {
            self.selected = Some(NodeId::ROOT);
        }
        self.store = Some(store);
        self.invalidate_rows();
    }

    /// Ändert sich bei jeder Änderung am Baum selbst (Scan, Refresh, Löschen …), nicht bei Ansichtswechseln.
    pub fn tree_generation(&self) -> u64 {
        self.store.as_ref().map_or(0, |s| s.generation())
    }

    #[inline]
    fn invalidate_rows(&mut self) {
        self.projection_dirty = true;
        self.rows_epoch = self.rows_epoch.wrapping_add(1);
    }

    /// Steuert, ob Löschaktionen ins persistente Audit-Log geschrieben werden (Standard: `true`).
    pub fn set_audit_log_enabled(&mut self, enabled: bool) {
        self.audit_log_enabled = enabled;
    }

    /// Übernimmt einen bereits erstellten `TreeStore` direkt ins ViewModel.
    pub fn load_store(&mut self, store: TreeStore) {
        self.cached_memory_stats = None;
        self.store = Some(store);
        self.expanded.clear();
        self.expanded.insert(NodeId::ROOT);
        self.selected = Some(NodeId::ROOT);
        self.invalidate_rows();
    }

    pub fn store(&self) -> Option<&TreeStore> {
        self.store.as_ref()
    }

    pub fn memory_stats(&mut self) -> Option<MemoryStats> {
        let store = self.store.as_ref()?;
        let generation = store.generation();
        if let Some((cached_generation, stats)) = self.cached_memory_stats {
            if cached_generation == generation {
                return Some(stats);
            }
        }
        let stats = store.memory_stats();
        self.cached_memory_stats = Some((generation, stats));
        Some(stats)
    }

    pub fn size_mode(&self) -> SizeMode {
        self.size_mode
    }

    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }

    pub fn sort_key(&self) -> SortKey {
        self.sort_key
    }

    pub fn sort_desc(&self) -> bool {
        self.sort_desc
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn selected(&self) -> Option<NodeId> {
        self.selected
    }

    pub fn last_projection_elapsed(&self) -> Duration {
        self.last_projection_elapsed
    }

    pub fn is_busy(&self) -> bool {
        self.active_scan.is_some() || self.active_refresh.is_some()
    }

    pub fn cancel_active_job(&mut self) {
        if let Some(h) = &self.active_scan {
            h.progress.cancel();
        }
        if let Some(h) = &self.active_refresh {
            h.progress.cancel();
        }
    }

    /// Startet einen nicht-blockierenden Hintergrund-Scan (für GUI-Eventloops).
    /// `expected_bytes` (optional) ermöglicht eine präzise `%`-Fortschrittsanzeige (z. B. bei Mountpoints oder Rescan).
    pub fn start_scan_async(
        &mut self,
        path: PathBuf,
        options: ScanOptions,
        expected_bytes: Option<u64>,
    ) {
        self.cancel_active_job();
        self.active_refresh = None;
        self.live_shown = false;
        self.last_snapshot_request = None;
        let progress = Arc::new(ScanProgress::default());
        let known_bytes = expected_bytes.or_else(|| {
            self.store
                .as_ref()
                .filter(|s| s.root_path() == path)
                .map(|s| s.root().allocated_size)
        });
        if let Some(exp) = known_bytes {
            progress
                .expected_bytes
                .store(exp, std::sync::atomic::Ordering::Relaxed);
        }
        let progress_clone = Arc::clone(&progress);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let res = scan_path_with_progress(&path, &options, progress_clone);
            let _ = tx.send(res);
        });
        self.active_scan = Some(AsyncScanHandle {
            progress,
            started: Instant::now(),
            rx,
        });
    }

    /// Startet einen nicht-blockierenden Subtree-Refresh auf genau einem Ordner (`F5`).
    pub fn start_refresh_subtree_async(
        &mut self,
        id: NodeId,
        options: ScanOptions,
    ) -> Result<(), String> {
        let (target_path, old_alloc) = {
            let store = self.store.as_ref().ok_or("kein Baum geladen")?;
            let node = store.get(id).ok_or("ungültige NodeId")?;
            if !node.is_dir() {
                return Err("Subtree-Refresh nur auf Verzeichnissen möglich".into());
            }
            (store.full_path(id), node.allocated_size)
        };
        let progress = Arc::new(ScanProgress::default());
        if old_alloc > 0 {
            progress
                .expected_bytes
                .store(old_alloc, std::sync::atomic::Ordering::Relaxed);
        }
        let progress_clone = Arc::clone(&progress);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let res = scan_path_with_progress(&target_path, &options, progress_clone);
            let _ = tx.send(res);
        });
        self.active_refresh = Some(AsyncRefreshHandle {
            target_id: id,
            progress,
            started: Instant::now(),
            rx,
        });
        Ok(())
    }

    pub fn active_scan_progress(&self) -> Option<(&Arc<ScanProgress>, Duration)> {
        if let Some(h) = &self.active_scan {
            return Some((&h.progress, h.started.elapsed()));
        }
        if let Some(h) = &self.active_refresh {
            return Some((&h.progress, h.started.elapsed()));
        }
        None
    }

    /// Pollt laufende Hintergrund-Jobs (Full-Scan oder Subtree-Refresh).
    pub fn poll_async_jobs(&mut self) -> Option<Result<CommandOutcome, String>> {
        if let Some(done) = self.active_scan.as_ref().and_then(|h| h.try_finish()) {
            let stopped = self.active_scan.take().is_some_and(|h| {
                h.progress
                    .cancelled
                    .load(std::sync::atomic::Ordering::Relaxed)
            });
            let was_live = std::mem::take(&mut self.live_shown);
            return Some(match done {
                Ok(res) => {
                    self.last_scan_stopped = stopped;
                    self.last_scan_live = was_live;
                    let outcome = CommandOutcome::Scanned {
                        backend: res.backend_name,
                        threads: res.threads_used,
                        elapsed: res.elapsed,
                        nodes: res.store.live_nodes(),
                        errors: res.errors,
                        error_samples: res.error_samples,
                        denied_dirs: res.denied_dirs,
                    };
                    if was_live {
                        self.install_same_scan_tree(res.store);
                    } else {
                        self.load_store(res.store);
                    }
                    Ok(outcome)
                }
                Err(e) => Err(e),
            });
        }

        if let Some(outcome) = self.poll_live_snapshot() {
            return Some(Ok(outcome));
        }

        if let Some(done) = self.active_refresh.as_ref().and_then(|h| h.try_finish()) {
            let target_id = self.active_refresh.take().unwrap().target_id;
            return Some(match done {
                Ok(scan_res) => {
                    let merge_start = Instant::now();
                    match self.replace_subtree_preserving_ui(target_id, &scan_res.store) {
                        Ok(delta) => {
                            let merge_elapsed = merge_start.elapsed();
                            Ok(CommandOutcome::Refreshed {
                                id: target_id,
                                delta,
                                scan_elapsed: scan_res.elapsed,
                                merge_elapsed,
                            })
                        }
                        Err(e) => Err(e),
                    }
                }
                Err(e) => Err(e),
            });
        }

        None
    }

    /// Live view of a running full scan: loads the newest partial tree and asks for the next one.
    /// Copies are spaced out by their cost (at most ~5 % of the scan time goes into copying).
    fn poll_live_snapshot(&mut self) -> Option<CommandOutcome> {
        if !self.live_scan {
            return None;
        }
        let progress = Arc::clone(&self.active_scan.as_ref()?.progress);
        if let Some(store) = progress.take_snapshot() {
            let first = !self.live_shown;
            if first {
                // Caches keyed on the generation must see a new tree, not the previous scan's.
                let mut store = store;
                if let Some(old) = &self.store {
                    store.ensure_generation_above(old.generation());
                }
                self.load_store(store);
                self.live_shown = true;
            } else {
                self.install_same_scan_tree(store);
            }
            return Some(CommandOutcome::LiveSnapshot { first });
        }
        if progress.is_paused() {
            return None;
        }
        let cost = Duration::from_micros(
            progress
                .snapshot_cost_us
                .load(std::sync::atomic::Ordering::Relaxed),
        );
        let min_interval = if !self.live_shown {
            Duration::from_millis(250)
        } else if cfg!(windows) {
            // Copying a large partial tree holds the store lock across all scanner workers.
            // Keep the first view prompt and give directory enumeration longer uninterrupted runs.
            Duration::from_millis(2500)
        } else {
            Duration::from_millis(500)
        };
        let interval = (cost * 20).max(min_interval);
        if self
            .last_snapshot_request
            .is_none_or(|t| t.elapsed() >= interval)
        {
            progress.request_snapshot();
            self.last_snapshot_request = Some(Instant::now());
        }
        None
    }

    /// Ersetzt einen Teilbaum im Arena-Store und stellt alle zuvor aufgeklappten Ordner
    /// sowie die aktuelle Auswahl pfadbasiert wieder her (damit nach Move/Copy/F5-Refresh
    /// kein aufgeklappter Baum versehentlich zuklappt).
    fn replace_subtree_preserving_ui(
        &mut self,
        target_id: NodeId,
        new_subtree: &TreeStore,
    ) -> Result<RefreshDelta, String> {
        let (expanded_paths, selected_path) = {
            let store = self.store.as_ref().ok_or("kein Baum geladen")?;
            let exp: Vec<PathBuf> = self
                .expanded
                .iter()
                .filter_map(|&nid| {
                    store
                        .get(nid)
                        .filter(|n| n.is_dir() && !n.is_deleted())
                        .map(|_| store.full_path(nid))
                })
                .collect();
            let sel = self.selected.and_then(|nid| {
                store
                    .get(nid)
                    .filter(|n| !n.is_deleted())
                    .map(|_| store.full_path(nid))
            });
            (exp, sel)
        };

        let delta = {
            let store = self.store.as_mut().ok_or("kein Baum geladen")?;
            store
                .replace_subtree(target_id, new_subtree)
                .map_err(|e| e.to_string())?
        };

        self.prune_deleted_ui_state();
        if let Some(store) = &self.store {
            for p in expanded_paths {
                if let Some(nid) = store.find_node_by_path(&p) {
                    if store
                        .get(nid)
                        .map(|n| n.is_dir() && !n.is_deleted())
                        .unwrap_or(false)
                    {
                        self.expanded.insert(nid);
                    }
                }
            }
            if let Some(sp) = selected_path {
                if let Some(nid) = store.find_node_by_path(&sp) {
                    if store.get(nid).map(|n| !n.is_deleted()).unwrap_or(false) {
                        self.selected = Some(nid);
                    }
                }
            }
        }
        self.invalidate_rows();
        Ok(delta)
    }

    /// Delete through the configured provider and commit the tree delta only on success.
    pub fn delete_node(
        &mut self,
        id: NodeId,
        mode: DeleteMode,
        progress: Option<&mut dyn dirsize_core::DeleteProgress>,
    ) -> Result<CommandOutcome, String> {
        let target_path = {
            let store = self.store.as_ref().ok_or("kein Baum geladen")?;
            if id == NodeId::ROOT {
                return Err("Wurzelverzeichnis kann nicht gelöscht werden".into());
            }
            if !store.get(id).is_some_and(|node| !node.is_deleted()) {
                return Err("Auswahl existiert nicht mehr / Selection no longer exists".into());
            }
            store.full_path(id)
        };

        let os_start = Instant::now();
        let mut checked = checked_delete::CheckedDelete::prepare(
            self.store.as_ref().unwrap(),
            id,
            mode == DeleteMode::Trash,
            progress,
        )
        .map_err(|e| e.to_string())?;
        let report = self
            .delete_provider
            .delete_observed(&target_path, mode, &mut checked)
            .map_err(|e| e.to_string())?;
        let os_elapsed = os_start.elapsed();

        let tree_start = Instant::now();
        let store = self.store.as_mut().ok_or("kein Baum geladen")?;
        let delta = match mode {
            DeleteMode::Permanent => store.delete_subtree(id),
            DeleteMode::Trash => store.forget_subtree(id),
        }
        .map_err(|e| e.to_string())?;
        let tree_elapsed = tree_start.elapsed();

        if self.audit_log_enabled {
            let kind = match mode {
                DeleteMode::Trash => ActionKind::Trash,
                DeleteMode::Permanent => ActionKind::Permanent,
            };
            let entry = ActionLogEntry::now(
                kind,
                delta.freed_allocated,
                delta.removed_nodes,
                target_path,
                report.trash_destination,
            );
            let _ = ActionLog::append(&entry);
        }

        self.prune_deleted_ui_state();
        self.invalidate_rows();

        Ok(CommandOutcome::Deleted {
            id,
            delta,
            os_elapsed,
            tree_elapsed,
        })
    }

    /// Zentraler Command-Dispatcher (Unidirectional Data Flow).
    pub fn dispatch(&mut self, cmd: Command) -> Result<CommandOutcome, String> {
        match cmd {
            Command::ScanSync { path, options } => {
                let res = scan_path(&path, &options)?;
                let outcome = CommandOutcome::Scanned {
                    backend: res.backend_name,
                    threads: res.threads_used,
                    elapsed: res.elapsed,
                    nodes: res.store.live_nodes(),
                    errors: res.errors,
                    error_samples: res.error_samples,
                    denied_dirs: res.denied_dirs,
                };
                self.load_store(res.store);
                Ok(outcome)
            }
            Command::RefreshSubtree { id, options } => {
                let target_path = {
                    let store = self.store.as_ref().ok_or("kein Baum geladen")?;
                    let node = store.get(id).ok_or("ungültige NodeId")?;
                    if !node.is_dir() {
                        return Err("Subtree-Refresh nur auf Verzeichnissen möglich".into());
                    }
                    store.full_path(id)
                };

                let scan_res = scan_path(&target_path, &options)?;
                let merge_start = Instant::now();
                let delta = self.replace_subtree_preserving_ui(id, &scan_res.store)?;
                let merge_elapsed = merge_start.elapsed();

                Ok(CommandOutcome::Refreshed {
                    id,
                    delta,
                    scan_elapsed: scan_res.elapsed,
                    merge_elapsed,
                })
            }
            Command::DeleteNode { id, mode } => self.delete_node(id, mode, None),
            Command::MoveNode { id, target_dir } => {
                let src_path = {
                    let store = self.store.as_ref().ok_or("kein Baum geladen")?;
                    if id == NodeId::ROOT {
                        return Err("Wurzelverzeichnis kann nicht verschoben werden".into());
                    }
                    if !store.get(id).is_some_and(|n| !n.is_deleted()) {
                        return Err("Selection no longer exists".into());
                    }
                    checked_delete::CheckedDelete::prepare(store, id, true, None)
                        .map_err(|e| e.to_string())?;
                    store.full_path(id)
                };

                let os_start = Instant::now();
                let dest = move_path_to_dir(&src_path, &target_dir).map_err(|e| e.to_string())?;
                let os_elapsed = os_start.elapsed();

                let tree_start = Instant::now();
                let store = self.store.as_mut().ok_or("kein Baum geladen")?;
                let delta = store.forget_subtree(id).map_err(|e| e.to_string())?;
                let target_dir_node = store
                    .find_node_by_path(&target_dir)
                    .filter(|&nid| store.get(nid).map(|n| n.is_dir()).unwrap_or(false));
                let tree_elapsed = tree_start.elapsed();

                if self.audit_log_enabled {
                    let entry = ActionLogEntry::now(
                        ActionKind::Move,
                        delta.freed_allocated,
                        delta.removed_nodes,
                        src_path,
                        Some(dest.clone()),
                    );
                    let _ = ActionLog::append(&entry);
                }

                self.prune_deleted_ui_state();
                self.invalidate_rows();

                Ok(CommandOutcome::Moved {
                    id,
                    destination: dest,
                    delta,
                    os_elapsed,
                    tree_elapsed,
                    target_dir_node,
                })
            }
            Command::CopyNode { id, target_dir } => {
                let (src_path, bytes, items, target_dir_node) = {
                    let store = self.store.as_ref().ok_or("kein Baum geladen")?;
                    if id == NodeId::ROOT {
                        return Err("Wurzelverzeichnis kann nicht kopiert werden".into());
                    }
                    let node = store.get(id).ok_or("ungültige NodeId")?;
                    let items = if node.is_dir() {
                        node.file_count
                            .saturating_add(node.dir_count)
                            .saturating_add(1)
                    } else {
                        1
                    };
                    let t_node = store
                        .find_node_by_path(&target_dir)
                        .filter(|&nid| store.get(nid).map(|n| n.is_dir()).unwrap_or(false));
                    (store.full_path(id), node.allocated_size, items, t_node)
                };

                let os_start = Instant::now();
                let dest = copy_path_to_dir(&src_path, &target_dir).map_err(|e| e.to_string())?;
                let os_elapsed = os_start.elapsed();

                if self.audit_log_enabled {
                    let entry = ActionLogEntry::now(
                        ActionKind::Copy,
                        bytes,
                        items,
                        src_path,
                        Some(dest.clone()),
                    );
                    let _ = ActionLog::append(&entry);
                }

                Ok(CommandOutcome::Copied {
                    id,
                    destination: dest,
                    bytes,
                    items,
                    os_elapsed,
                    target_dir_node,
                })
            }
            Command::UndoLogEntry(entry) => {
                if !entry.can_undo() {
                    return Err("Ziel geändert oder nicht mehr vorhanden / Undo target changed or unavailable".into());
                }
                let current_dest = match (&entry.destination, entry.kind) {
                    (Some(d), _) => d.clone(),
                    (None, ActionKind::Mkdir) => entry.source.clone(),
                    (None, _) => return Err("Kein Zielpfad für Rückgängig vorhanden.".into()),
                };
                let trashed = undo_action(entry.kind, &entry.source, &current_dest)
                    .map_err(|e| e.to_string())?;

                if self.audit_log_enabled {
                    let log_entry = match entry.kind {
                        // Kopie/neuer Ordner liegen jetzt im Papierkorb → als Papierkorb-Aktion
                        // protokollieren, damit auch dieses Rückgängig umkehrbar bleibt.
                        ActionKind::Copy | ActionKind::Mkdir => ActionLogEntry::now(
                            ActionKind::Trash,
                            entry.bytes,
                            entry.items,
                            current_dest.clone(),
                            trashed,
                        ),
                        _ => ActionLogEntry::now(
                            ActionKind::Restore,
                            entry.bytes,
                            entry.items,
                            current_dest.clone(),
                            Some(entry.source.clone()),
                        ),
                    };
                    let _ = ActionLog::append(&log_entry);
                }

                let mut refresh_dirs = Vec::new();
                if let Some(store) = &self.store {
                    // Wenn Ursprungs-Elternordner im aktuellen Scan-Baum liegt -> gezielt refreshen
                    if let Some(src_parent) = entry.source.parent() {
                        if let Some(nid) = store.find_node_by_path(src_parent) {
                            if store.get(nid).map(|n| n.is_dir()).unwrap_or(false) {
                                refresh_dirs.push(nid);
                            }
                        }
                    }
                    // Wenn auch der Ziel-Elternordner im aktuellen Scan-Baum liegt -> ebenfalls refreshen
                    if let Some(dst_parent) = current_dest.parent() {
                        if let Some(nid) = store.find_node_by_path(dst_parent) {
                            if store.get(nid).map(|n| n.is_dir()).unwrap_or(false)
                                && !refresh_dirs.contains(&nid)
                            {
                                refresh_dirs.push(nid);
                            }
                        }
                    }
                }

                Ok(CommandOutcome::Undone {
                    restored_path: if entry.kind == ActionKind::Copy {
                        current_dest
                    } else {
                        entry.source
                    },
                    refresh_dirs,
                })
            }
            Command::ToggleExpand(id) => {
                if !self.expanded.remove(&id) {
                    self.expanded.insert(id);
                }
                self.invalidate_rows();
                Ok(CommandOutcome::ViewUpdated)
            }
            Command::ExpandToDepth(max_depth) => {
                self.expanded.clear();
                if let Some(store) = &self.store {
                    let mut stack = vec![(NodeId::ROOT, 0u16)];
                    while let Some((id, depth)) = stack.pop() {
                        if depth < max_depth {
                            if let Some(node) = store.get(id) {
                                if node.is_dir() && !node.is_deleted() {
                                    self.expanded.insert(id);
                                    for child in store.children(id) {
                                        if let Some(cn) = store.get(child) {
                                            if cn.is_dir() {
                                                stack.push((child, depth + 1));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                self.invalidate_rows();
                Ok(CommandOutcome::ViewUpdated)
            }
            Command::CollapseAll => {
                self.expanded.clear();
                self.expanded.insert(NodeId::ROOT);
                self.invalidate_rows();
                Ok(CommandOutcome::ViewUpdated)
            }
            Command::RevealNode(id) => {
                if let Some(store) = &self.store {
                    let chain = store.ancestors(id);
                    for &anc in &chain {
                        if anc != id {
                            self.expanded.insert(anc);
                        }
                    }
                    self.selected = Some(id);
                    self.invalidate_rows();
                }
                Ok(CommandOutcome::ViewUpdated)
            }
            Command::SetSort { key, descending } => {
                self.sort_key = key;
                self.sort_desc = descending;
                self.invalidate_rows();
                Ok(CommandOutcome::ViewUpdated)
            }
            Command::SetSizeMode(mode) => {
                self.size_mode = mode;
                self.invalidate_rows();
                Ok(CommandOutcome::ViewUpdated)
            }
            Command::SetFilter(q) => {
                let trimmed = q.trim().to_ascii_lowercase();
                if self.filter != trimmed {
                    self.filter = trimmed;
                    self.invalidate_rows();
                }
                Ok(CommandOutcome::ViewUpdated)
            }
            Command::SetShowHidden(show) => {
                if self.show_hidden != show {
                    self.show_hidden = show;
                    self.invalidate_rows();
                }
                Ok(CommandOutcome::ViewUpdated)
            }
            Command::Select(id) => {
                self.selected = id;
                Ok(CommandOutcome::ViewUpdated)
            }
        }
    }

    /// Liefert den aktuellen flachen Slice aller sichtbaren Zeilen (neuberechnet NUR bei Bedarf).
    pub fn visible_rows(&mut self) -> &[VisibleRow] {
        let store_gen = self.store.as_ref().map(|s| s.generation()).unwrap_or(0);
        if self.projection_dirty || self.projected_generation != store_gen {
            self.rebuild_projection();
            self.projected_generation = store_gen;
            self.projection_dirty = false;
        }
        &self.visible_rows
    }

    /// Liefert ausschließlich aufgeklappte **Ordner** für die linke Navigations-Sidebar
    /// (immer nach Größe absteigend sortiert wie bei TreeSize links).
    pub fn nav_dir_rows(&self) -> Vec<VisibleRow> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        let root = store.root();
        let root_metric = match self.size_mode {
            SizeMode::Allocated => root.allocated_size,
            SizeMode::Logical => root.logical_size,
        };

        let mut out = Vec::with_capacity(128);
        let mut stack: Vec<(NodeId, u16, u64)> = Vec::with_capacity(64);
        stack.push((NodeId::ROOT, 0, root_metric));
        let mut child_dirs: Vec<NodeId> = Vec::with_capacity(64);

        while let Some((id, depth, parent_metric)) = stack.pop() {
            let Some(node) = store.get(id) else {
                continue;
            };
            if node.is_deleted() || !node.is_dir() {
                continue;
            }
            let node_metric = match self.size_mode {
                SizeMode::Allocated => node.allocated_size,
                SizeMode::Logical => node.logical_size,
            };
            let has_sub_dirs = store
                .children(id)
                .any(|cid| store.get(cid).map(|n| n.is_dir()).unwrap_or(false));
            let is_expanded = self.expanded.contains(&id);

            let pct_parent = if depth == 0 {
                1.0
            } else if parent_metric > 0 {
                (node_metric as f64 / parent_metric as f64) as f32
            } else {
                0.0
            };
            let pct_root = if root_metric > 0 {
                (node_metric as f64 / root_metric as f64) as f32
            } else {
                0.0
            };

            out.push(VisibleRow {
                id,
                depth,
                is_dir: true,
                is_symlink: false,
                is_hardlink_deduped: false,
                is_expanded,
                has_children: has_sub_dirs,
                logical_size: node.logical_size,
                allocated_size: node.allocated_size,
                mtime_secs: node.mtime_secs,
                file_count: node.file_count,
                dir_count: node.dir_count,
                percent_of_parent: pct_parent,
                percent_of_root: pct_root,
            });

            if is_expanded && has_sub_dirs {
                child_dirs.clear();
                for cid in store.children(id) {
                    if let Some(cn) = store.get(cid) {
                        if cn.is_dir() && !cn.is_deleted() {
                            child_dirs.push(cid);
                        }
                    }
                }
                let mode = self.size_mode;
                child_dirs.sort_unstable_by(|&a, &b| {
                    let na = store.get(a).unwrap();
                    let nb = store.get(b).unwrap();
                    let sa = match mode {
                        SizeMode::Allocated => na.allocated_size,
                        SizeMode::Logical => na.logical_size,
                    };
                    let sb = match mode {
                        SizeMode::Allocated => nb.allocated_size,
                        SizeMode::Logical => nb.logical_size,
                    };
                    sb.cmp(&sa)
                        .then_with(|| store.name_bytes(a).cmp(store.name_bytes(b)))
                });
                for &cid in child_dirs.iter().rev() {
                    stack.push((cid, depth + 1, node_metric));
                }
            }
        }
        out
    }

    /// Liefert die direkten Einträge (Unterordner & Dateien) innerhalb von `dir_id`
    /// für den rechten Details-Bereich (sortiert nach `sort_key` + optional gefiltert).
    /// Sortierte & gefilterte direkte Kinder eines Ordners (für die Details-Tabelle).
    ///
    /// Das Ergebnis wird gecacht und nur neu berechnet, wenn sich Baum, Sortierung, Filter
    /// oder UI-Zustand ändern. Vorher wurde pro Frame neu sortiert (≈14 ms bei 100k Einträgen).
    pub fn children_rows(&self, dir_id: NodeId) -> Arc<[VisibleRow]> {
        self.result_rows(dir_id, false)
    }

    /// Cached directory listing, optionally including descendants of expanded rows.
    pub fn result_rows(&self, dir_id: NodeId, tree: bool) -> Arc<[VisibleRow]> {
        let generation = self.store.as_ref().map(|s| s.generation()).unwrap_or(0);
        let mut cache = self
            .children_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = cache.iter().position(|e| {
            e.dir == dir_id
                && e.tree == tree
                && e.epoch == self.rows_epoch
                && e.generation == generation
        }) {
            let entry = cache.remove(pos);
            let rows = Arc::clone(&entry.rows);
            cache.push(entry); // zuletzt benutzt ans Ende
            return rows;
        }
        let rows: Arc<[VisibleRow]> = if tree {
            let mut rows = Vec::new();
            self.project_tree(dir_id, false, &mut rows);
            rows.into()
        } else {
            self.compute_children_rows(dir_id).into()
        };
        cache.retain(|e| e.epoch == self.rows_epoch && e.generation == generation);
        if cache.len() >= CHILDREN_CACHE_SLOTS {
            cache.remove(0);
        }
        cache.push(ChildRowsCacheEntry {
            tree,
            dir: dir_id,
            epoch: self.rows_epoch,
            generation,
            rows: Arc::clone(&rows),
        });
        rows
    }

    fn compute_children_rows(&self, dir_id: NodeId) -> Vec<VisibleRow> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        let Some(parent) = store.get(dir_id) else {
            return Vec::new();
        };
        if parent.is_deleted() || !parent.is_dir() {
            return Vec::new();
        }
        let parent_metric = match self.size_mode {
            SizeMode::Allocated => parent.allocated_size,
            SizeMode::Logical => parent.logical_size,
        };
        let root_metric = match self.size_mode {
            SizeMode::Allocated => store.root().allocated_size,
            SizeMode::Logical => store.root().logical_size,
        };

        let mut kids: Vec<NodeId> = store.children(dir_id).collect();
        self.sort_children(store, &mut kids);

        let needle = self.filter.as_str();
        let mut out = Vec::with_capacity(kids.len());
        for cid in kids {
            let Some(node) = store.get(cid) else { continue };
            if node.is_deleted() {
                continue;
            }
            if !self.show_hidden && store.name_bytes(cid).starts_with(b".") {
                continue;
            }
            if !needle.is_empty() && !store.name_lossy(cid).to_ascii_lowercase().contains(needle) {
                continue;
            }
            let node_metric = match self.size_mode {
                SizeMode::Allocated => node.allocated_size,
                SizeMode::Logical => node.logical_size,
            };
            let pct_parent = if parent_metric > 0 {
                (node_metric as f64 / parent_metric as f64) as f32
            } else {
                0.0
            };
            let pct_root = if root_metric > 0 {
                (node_metric as f64 / root_metric as f64) as f32
            } else {
                0.0
            };
            out.push(VisibleRow {
                id: cid,
                depth: 0,
                is_dir: node.is_dir(),
                is_symlink: node.is_symlink(),
                is_hardlink_deduped: node.is_hardlink_deduped(),
                is_expanded: self.expanded.contains(&cid),
                has_children: node.is_dir() && node.first_child.is_some(),
                logical_size: node.logical_size,
                allocated_size: node.allocated_size,
                mtime_secs: node.mtime_secs,
                file_count: node.file_count,
                dir_count: node.dir_count,
                percent_of_parent: pct_parent,
                percent_of_root: pct_root,
            });
        }
        out
    }

    /// Erzwingt eine Neuberechnung der Projektion (für reproduzierbare Benchmarks).
    pub fn recompute_projection_now(&mut self) -> Duration {
        self.invalidate_rows();
        let _ = self.visible_rows();
        self.last_projection_elapsed
    }

    fn prune_deleted_ui_state(&mut self) {
        if let Some(store) = &self.store {
            self.expanded
                .retain(|&id| store.get(id).map(|n| !n.is_deleted()).unwrap_or(false));
            if let Some(sel) = self.selected {
                if store.get(sel).map(|n| n.is_deleted()).unwrap_or(true) {
                    self.selected = Some(NodeId::ROOT);
                }
            }
        }
    }

    fn rebuild_projection(&mut self) {
        let start = Instant::now();
        let mut rows = std::mem::take(&mut self.visible_rows);
        rows.clear();
        self.project_tree(NodeId::ROOT, true, &mut rows);
        self.visible_rows = rows;
        self.last_projection_elapsed = start.elapsed();
    }

    fn project_tree(&self, base: NodeId, include_base: bool, rows: &mut Vec<VisibleRow>) {
        let Some(store) = &self.store else { return };
        let root = store.root();
        let root_metric = match self.size_mode {
            SizeMode::Allocated => root.allocated_size,
            SizeMode::Logical => root.logical_size,
        };
        let mut stack = vec![(base, 0u16, root_metric)];
        let mut children_buf: Vec<NodeId> = Vec::with_capacity(64);

        while let Some((id, depth, parent_metric)) = stack.pop() {
            let Some(node) = store.get(id) else {
                continue;
            };
            if node.is_deleted() {
                continue;
            }
            if !self.show_hidden && depth > 0 && store.name_bytes(id).starts_with(b".") {
                continue;
            }

            let is_dir = node.is_dir();
            let has_children = is_dir && node.first_child.is_some();
            let is_expanded = is_dir && self.expanded.contains(&id);

            let node_metric = match self.size_mode {
                SizeMode::Allocated => node.allocated_size,
                SizeMode::Logical => node.logical_size,
            };

            let pct_parent = if depth == 0 {
                1.0
            } else if parent_metric > 0 {
                (node_metric as f64 / parent_metric as f64) as f32
            } else {
                0.0
            };

            let pct_root = if root_metric > 0 {
                (node_metric as f64 / root_metric as f64) as f32
            } else {
                0.0
            };

            if include_base || depth > 0 {
                rows.push(VisibleRow {
                    id,
                    depth,
                    is_dir,
                    is_symlink: node.is_symlink(),
                    is_hardlink_deduped: node.is_hardlink_deduped(),
                    is_expanded,
                    has_children,
                    logical_size: node.logical_size,
                    allocated_size: node.allocated_size,
                    mtime_secs: node.mtime_secs,
                    file_count: node.file_count,
                    dir_count: node.dir_count,
                    percent_of_parent: pct_parent,
                    percent_of_root: pct_root,
                });
            }

            if (is_expanded || (!include_base && depth == 0)) && has_children {
                children_buf.clear();
                children_buf.extend(store.children(id));
                self.sort_children(store, &mut children_buf);
                // Rückwärts auf den Stack pushen, damit das größte Element zuerst erscheint
                for &cid in children_buf.iter().rev() {
                    stack.push((cid, depth + 1, node_metric));
                }
            }
        }

        // Optionaler leichter Substring-Filter (0 Overhead wenn `self.filter` leer!)
        if !self.filter.is_empty() {
            let needle = self.filter.as_str();
            let matches = |row: &VisibleRow| {
                store
                    .name_lossy(row.id)
                    .to_ascii_lowercase()
                    .contains(needle)
            };
            if include_base {
                rows.retain(|row| row.depth == 0 || matches(row));
            } else {
                // In the interactive tree, retain the ancestor chain of each visible match.
                let mut ancestor_depth = 0;
                rows.reverse();
                rows.retain(|row| {
                    let keep = row.depth == ancestor_depth || matches(row);
                    if keep {
                        ancestor_depth = row.depth.saturating_sub(1);
                    }
                    keep
                });
                rows.reverse();
            }
        }
    }

    fn sort_children(&self, store: &TreeStore, list: &mut [NodeId]) {
        let key = self.sort_key;
        let desc = self.sort_desc;

        list.sort_unstable_by(|&a, &b| {
            let na = store.get(a).unwrap();
            let nb = store.get(b).unwrap();
            // Nach Name wie im Dateimanager: Ordner immer zuerst (auch absteigend),
            // dann ohne Groß-/Kleinschreibung.
            if key == SortKey::Name && na.is_dir() != nb.is_dir() {
                return nb.is_dir().cmp(&na.is_dir());
            }
            let ord = match key {
                SortKey::Allocated => na
                    .allocated_size
                    .cmp(&nb.allocated_size)
                    .then_with(|| na.logical_size.cmp(&nb.logical_size))
                    .then_with(|| store.name_bytes(b).cmp(store.name_bytes(a))),
                SortKey::Logical => na
                    .logical_size
                    .cmp(&nb.logical_size)
                    .then_with(|| na.allocated_size.cmp(&nb.allocated_size))
                    .then_with(|| store.name_bytes(b).cmp(store.name_bytes(a))),
                SortKey::Name => cmp_name_ci(store.name_bytes(a), store.name_bytes(b)),
                SortKey::Files => na.file_count.cmp(&nb.file_count),
                SortKey::Dirs => na.dir_count.cmp(&nb.dir_count),
                SortKey::Modified => na.mtime_secs.cmp(&nb.mtime_secs),
            };
            if desc {
                ord.reverse()
            } else {
                ord
            }
        });
    }
}

/// ASCII-case-insensitiver Namensvergleich ohne Allokation; Gleichstand entscheidet byteweise.
fn cmp_name_ci(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    a.iter()
        .map(u8::to_ascii_lowercase)
        .cmp(b.iter().map(u8::to_ascii_lowercase))
        .then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn memory_stats_follow_replacements_and_in_place_changes() {
        let mut vm = ViewModel::default();
        let empty = TreeStore::new(PathBuf::from("root"), 0, 0);
        let mut larger = empty.clone();
        let item = larger.add_entry_unpropagated(
            NodeId::ROOT,
            dirsize_core::EntrySpec {
                name: b"item",
                is_dir: false,
                is_symlink: false,
                has_error: false,
                logical_size: 0,
                allocated_size: 0,
                mtime_secs: 0,
                dev: 0,
                ino: 0,
                nlink: 1,
            },
        );
        vm.load_store(empty.clone());
        assert_eq!(vm.memory_stats().unwrap().live_nodes, 1);
        vm.load_store(larger); // A new scan can start with the same generation.
        assert_eq!(vm.memory_stats().unwrap().live_nodes, 2);
        vm.store.as_mut().unwrap().delete_subtree(item.id).unwrap();
        assert_eq!(vm.memory_stats().unwrap().live_nodes, 1);
        vm.install_same_scan_tree(empty);
        assert_eq!(vm.memory_stats().unwrap().total_nodes, 1);
    }

    #[test]
    fn refresh_subtree_preserves_expanded_nested_folders_after_move() {
        let base = std::env::temp_dir().join(format!("dirsize-vm-exp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let nested = base.join("alpha").join("beta");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("keep.txt"), b"keep").unwrap();
        fs::write(nested.join("move_me.txt"), b"moving").unwrap();

        let mut vm = ViewModel::default();
        vm.set_audit_log_enabled(false);
        vm.dispatch(Command::ScanSync {
            path: base.clone(),
            options: ScanOptions::default(),
        })
        .unwrap();

        // Beide verschachtelten Ordner aufklappen
        let alpha_id = vm
            .store()
            .unwrap()
            .find_node_by_path(&base.join("alpha"))
            .unwrap();
        let beta_id = vm.store().unwrap().find_node_by_path(&nested).unwrap();
        vm.dispatch(Command::ToggleExpand(alpha_id)).unwrap();
        vm.dispatch(Command::ToggleExpand(beta_id)).unwrap();
        let move_id = vm
            .store()
            .unwrap()
            .find_node_by_path(&nested.join("move_me.txt"))
            .unwrap();

        // Verschiebe move_me.txt nach Root (innerhalb des Baums -> RefreshSubtree auf ROOT!)
        let outcome = vm
            .dispatch(Command::MoveNode {
                id: move_id,
                target_dir: base.clone(),
            })
            .unwrap();
        if let CommandOutcome::Moved {
            target_dir_node: Some(tid),
            ..
        } = outcome
        {
            vm.dispatch(Command::RefreshSubtree {
                id: tid,
                options: ScanOptions::default(),
            })
            .unwrap();
        }

        // alpha & beta müssen weiterhin aufgeklappt sein und keep.txt sichtbar bleiben!
        let rows = vm.visible_rows().to_vec();
        let store = vm.store().unwrap();
        let visible_names: Vec<String> = rows
            .iter()
            .map(|r| store.name_lossy(r.id).into_owned())
            .collect();
        assert!(
            visible_names.iter().any(|n| n == "beta"),
            "beta muss sichtbar/offen bleiben: {visible_names:?}"
        );
        assert!(
            visible_names.iter().any(|n| n == "keep.txt"),
            "keep.txt in beta muss weiterhin sichtbar bleiben: {visible_names:?}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn name_sort_lists_folders_first_case_insensitive() {
        let base = std::env::temp_dir().join(format!("dirsize-vm-namesort-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for d in ["beta", "Alpha"] {
            fs::create_dir_all(base.join(d)).unwrap();
        }
        for f in ["Zebra.txt", "apple.txt", "Mango.txt"] {
            fs::write(base.join(f), b"x").unwrap();
        }
        let mut vm = ViewModel::default();
        vm.set_audit_log_enabled(false);
        vm.dispatch(Command::ScanSync {
            path: base.clone(),
            options: ScanOptions::default(),
        })
        .unwrap();
        let names = |vm: &mut ViewModel, desc: bool| -> Vec<String> {
            vm.dispatch(Command::SetSort {
                key: SortKey::Name,
                descending: desc,
            })
            .unwrap();
            let store = vm.store().unwrap();
            vm.children_rows(NodeId::ROOT)
                .iter()
                .map(|r| store.name_lossy(r.id).into_owned())
                .collect()
        };
        assert_eq!(
            names(&mut vm, false),
            ["Alpha", "beta", "apple.txt", "Mango.txt", "Zebra.txt"]
        );
        // Absteigend: Ordner bleiben oben.
        assert_eq!(
            names(&mut vm, true),
            ["beta", "Alpha", "Zebra.txt", "Mango.txt", "apple.txt"]
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn children_rows_cache_never_returns_stale_rows() {
        let base = std::env::temp_dir().join(format!("dirsize-vm-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("zdir")).unwrap();
        fs::write(base.join("zdir").join("inner.bin"), vec![0u8; 64 * 1024]).unwrap();
        fs::write(base.join("a_small.txt"), b"x").unwrap();
        fs::write(base.join("m_big.bin"), vec![0u8; 256 * 1024]).unwrap();

        let mut vm = ViewModel::default();
        vm.set_audit_log_enabled(false);
        vm.dispatch(Command::ScanSync {
            path: base.clone(),
            options: ScanOptions::default(),
        })
        .unwrap();
        let names = |vm: &ViewModel| -> Vec<String> {
            let store = vm.store().unwrap();
            vm.children_rows(NodeId::ROOT)
                .iter()
                .map(|r| store.name_lossy(r.id).into_owned())
                .collect()
        };

        // Cache-Treffer liefert identisches Ergebnis
        let first = vm.children_rows(NodeId::ROOT);
        let second = vm.children_rows(NodeId::ROOT);
        assert!(
            Arc::ptr_eq(&first, &second),
            "zweiter Aufruf sollte gecacht sein"
        );

        // Sortierung ändert sich → neue Reihenfolge
        vm.dispatch(Command::SetSort {
            key: SortKey::Name,
            descending: false,
        })
        .unwrap();
        assert_eq!(names(&vm), vec!["zdir", "a_small.txt", "m_big.bin"]);
        vm.dispatch(Command::SetSort {
            key: SortKey::Name,
            descending: true,
        })
        .unwrap();
        assert_eq!(names(&vm), vec!["zdir", "m_big.bin", "a_small.txt"]);

        // Aufklappen ändert `is_expanded`
        let zdir = vm
            .store()
            .unwrap()
            .find_node_by_path(&base.join("zdir"))
            .unwrap();
        let before = vm
            .children_rows(NodeId::ROOT)
            .iter()
            .find(|r| r.id == zdir)
            .unwrap()
            .is_expanded;
        vm.dispatch(Command::ToggleExpand(zdir)).unwrap();
        let after = vm
            .children_rows(NodeId::ROOT)
            .iter()
            .find(|r| r.id == zdir)
            .unwrap()
            .is_expanded;
        assert_ne!(before, after);
        let inner = vm
            .store()
            .unwrap()
            .find_node_by_path(&base.join("zdir/inner.bin"))
            .unwrap();
        let tree = vm.result_rows(NodeId::ROOT, true);
        let nested = tree.iter().find(|r| r.id == inner).unwrap();
        assert_eq!(nested.depth, 2);
        assert!(nested.percent_of_parent > 0.0 && nested.percent_of_parent <= 1.0);
        assert!(Arc::ptr_eq(&tree, &vm.result_rows(NodeId::ROOT, true)));
        assert!(!vm.children_rows(NodeId::ROOT).iter().any(|r| r.id == inner));
        vm.dispatch(Command::SetFilter("inner".into())).unwrap();
        let filtered = vm.result_rows(NodeId::ROOT, true);
        assert_eq!(
            filtered.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![zdir, inner]
        );
        vm.dispatch(Command::ToggleExpand(zdir)).unwrap();
        assert!(vm.result_rows(NodeId::ROOT, true).is_empty());
        assert_eq!(vm.result_rows(zdir, true)[0].id, inner);

        // Filter wirkt sofort
        vm.dispatch(Command::SetFilter("big".into())).unwrap();
        assert_eq!(names(&vm), vec!["m_big.bin"]);
        vm.dispatch(Command::SetFilter(String::new())).unwrap();
        assert_eq!(names(&vm).len(), 3);

        let _ = fs::remove_dir_all(&base);
    }

    /// Snapshot aller Knoten: Pfad → (logisch, belegt, Dateien, Ordner) – zum Vergleich mit einem frischen Scan.
    fn tree_snapshot(vm: &ViewModel) -> std::collections::BTreeMap<PathBuf, (u64, u64, u32, u32)> {
        let store = vm.store().unwrap();
        let mut out = std::collections::BTreeMap::new();
        let mut stack = vec![NodeId::ROOT];
        while let Some(id) = stack.pop() {
            let n = store.get(id).unwrap();
            if n.is_deleted() {
                continue;
            }
            out.insert(
                store.full_path(id),
                (n.logical_size, n.allocated_size, n.file_count, n.dir_count),
            );
            stack.extend(store.children(id));
        }
        out
    }

    /// Kernversprechen von k-dirsize: Nach Löschen/Verschieben/Kopieren werden die Größen
    /// **ohne Neuscan** im RAM-Baum nachgeführt. Dieser Test führt eine deterministische
    /// Zufallsfolge echter Dateioperationen aus und prüft nach jedem Schritt, dass der
    /// RAM-Baum exakt einem frischen Scan des Dateisystems entspricht.
    #[test]
    fn in_memory_tree_matches_fresh_scan_after_random_file_ops() {
        let base = std::env::temp_dir().join(format!("dirsize-vm-fuzz-{}", std::process::id()));
        let outside =
            std::env::temp_dir().join(format!("dirsize-vm-fuzz-out-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&outside);
        fs::create_dir_all(&outside).unwrap();
        let mut seed: u64 = 0x5eed_1234_abcd;
        let mut rnd = |m: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % m.max(1)
        };
        for d in 0..4 {
            for sd in 0..3 {
                let dir = base.join(format!("d{d}")).join(format!("s{sd}"));
                fs::create_dir_all(&dir).unwrap();
                for f in 0..4 {
                    let len = 100 + rnd(20_000);
                    fs::write(dir.join(format!("f{f}.bin")), vec![b'x'; len]).unwrap();
                }
            }
            fs::write(
                base.join(format!("d{d}/top.txt")),
                vec![b'y'; 10 + rnd(5000)],
            )
            .unwrap();
        }

        let mut vm = ViewModel::default();
        vm.set_audit_log_enabled(false);
        vm.dispatch(Command::ScanSync {
            path: base.clone(),
            options: ScanOptions::default(),
        })
        .unwrap();

        let mut ok_ops = [0usize; 4];
        for step in 0..60 {
            // Alle lebenden Knoten außer ROOT einsammeln
            let (nodes, dirs): (Vec<NodeId>, Vec<NodeId>) = {
                let store = vm.store().unwrap();
                let mut all = Vec::new();
                let mut ds = vec![NodeId::ROOT];
                let mut stack = vec![NodeId::ROOT];
                while let Some(id) = stack.pop() {
                    for c in store.children(id) {
                        if store.get(c).map(|n| n.is_deleted()).unwrap_or(true) {
                            continue;
                        }
                        all.push(c);
                        if store.get(c).unwrap().is_dir() {
                            ds.push(c);
                            stack.push(c);
                        }
                    }
                }
                (all, ds)
            };
            if nodes.is_empty() {
                break;
            }
            let victim = nodes[rnd(nodes.len())];
            let target = dirs[rnd(dirs.len())];
            let (victim_path, target_path) = {
                let s = vm.store().unwrap();
                (s.full_path(victim), s.full_path(target))
            };
            let op = rnd(4);
            let res = match op {
                0 => vm.dispatch(Command::DeleteNode {
                    id: victim,
                    mode: DeleteMode::Permanent,
                }),
                1 => vm.dispatch(Command::MoveNode {
                    id: victim,
                    target_dir: target_path.clone(),
                }),
                2 => vm.dispatch(Command::CopyNode {
                    id: victim,
                    target_dir: target_path.clone(),
                }),
                _ => vm.dispatch(Command::MoveNode {
                    id: victim,
                    target_dir: outside.clone(),
                }),
            };
            // Ungültige Operationen (z. B. Ordner in eigenen Unterordner, Namenskonflikt) dürfen
            // fehlschlagen – müssen dann aber Dateisystem UND Baum unverändert lassen.
            if res.is_ok() {
                ok_ops[op] += 1;
            }
            match res {
                Ok(CommandOutcome::Moved {
                    target_dir_node: Some(tid),
                    ..
                })
                | Ok(CommandOutcome::Copied {
                    target_dir_node: Some(tid),
                    ..
                }) => {
                    vm.dispatch(Command::RefreshSubtree {
                        id: tid,
                        options: ScanOptions::default(),
                    })
                    .unwrap();
                }
                _ => {}
            }

            let mut fresh = ViewModel::default();
            fresh.set_audit_log_enabled(false);
            fresh
                .dispatch(Command::ScanSync {
                    path: base.clone(),
                    options: ScanOptions::default(),
                })
                .unwrap();
            let a = tree_snapshot(&vm);
            let b = tree_snapshot(&fresh);
            if a != b {
                let only_a: Vec<_> = a
                    .iter()
                    .filter(|(k, v)| b.get(*k) != Some(v))
                    .take(5)
                    .collect();
                let only_b: Vec<_> = b
                    .iter()
                    .filter(|(k, v)| a.get(*k) != Some(v))
                    .take(5)
                    .collect();
                panic!(
                    "Schritt {step}: op={op} {} -> {}: RAM-Baum weicht vom Scan ab\nRAM: {only_a:#?}\nScan: {only_b:#?}",
                    victim_path.display(),
                    target_path.display()
                );
            }
        }
        // Sicherstellen, dass der Test wirklich jede Operationsart mehrfach erfolgreich ausgeführt hat
        assert!(
            ok_ops.iter().all(|&n| n >= 3),
            "zu wenige erfolgreiche Operationen: {ok_ops:?}"
        );
        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&outside);
    }
}
