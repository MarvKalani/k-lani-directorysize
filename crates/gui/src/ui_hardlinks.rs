//! Link inventory, manual consolidation and independent copies for a scanned tree.
mod folder;
mod integrity;
use super::*;
use dirsize_analysis::duplicates::{
    self,
    hardlinks::{self, Destination, Detach},
    Progress,
};
use dirsize_core::snapshot::{file_info, FileInfo};
use duplicates::integrity::{Check, History, Status};
use duplicates::protection;
use std::path::Path;
use std::sync::{mpsc, Arc};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Method {
    #[default]
    Cow,
    Protected,
    Shared,
}

impl Method {
    fn select(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let old = *self;
        if !ActionLog::is_persistent() && old == Self::Protected {
            *self = Self::Cow;
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(self, Self::Cow, "Copy-on-Write");
            ui.add_enabled_ui(ActionLog::is_persistent(), |ui| {
                ui.selectable_value(
                    self,
                    Self::Protected,
                    lang.text("Hardlinks mit Schreibschutz", "Read-only hard links"),
                );
            })
            .response
            .on_hover_text(lang.text(
                "Benötigt lokales Aktionsprotokoll",
                "Requires local action log",
            ));
            ui.selectable_value(
                self,
                Self::Shared,
                lang.text("Hardlinks ohne Schutz", "Writable hard links"),
            );
        });
        ui.label(match self {
            Self::Cow => lang.text(
                "Getrennte Dateien. Ohne Unterstützung auf diesem Laufwerk stoppt der Vorgang.",
                "Separate files. Stops if this drive does not support cloning.",
            ),
            Self::Protected => lang.text(
                "Schreibschutz für alle Namen. Kann Updates blockieren und ist aufhebbar.",
                "Protects all names. May block updates and can be removed.",
            ),
            Self::Shared => lang.text(
                "Direktes Schreiben verändert alle Namen.",
                "In-place writes affect every name.",
            ),
        });
        old != *self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Origin {
    #[default]
    Unknown,
    Recorded,
    Managed,
}
impl Origin {
    fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Unknown => lang.text("Herkunft unbekannt", "Unknown origin"),
            Self::Recorded => "DirectorySize",
            Self::Managed => lang.text("Vermutlich werkzeugverwaltet", "Likely tool-managed"),
        }
    }
}

// A path is a hint, never proof of which process created the link.
fn managed_link(path: &Path) -> bool {
    let mut target = false;
    for part in path.components() {
        let name = part.as_os_str();
        if [
            ".git",
            "node_modules",
            ".pnpm-store",
            ".rustup",
            ".cargo",
            "site-packages",
        ]
        .iter()
        .any(|k| name.eq_ignore_ascii_case(k))
        {
            return true;
        }
        if target
            && ["debug", "release", "incremental", ".fingerprint"]
                .iter()
                .any(|k| name.eq_ignore_ascii_case(k))
        {
            return true;
        }
        target |= name.eq_ignore_ascii_case("target")
            || name
                .to_str()
                .is_some_and(|s| s.ends_with("-target") || s.ends_with("_target"));
    }
    false
}

struct Set {
    managed: bool,
    original_mode: Option<u32>,
    readonly: bool,
    check: Option<Check>,
    names: Vec<PathBuf>,
    info: FileInfo,
    saved: u64,
    copies: Vec<FileInfo>,
}

impl Set {
    fn origin(&self) -> Origin {
        if self.check.as_ref().is_some_and(|c| c.at_link) {
            Origin::Recorded
        } else if self.managed {
            Origin::Managed
        } else {
            Origin::Unknown
        }
    }
}
#[derive(Default)]
struct Listing {
    groups: Vec<Set>,
    skipped: usize,
}

#[derive(Default)]
pub(super) struct Workspace {
    duplicates: bool,
    packages: bool,
    show_managed: bool,
    origin: Option<Origin>,
    before_link: bool,
    method: Method,
    stopped: bool,
    filter: String,
    focus: Option<PathBuf>,
    listing: Option<Listing>,
    generation: Option<u64>,
    index: usize,
    keep: usize,
    marked: HashSet<usize>,
    job: Option<Job>,
    pending: Option<Operation>,
    destinations: Vec<Destination>,
    saved: Vec<PathBuf>,
    restore_from: Option<PathBuf>,
    message: Option<(String, bool)>,
}

struct Job {
    rx: mpsc::Receiver<Result<Outcome, String>>,
    progress: Arc<Progress>,
    title: String,
    total: usize,
    close: bool,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}
enum Outcome {
    Listed(Listing),
    Checked {
        checks: Vec<(usize, Check)>,
        cancelled: bool,
        unknown: usize,
        remember: bool,
    },
    Done {
        changed: bool,
        lines: Vec<String>,
        files: Vec<PathBuf>,
        failed: bool,
    },
}
enum Operation {
    Split(Detach),
    Folder(folder::Plan),
    Unlock {
        names: Vec<PathBuf>,
        expected: FileInfo,
        mode: u32,
    },
    Restore(Box<hardlinks::Recovery>),
    Link {
        method: Method,
        source: PathBuf,
        expected: FileInfo,
        targets: Vec<(PathBuf, FileInfo)>,
        dirs: Vec<Destination>,
    },
    Backup {
        source: PathBuf,
        expected: FileInfo,
        dirs: Vec<Destination>,
    },
    Verify(PathBuf),
}

fn blocked(path: &Path) -> bool {
    dirsize_core::explain::managed_folder(path).is_some()
        || dirsize_core::cleanup::safety::protected_path(path)
        || hardlinks::in_backup(path)
}

/// Deliberately conservative for multi-file linking. Other file types can still
/// be inspected. Configuration files and mutable build outputs get no bulk rule.
fn eligible(path: &Path) -> bool {
    !blocked(path)
        && !managed_link(path)
        && !path.components().any(|c| {
            ["bin", "obj", "target"]
                .iter()
                .any(|s| c.as_os_str().eq_ignore_ascii_case(s))
        })
        && path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "dll"
                        | "exe"
                        | "nupkg"
                        | "jar"
                        | "so"
                        | "dylib"
                        | "gguf"
                        | "safetensors"
                        | "zip"
                        | "msi"
                        | "deb"
                        | "rpm"
                        | "pkg"
                        | "jpg"
                        | "jpeg"
                        | "png"
                        | "webp"
                        | "mp4"
                        | "mkv"
                        | "mp3"
                        | "pdf"
                )
            })
}

fn binary(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "dll" | "exe" | "so" | "dylib" | "jar"
            )
        })
}

// This is a conservative layout hint, not an assertion about a particular updater.
// Never combine independently installed binaries in a single bulk selection.
fn package_key(path: &Path) -> Option<PathBuf> {
    let base = path.ancestors().find(|p| {
        p.file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("packages"))
    })?;
    let relative = path.strip_prefix(base).ok()?;
    let versioned = relative.components().take(2).any(|part| {
        let text = part.as_os_str().to_string_lossy();
        let core = text.split_once('-').map_or(text.as_ref(), |(v, _)| v);
        let mut tail = core.split('.').rev();
        (0..3).all(|_| {
            tail.next()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        })
    });
    versioned.then(|| relative.to_owned())
}

fn bulk_allowed(names: &[PathBuf]) -> bool {
    if !names.iter().any(|p| binary(p)) {
        return true;
    }
    let Some(key) = names.first().and_then(|p| package_key(p)) else {
        return false;
    };
    names
        .iter()
        .skip(1)
        .all(|p| package_key(p).as_ref() == Some(&key))
}

impl Workspace {
    pub fn focus(&mut self, path: PathBuf) {
        self.duplicates = false;
        self.packages = false;
        self.filter.clear();
        self.focus = Some(path);
        self.reset();
    }
    pub(super) fn invalidate(&mut self) {
        self.reset();
        self.message = None;
    }
    fn reset(&mut self) {
        self.listing = None;
        self.restore_from = None;
        self.stopped = false;
        self.index = 0;
        self.keep = 0;
        self.marked.clear();
        self.pending = None;
    }
    fn start(
        &mut self,
        ctx: &egui::Context,
        title: &str,
        total: usize,
        run: impl FnOnce(&Progress) -> Result<Outcome, String> + Send + 'static,
    ) {
        let progress = Arc::new(Progress::default());
        let worker = progress.clone();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(run(&worker));
            ctx.request_repaint();
        });
        self.job = Some(Job {
            progress,
            rx,
            title: title.to_owned(),
            total,
            close: false,
        });
    }
    fn scan(
        &mut self,
        store: &dirsize_core::TreeStore,
        ctx: &egui::Context,
        lang: Lang,
        ignored: &[PathBuf],
    ) {
        self.reset();
        self.generation = Some(store.generation());
        if self.duplicates {
            let mut candidates = duplicates::candidates(store, NodeId::ROOT);
            let before = candidates.count;
            candidates.retain(|p| {
                (!self.packages || hardlinks::package_path(p))
                    && eligible(p)
                    && !ignored.iter().any(|d| p.starts_with(d))
            });
            let excluded = before - candidates.count;
            self.start(
                ctx,
                lang.text("Dateien byteweise vergleichen", "Comparing file contents"),
                candidates.count,
                move |progress| {
                    let found =
                        duplicates::find(candidates, progress).map_err(|e| e.to_string())?;
                    let mut listing = Listing {
                        skipped: found.skipped + excluded,
                        ..Default::default()
                    };
                    for group in found.groups {
                        let mut by_volume = HashMap::<u64, Vec<(PathBuf, FileInfo)>>::new();
                        for path in group.paths {
                            if progress.cancel.load(Ordering::Relaxed) {
                                return Err("Cancelled".into());
                            }
                            match file_info(&path) {
                                Ok(info) if info.links == 1 && !info.stamp.link => {
                                    by_volume
                                        .entry(info.stamp.volume)
                                        .or_default()
                                        .push((path, info));
                                }
                                _ => listing.skipped += 1,
                            }
                        }
                        for mut copies in by_volume.into_values().filter(|v| v.len() > 1) {
                            copies.sort_by(|a, b| a.0.cmp(&b.0));
                            let saved = copies.iter().skip(1).map(|p| p.1.allocated).sum();
                            let info = copies[0].1.clone();
                            let (names, copies) = copies.into_iter().unzip();
                            listing.groups.push(Set {
                                managed: false,
                                original_mode: None,
                                readonly: false,
                                check: None,
                                names,
                                copies,
                                info,
                                saved,
                            });
                        }
                    }
                    listing.groups.sort_by(|a, b| {
                        b.saved
                            .cmp(&a.saved)
                            .then_with(|| a.names[0].cmp(&b.names[0]))
                    });
                    Ok(Outcome::Listed(listing))
                },
            );
        } else {
            let mut paths = hardlinks::candidates(store);
            if self.packages {
                paths.retain(|p| hardlinks::package_path(p));
            }
            self.start(
                ctx,
                lang.text("Hardlinks ermitteln", "Reading hard links"),
                paths.len(),
                move |progress| {
                    let inventory =
                        hardlinks::inspect(paths, progress).map_err(|e| e.to_string())?;
                    let history = History::load();
                    let protected = protection::Protected::load();
                    Ok(Outcome::Listed(Listing {
                        skipped: inventory.skipped,
                        groups: inventory
                            .groups
                            .into_iter()
                            .map(|g| Set {
                                managed: g.paths.iter().any(|p| managed_link(p)),
                                original_mode: protected.original_mode(&g.info),
                                readonly: g.paths[0]
                                    .symlink_metadata()
                                    .map_or(true, |m| m.permissions().readonly()),
                                check: Some(history.status(&g.paths[0], &g.info)),
                                saved: g.saved(),
                                names: g.paths,
                                info: g.info,
                                copies: Vec::new(),
                            })
                            .collect(),
                    }))
                },
            );
        }
    }
}

fn review_locations(
    ui: &mut egui::Ui,
    dirs: &[Destination],
    expected: &FileInfo,
    lang: Lang,
    unit: SizeUnitStyle,
) {
    let fmt = |b| format_size_locale(b, unit, lang);
    ui.heading(format!(
        "{} × {} = {}",
        dirs.len(),
        fmt(expected.stamp.len),
        fmt(expected.stamp.len.saturating_mul(dirs.len() as u64))
    ));
    ui.label(lang.text("Einmalige Dateikopien mit SHA-512. Für Schutz vor einem Laufwerksdefekt getrennte physische Datenträger wählen.",
                "One-time file copies with SHA-512. Choose separate physical drives to protect against drive failure."));
    let mut volumes = HashSet::from([expected.stamp.volume]);
    for d in dirs {
        ui.label(d.folder.display().to_string());
        if !volumes.insert(d.volume()) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                lang.text(
                    "Gleiches Volume – kein zusätzlicher Schutz vor Laufwerksausfall.",
                    "Same volume – no additional protection against drive failure.",
                ),
            );
        }
    }
}

impl Operation {
    fn title(&self, lang: Lang) -> &'static str {
        match self {
            Self::Folder(_) => lang.text("Ordner entkoppeln", "Detach folder"),
            Self::Restore(_) => lang.text("Als neue Datei wiederherstellen", "Restore as new file"),
            Self::Unlock { .. } => lang.text("Schreibschutz aufheben", "Remove write protection"),
            Self::Link {
                method: Method::Cow,
                ..
            } => lang.text("Unabhängig klonen", "Clone independently"),
            Self::Link {
                method: Method::Protected,
                ..
            } => lang.text("Verknüpfen und schützen", "Link and protect"),
            Self::Link { .. } => lang.text("Hardlinks erstellen", "Create hard links"),
            Self::Split(_) => lang.text("Hardlink auflösen", "Detach hard link"),
            Self::Backup { .. } => {
                lang.text("Unabhängige Kopien sichern", "Create independent backups")
            }
            Self::Verify(_) => lang.text("Sicherung prüfen", "Verify backup"),
        }
    }
    fn count(&self) -> usize {
        match self {
            Self::Folder(plan) => plan.count(),
            Self::Link { targets, dirs, .. } => targets.len() + dirs.len(),
            Self::Backup { dirs, .. } => dirs.len(),
            _ => 1,
        }
    }
    fn review(&self, ui: &mut egui::Ui, lang: Lang, unit: SizeUnitStyle) {
        let fmt = |b| format_size_locale(b, unit, lang);
        match self {
            Self::Folder(p) => p.review(ui, lang, unit),
            Self::Restore(r) => {
                ui.label(r.backup().display().to_string());
                ui.strong(r.output().display().to_string());
                ui.label(lang.text("SHA-512 muss zur Sicherung und zur ursprünglichen Referenz passen. Vorhandene Dateien und Hardlinks bleiben unverändert.","SHA-512 must match both backup and original reference. Existing files and links are left untouched."));
            }
            Self::Unlock { names, mode, .. } => {
                ui.strong(format!(
                    "{} {}",
                    names.len(),
                    lang.text(
                        "Namen werden wieder beschreibbar",
                        "names become writable again"
                    )
                ));
                #[cfg(unix)]
                ui.label(format!(
                    "{} {mode:04o}",
                    lang.text("Ursprüngliche Rechte", "Original permissions")
                ));
                #[cfg(windows)]
                let _ = mode;
                ScrollArea::vertical()
                    .max_height(ui.available_height() * 0.7)
                    .show(ui, |ui| {
                        for path in names {
                            ui.label(path.display().to_string());
                        }
                    });
            }
            Self::Split(job) => {
                ui.label(job.path().display().to_string());
                ui.heading(format!(
                    "{} +{}",
                    lang.text("Eigenständige Kopie", "Independent copy"),
                    fmt(job.copy_size())
                ));
                ui.label(format!("{} {}",job.links()-1,lang.text("andere Namen bleiben bei der bisherigen Datei. Nur der gewählte Pfad wird ersetzt.","other names stay with the shared file. Only the selected path will be replaced.")));
            }
            Self::Link {
                source,
                targets,
                method,
                dirs,
                expected,
            } => {
                ui.strong(format!(
                    "{} · {}",
                    lang.text("Bleibt", "Keep"),
                    source.display()
                ));
                ui.heading(format!(
                    "{} · ≈ {}",
                    targets.len(),
                    fmt(targets.iter().map(|t| t.1.allocated).sum())
                ));
                if *method == Method::Cow {
                    ui.label(lang.text("Copy-on-Write · getrennte Dateien, gemeinsam genutzte Blöcke. Die bisherigen Kopien kommen in den Papierkorb. Kein automatischer Wechsel zu Hardlinks.",
                        "Copy-on-write · separate files with shared blocks. Previous copies go to trash. No automatic fallback to hard links."));
                } else {
                    ui.label(lang.text("Die bisherigen Kopien kommen in den Papierkorb. Erst nach dem Leeren wird Platz frei. Direkte Änderungen an Inhalt und Rechten betreffen künftig alle verknüpften Namen.",
                    "Old copies go to trash. Space is freed after emptying it. In-place edits and permission changes will affect all linked names."));
                    if binary(source) || targets.iter().any(|(path, _)| binary(path)) {
                        ui.colored_label(ui.visuals().warn_fg_color,lang.text(
                        "Update-Risiko: Ein direktes Überschreiben aktualisiert alle Pfade. Vor getrennten Updates den betreffenden Hardlink auflösen.",
                        "Update risk: in-place writes update every path. Detach the affected link before independent updates."));
                    }
                    if *method == Method::Protected {
                        ui.colored_label(ui.visuals().warn_fg_color,lang.text("Schreibschutz gilt auch für die Quelle und kann Updates verhindern. Programme können ihn aufheben. Das lokale Protokoll zum Entsperren aufbewahren.","Write protection includes the source and can block updates. Applications can remove it. Keep the local log to unlock."));
                    }
                }
                if !dirs.is_empty() {
                    ui.strong(lang.text("Zuerst sichern und prüfen", "Back up and verify first"));
                    review_locations(ui, dirs, expected, lang, unit);
                }
                ScrollArea::vertical()
                    .max_height(ui.available_height() * 0.55)
                    .show(ui, |ui| {
                        for (path, _) in targets {
                            ui.label(path.display().to_string());
                        }
                    });
            }
            Self::Backup {
                source,
                expected,
                dirs,
            } => {
                ui.label(source.display().to_string());
                review_locations(ui, dirs, expected, lang, unit);
            }
            Self::Verify(path) => {
                ui.label(path.display().to_string());
            }
        }
    }
    fn run(self, progress: &Progress, lang: Lang) -> Result<Outcome, String> {
        let mut files = Vec::new();
        let mut lines = Vec::new();
        let mut changed = false;
        let mut failed = false;
        let check = || {
            if progress.cancel.load(Ordering::Relaxed) {
                Err(std::io::ErrorKind::Interrupted.into())
            } else {
                Ok(())
            }
        };
        if let Self::Backup {
            source,
            expected,
            dirs,
        }
        | Self::Link {
            source,
            expected,
            dirs,
            ..
        } = &self
        {
            platform::require_scan_access(source)?;
            for d in dirs {
                let result = platform::require_destination_access(&d.folder).and_then(|_| {
                    hardlinks::backup(source, expected, d, progress).map_err(|e| e.to_string())
                });
                match result {
                    Ok(path) => {
                        files.push(path);
                        progress.checked.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) => {
                        lines.push(format!("{} · {e}", d.folder.display()));
                        lines.push(
                            lang.text("Keine Kopie verknüpft.", "No files linked.")
                                .to_owned(),
                        );
                        return Ok(Outcome::Done {
                            changed: false,
                            failed: true,
                            lines,
                            files,
                        });
                    }
                }
            }
            if !dirs.is_empty() {
                lines.push(format!(
                    "{} {}",
                    files.len(),
                    lang.text(
                        "Sicherungen mit SHA-512 geprüft",
                        "backups verified with SHA-512"
                    )
                ));
            }
        }
        match self {
            Self::Folder(p) => return Ok(p.run(progress, lang)),
            Self::Restore(r) => {
                platform::require_scan_access(r.backup())?;
                platform::require_destination_access(r.output())?;
                r.apply(progress).map_err(|e| e.to_string())?;
                lines.push(format!(
                    "{} · {}",
                    lang.text("Kopie wiederhergestellt", "Copy restored"),
                    r.output().display()
                ));
                changed = true;
            }
            Self::Unlock {
                names,
                expected,
                mode,
            } => {
                check().map_err(|e: std::io::Error| e.to_string())?;
                if names.len() as u64 != expected.links {
                    return Err("Link count changed".into());
                }
                for p in &names {
                    platform::require_destination_access(p)?;
                    if blocked(p) || file_info(p).as_ref().ok() != Some(&expected) {
                        return Err("Selection changed".into());
                    }
                }
                protection::write_protection(&names[0], &expected, Some(mode))
                    .map_err(|e| e.to_string())?;
                changed = true;
                lines.push(
                    lang.text(
                        "Ursprüngliche Rechte wiederhergestellt",
                        "Original permissions restored",
                    )
                    .to_owned(),
                );
            }
            Self::Split(job) => {
                platform::require_destination_access(job.path())?;
                job.apply(check).map_err(|e| e.to_string())?;
                job.log();
                changed = true;
                lines.push(format!(
                    "{} · {}",
                    lang.text("Eigenständige Kopie erstellt", "Independent copy created"),
                    job.path().display()
                ));
            }
            Self::Verify(path) => {
                platform::require_scan_access(&path)?;
                hardlinks::verify_backup(&path, progress).map_err(|e| e.to_string())?;
                lines.push(format!("SHA-512 OK · {}", path.display()));
            }
            Self::Backup { .. } => {}
            Self::Link {
                source,
                expected,
                targets,
                method,
                ..
            } => {
                let clone = method == Method::Cow;
                if method == Method::Protected {
                    platform::require_destination_access(&source)?;
                    protection::check_protectable(&source, &expected).map_err(|e| e.to_string())?;
                }
                let mut current = expected;
                let mut linked = Vec::new();
                for (path, stamp) in targets {
                    let result = (|| -> Result<(), String> {
                        platform::require_scan_access(&source)?;
                        platform::require_destination_access(&path)?;
                        if file_info(&source).as_ref().ok() != Some(&current)
                            || file_info(&path).as_ref().ok() != Some(&stamp)
                        {
                            return Err(lang
                                .text("Datei geändert. Bitte neu prüfen.", "File changed. Rescan.")
                                .into());
                        }
                        let mut first = true;
                        let operation = duplicates::dedupe_observed(
                            &source,
                            &path,
                            if clone {
                                duplicates::Action::Clone
                            } else {
                                duplicates::Action::Hardlink
                            },
                            true,
                            || {
                                check()?;
                                if first {
                                    first = false;
                                    if file_info(&source)? != current || file_info(&path)? != stamp
                                    {
                                        return Err(std::io::Error::other("Selection changed"));
                                    }
                                }
                                Ok(())
                            },
                        );
                        // A journal error can occur after publishing the link. Include
                        // that name when protecting the successfully linked subset.
                        if let Err(e) = &operation {
                            if clone
                                || !file_info(&path)
                                    .is_ok_and(|f| f.stamp.same_object(&current.stamp))
                            {
                                return Err(e.to_string());
                            }
                        }
                        changed = true;
                        progress.checked.fetch_add(1, Ordering::Relaxed);
                        let next = file_info(&source).map_err(|e| e.to_string())?;
                        if !next.stamp.same_object(&current.stamp)
                            || next.links != current.links + u64::from(!clone)
                            || next.stamp.modified != current.stamp.modified
                        {
                            return Err(lang.text("Quelle geändert", "Source changed").into());
                        }
                        linked.push(path.clone());
                        current = next;
                        operation.map_err(|e| e.to_string())
                    })();
                    if let Err(e) = result {
                        failed = true;
                        lines.push(format!("{} · {e}", path.display()));
                        break;
                    }
                }
                if method == Method::Protected && changed {
                    let result = if current.links != linked.len() as u64 + 1
                        || linked
                            .iter()
                            .any(|p| file_info(p).ok().as_ref() != Some(&current))
                    {
                        Err(std::io::Error::other("Link count changed"))
                    } else {
                        protection::write_protection(&source, &current, None)
                    };
                    if let Err(e) = result {
                        failed = true;
                        lines.push(format!(
                            "{} · {e}",
                            lang.text(
                                "Achtung, Schreibschutz fehlgeschlagen",
                                "Warning, write protection failed"
                            )
                        ));
                    } else {
                        lines.push(
                            lang.text("Schreibschutz aktiviert", "Write protection enabled")
                                .into(),
                        );
                    }
                }
                let done = progress
                    .checked
                    .load(Ordering::Relaxed)
                    .saturating_sub(files.len());
                let label = match (clone, done) {
                    (true, 1) => lang.text("unabhängiger Klon", "independent clone"),
                    (true, _) => lang.text("unabhängige Klone", "independent clones"),
                    (false, 1) => lang.text("Kopie verknüpft", "copy linked"),
                    (false, _) => lang.text("Kopien verknüpft", "copies linked"),
                };
                lines.push(format!("{done} {label}"));
            }
        }
        Ok(Outcome::Done {
            changed,
            failed,
            lines,
            files,
        })
    }
}

impl DirectorySizeApp {
    pub(super) fn invalidate_link_history(&mut self) {
        self.analysis.links.invalidate();
        self.pane_tabs.invalidate_link_history();
        for tab in self.tabs.iter_mut().flatten() {
            tab.analysis.links.invalidate();
            tab.pane_tabs.invalidate_link_history();
        }
    }

    /// Keep scans, navigation and global file shortcuts out of confirmation and work screens.
    pub(super) fn hardlink_dialog(&mut self, ui: &mut egui::Ui) -> bool {
        let ctx = ui.ctx().clone();
        let lang = self.settings.lang;
        let w = &mut self.analysis.links;
        if let Some(op) = &w.pending {
            let mut answer = None;
            egui::CentralPanel::default().show(ui, |ui| {
                ui.heading(op.title(lang));
                ui.separator();
                op.review(ui, lang, self.settings.size_unit_style);
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui.button(lang.text("Zurück", "Back")).clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        answer = Some(false);
                    }
                    if ui.button(op.title(lang)).clicked() {
                        answer = Some(true);
                    }
                });
            });
            if let Some(confirmed) = answer {
                let op = w.pending.take().unwrap();
                if confirmed {
                    w.start(&ctx, op.title(lang), op.count(), move |p| op.run(p, lang));
                }
            }
            return true;
        }
        let Some(job) = &mut w.job else { return false };
        if ctx.input(|i| i.viewport().close_requested()) {
            job.close = true;
            job.progress.cancel.store(true, Ordering::Relaxed);
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let result = match job.rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Disconnected) => Err(lang
                .text(
                    "Vorgang unterbrochen. Bitte neu scannen.",
                    "Interrupted. Please rescan.",
                )
                .into()),
            Err(mpsc::TryRecvError::Empty) => {
                egui::Modal::new(egui::Id::unique("hardlink-work")).show(&ctx, |ui| {
                    ui.heading(&job.title);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!(
                            "{} / {}",
                            job.progress.checked.load(Ordering::Relaxed),
                            job.total
                        ));
                        if ui.button(lang.text("Stoppen", "Stop")).clicked() {
                            job.progress.cancel.store(true, Ordering::Relaxed);
                        }
                    });
                });
                ctx.request_repaint_after(Duration::from_millis(100));
                return true;
            }
        };
        if job.close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        w.job = None;
        match result {
            Err(e) => {
                w.stopped = true;
                w.message = Some((e, true));
            }
            Ok(Outcome::Checked {
                checks,
                cancelled,
                unknown,
                remember,
            }) => {
                let mut alerts = 0;
                let count = checks.len();
                if let Some(list) = &mut w.listing {
                    for (i, check) in checks {
                        if check.alert() {
                            if alerts == 0 {
                                w.restore_from = None;
                                w.index = i;
                            }
                            alerts += 1;
                        }
                        list.groups[i].check = Some(check);
                    }
                }
                self.log_dirty = true;
                let message = if remember && !cancelled && alerts == 0 && count == 1 {
                    lang.text(
                        "SHA-512-Referenz gespeichert. Frühere Änderungen sind unbekannt.",
                        "SHA-512 reference saved. Earlier changes are unknown.",
                    )
                    .to_owned()
                } else {
                    let title = if cancelled {
                        lang.text("Gestoppt", "Stopped")
                    } else {
                        "SHA-512"
                    };
                    if lang == Lang::De {
                        format!("{title} · Gruppen geprüft: {count} · Warnungen: {alerts} · Ohne Referenz: {unknown}")
                    } else {
                        format!("{title} · Groups checked: {count} · Alerts: {alerts} · No reference: {unknown}")
                    }
                };
                w.message = Some((message, alerts > 0));
            }
            Ok(Outcome::Listed(listing)) => {
                if let Some(selected) = w.focus.take() {
                    if let Some(index) = listing
                        .groups
                        .iter()
                        .position(|g| g.names.contains(&selected))
                    {
                        w.index = index;
                        w.origin = None;
                        w.show_managed |= listing.groups[index].managed;
                    } else {
                        w.message = Some((
                            lang.text(
                                "Für diese Datei wurde kein Hardlink gefunden.",
                                "No hard link found for this file.",
                            )
                            .into(),
                            false,
                        ));
                    }
                }
                w.listing = Some(listing);
            }
            Ok(Outcome::Done {
                changed,
                files,
                lines,
                failed,
            }) => {
                w.message = Some((lines.join("\n"), failed));
                w.saved.extend(files);
                if changed || failed {
                    if changed && w.duplicates && w.method != Method::Cow {
                        w.focus = w
                            .listing
                            .as_ref()
                            .and_then(|l| l.groups.get(w.index))
                            .and_then(|g| g.names.get(w.keep))
                            .cloned();
                        w.filter.clear();
                    }
                    w.reset();
                    if w.method != Method::Cow {
                        w.duplicates = false;
                    }
                    self.analysis.similar = Default::default();
                    self.analysis.clear_duplicate_results();
                    self.log_dirty = true;
                    self.basket_sync_key = None;
                    let options = self.scan_options();
                    if let Err(e) = self.vm.start_refresh_subtree_async(NodeId::ROOT, options) {
                        self.status_toast = Some((e, true));
                    }
                    self.refresh_secondary_if_open();
                }
            }
        }
        false
    }

    pub(super) fn show_hardlinks(&mut self, ui: &mut egui::Ui) {
        let Some(store) = self.vm.store() else { return };
        let lang = self.settings.lang;
        let fmt = |n| format_size_locale(n, self.settings.size_unit_style, lang);
        let w = &mut self.analysis.links;
        let mut start = false;
        ui.horizontal_wrapped(|ui| {
            ui.heading("Hardlinks");
            if ui
                .selectable_value(
                    &mut w.duplicates,
                    false,
                    lang.text("Verknüpfte Dateien", "Existing links"),
                )
                .changed()
            {
                w.reset();
                w.filter.clear();
                w.message = None;
            }
            if ui
                .selectable_value(
                    &mut w.duplicates,
                    true,
                    lang.text("Kopien verknüpfen", "Link duplicates"),
                )
                .changed()
            {
                w.reset();
                w.filter.clear();
                w.message = None;
            }
            ui.separator();
            if ui
                .checkbox(
                    &mut w.packages,
                    lang.text("Nur NuGet-Pfade", "NuGet paths only"),
                )
                .changed()
            {
                w.reset();
            }
            start = ui
                .add_enabled(
                    !self.vm.is_busy(),
                    egui::Button::new(if w.duplicates {
                        lang.text("Bytegleich suchen", "Find identical files")
                    } else {
                        lang.text("Neu prüfen", "Refresh")
                    }),
                )
                .clicked();
        });
        ui.horizontal_wrapped(|ui| {
            ui.weak(lang.text("Gesamter Scan", "Entire scan"));
            ui.label(store.root_path().display().to_string());
            if self.last_scan.as_ref().is_some_and(|s| s.errors > 0) || self.vm.last_scan_stopped()
            {
                ui.colored_label(
                    self.palette.accent,
                    lang.text("Scan unvollständig", "Incomplete scan"),
                );
            }
        });
        let mut edit_ignore = None;
        ui.horizontal_wrapped(|ui|{
            if ui.button(lang.text("Ordner ausschließen …","Exclude folder…")).clicked(){
                if let Some(dir)=pick_folder_dialog(None){
                    edit_ignore=Some((dir,true));
                }
            }
            if !w.duplicates && ui.add_enabled(!w.packages && w.listing.is_some() && !self.vm.is_busy(),egui::Button::new(lang.text("Ordner entkoppeln …","Detach folder…")))
                .on_hover_text(lang.text("Alle erfassten Gruppen im gewählten Ordner. Dafür NuGet-Filter ausschalten.","All scanned groups in the chosen folder. Turn off the NuGet filter first.")).clicked(){
                if let Some(dir)=pick_folder_dialog(Some(store.root_path())){
                    match folder::Plan::prepare(store.root_path(),&dir,w.listing.as_ref().unwrap(),|p|self.basket.mark(p)!=basket::BasketMark::None){
                        Ok(plan)=>w.pending=Some(Operation::Folder(plan)),
                        Err(e)=>w.message=Some((e.to_string(),true))
                    }
                }
            }
            if !self.settings.hardlink_ignored.is_empty(){
                ui.menu_button(format!("{} ({})",lang.text("Ausschlüsse","Exclusions"),self.settings.hardlink_ignored.len()),|ui|{
                    for p in &self.settings.hardlink_ignored {
                        if ui.button(format!("×  {}",p.display())).on_hover_text(lang.text("Ausschluss aufheben","Remove exclusion")).clicked(){edit_ignore=Some((p.clone(),false));ui.close();}
                    }
                });
            }
        });
        if let Some((dir, add)) = edit_ignore {
            let previous = self.settings.hardlink_ignored.clone();
            self.settings.hardlink_ignored.retain(|p| p != &dir);
            if add {
                self.settings.hardlink_ignored.push(dir.clone());
            }
            if let Err(e) = self.settings.save() {
                self.settings.hardlink_ignored = previous;
                w.message = Some((e, true));
            } else {
                w.reset();
                w.message = Some((
                    format!(
                        "{} · {}",
                        if add {
                            lang.text(
                                "Von neuen Verknüpfungen ausgeschlossen",
                                "Excluded from future linking",
                            )
                        } else {
                            lang.text("Ausschluss aufgehoben", "Exclusion removed")
                        },
                        dir.display()
                    ),
                    false,
                ));
            }
            return;
        }
        if self.vm.is_busy() {
            ui.spinner();
            return;
        }
        if w.generation != Some(store.generation()) {
            w.reset();
            w.generation = Some(store.generation());
        }
        if start && !w.duplicates {
            w.message = None;
            w.reset();
            let opts = self.scan_options();
            if let Err(e) = self.vm.start_refresh_subtree_async(NodeId::ROOT, opts) {
                self.status_toast = Some((e, true));
            }
            return;
        }
        if start || (!w.duplicates && w.listing.is_none() && !w.stopped) {
            if start {
                w.message = None;
            }
            w.scan(store, ui.ctx(), lang, &self.settings.hardlink_ignored);
            return;
        }
        if let Some((text, failed)) = &w.message {
            let close = ui
                .horizontal_wrapped(|ui| {
                    let close = ui.small_button("×").clicked();
                    ui.colored_label(
                        if *failed {
                            self.palette.danger
                        } else {
                            self.palette.text_primary
                        },
                        text,
                    );
                    close
                })
                .inner;
            if close {
                w.message = None;
            }
        }
        if !w.saved.is_empty() {
            ui.collapsing(
                lang.text("Erstellte Sicherungen", "Created backups"),
                |ui| {
                    for p in &w.saved {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .small_button(lang.text("SHA-512 prüfen", "Verify SHA-512"))
                                .clicked()
                            {
                                w.pending = Some(Operation::Verify(p.clone()));
                            }
                            ui.label(p.display().to_string());
                        });
                    }
                },
            );
        }
        if w.duplicates {
            ui.weak(lang.text("Nur bytegleiche, eigenständige Dateien je Volume. Keine automatische Auswahl. Programme vor dem Verknüpfen schließen.",
                "Only independent, byte-identical files per volume. No automatic selection. Close affected applications first."));
        } else {
            ui.weak(lang.text("Alle Namen sind gleichwertig. Direktes Überschreiben verändert alle Verweise. Beim Auflösen wird nur der gewählte Pfad unabhängig.",
                "Every name is equal. In-place writes affect all links. Detaching makes only the chosen path independent."));
        }
        let Some(list) = w.listing.as_ref() else {
            return;
        };
        let total = list
            .groups
            .iter()
            .map(|g| g.saved)
            .fold(0u64, u64::saturating_add);
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!(
                "{} {} · ≈ {} {}",
                list.groups.len(),
                if list.groups.len() == 1 {
                    lang.text("Gruppe", "group")
                } else {
                    lang.text("Gruppen", "groups")
                },
                fmt(total),
                if w.duplicates {
                    lang.text(
                        "Potenzial nach Leeren des Papierkorbs",
                        "potential after emptying trash",
                    )
                } else {
                    lang.text("im Scan eingespart", "saved in this scan")
                }
            ));
            ui.label(format!(
                "{} {}",
                list.skipped,
                lang.text("übersprungen", "skipped")
            ));
            if ui
                .add(
                    TextEdit::singleline(&mut w.filter)
                        .hint_text(lang.text("Name oder Pfad", "Name or path")),
                )
                .changed()
            {
                w.index = usize::MAX;
                w.marked.clear();
                w.keep = 0;
            }
        });
        if list.groups.is_empty() {
            ui.label(lang.text(
                "Keine passenden Dateien im Scan.",
                "No matching files in this scan.",
            ));
            return;
        }
        if !w.duplicates {
            let managed = list.groups.iter().filter(|g| g.managed).count();
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut w.origin,
                    None,
                    lang.text("Alle sichtbaren", "All visible"),
                );
                for origin in [Origin::Recorded, Origin::Unknown] {
                    ui.selectable_value(&mut w.origin, Some(origin), origin.label(lang));
                }
                ui.checkbox(
                    &mut w.show_managed,
                    format!(
                        "{} ({managed})",
                        lang.text("Werkzeugpfade zeigen", "Show tool paths")
                    ),
                );
                if w.show_managed {
                    ui.selectable_value(
                        &mut w.origin,
                        Some(Origin::Managed),
                        lang.text("Nur Werkzeugpfade", "Tool paths only"),
                    );
                } else if w.origin == Some(Origin::Managed) {
                    w.origin = None;
                }
            });
            if managed > 0 {
                ui.weak(lang.text("Build-, Git- und Paketpfade sind anhand der Ordnerstruktur erkannt und vom Entkoppeln ausgenommen.","Build, Git and package paths are inferred from folder names and excluded from detachment."));
            }
        }
        let query = w.filter.to_lowercase();
        let matches: Vec<_> = list
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                w.duplicates
                    || ((!g.managed || w.show_managed)
                        && w.origin.is_none_or(|o| {
                            if o == Origin::Managed {
                                g.managed
                            } else {
                                g.origin() == o
                            }
                        }))
            })
            .filter(|(_, g)| {
                query.is_empty()
                    || g.names
                        .iter()
                        .any(|p| p.to_string_lossy().to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        if matches.is_empty() {
            ui.label(lang.text("Keine Treffer.", "No matches."));
            return;
        }
        if !matches.contains(&w.index) {
            w.keep = 0;
            w.marked.clear();
            w.restore_from = None;
            w.index = matches[0];
        }
        let mut request = None;
        if !w.duplicates {
            ui.horizontal_wrapped(|ui|{
                if ui.button(lang.text("Alle gefilterten Gruppen prüfen","Check filtered groups")).clicked(){request=Some(integrity::Request::All);}
                ui.weak(lang.text("SHA-512 prüft den aktuellen Inhalt. Zwischenzeitliche Änderungen können unbemerkt bleiben.","SHA-512 checks current content. Changes between checks can go unnoticed."));
                if !ActionLog::is_persistent(){ui.colored_label(self.palette.accent,lang.text("Nur diese Sitzung","Session only"));}
            });
        }
        ui.separator();
        let width = (ui.available_width() * 0.30).clamp(195., 380.);
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(width, height),
                Layout::top_down(Align::Min),
                |ui| {
                    ScrollArea::vertical().id_salt("link-groups").show_rows(
                        ui,
                        46.,
                        matches.len(),
                        |ui, range| {
                            for j in range {
                                let i = matches[j];
                                let g = &list.groups[i];
                                let name =
                                    g.names[0].file_name().unwrap_or_default().to_string_lossy();
                                let count = if w.duplicates {
                                    format!("{} {}", g.names.len(), lang.text("Dateien", "files"))
                                } else {
                                    format!(
                                        "{} / {} {}",
                                        g.names.len(),
                                        g.info.links,
                                        lang.text("Pfade", "paths")
                                    )
                                };
                                let mut label = format!("{count} · {}", fmt(g.saved));
                                let mut color=self.palette.text_secondary;
                                if let Some(check)=&g.check{
                                    if check.alert(){color=self.palette.danger;}
                                    else if check.status==Status::Equal{color=self.palette.success;}
                                    label.push_str(&format!(" · {}",check.label(lang==Lang::De)));
                                }
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 46.),
                                    Sense::click(),
                                );
                                let style = ui.style().interact_selectable(&resp, w.index == i);
                                let painter = ui.painter_at(rect);
                                painter.rect_filled(rect, 0, style.weak_bg_fill);
                                painter.text(
                                    rect.left_top() + Vec2::new(7., 5.),
                                    Align2::LEFT_TOP,
                                    name,
                                    FontId::proportional(14.),
                                    style.text_color(),
                                );
                                painter.text(
                                    rect.left_top() + Vec2::new(7., 25.),
                                    Align2::LEFT_TOP,
                                    label,
                                    FontId::proportional(12.),
                                    color,
                                );
                                if resp.clicked() && w.index != i {
                                    w.index = i;
                                    w.restore_from=None;
                                    w.keep = 0;
                                    w.marked.clear();
                                }
                            }
                        },
                    );
                },
            );
            ui.separator();
            let g = &list.groups[w.index];
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), height),
                Layout::top_down(Align::Min),
                |ui| {
                    let src = &g.names[w.keep];
                    let info = g.copies.get(w.keep).unwrap_or(&g.info);
                    ui.heading(src.file_name().unwrap_or_default().to_string_lossy());
                    if !w.duplicates {ui.strong(g.origin().label(lang));}
                    if let Some(status)=&g.check{
                        if let Some(action)=integrity::detail(ui,status,lang,self.palette){request=Some(action);}
                    }
                    if !w.duplicates {
                        ui.horizontal_wrapped(|ui|{
                            if g.readonly {
                                ui.strong(lang.text("Schreibgeschützt","Read-only"));
                                if let Some(mode)=g.original_mode {
                                    let complete=!g.managed && g.names.len() as u64==info.links && g.names.iter().all(|p|!blocked(p) && self.basket.mark(p)==basket::BasketMark::None);
                                    if ui.add_enabled(complete,egui::Button::new(lang.text("Schreibschutz aufheben …","Remove write protection…"))).on_hover_text(lang.text("Alle Namen müssen erfasst und verfügbar sein.","All names must be scanned and available.")).clicked(){
                                        w.pending=Some(Operation::Unlock{names:g.names.clone(),expected:info.clone(),mode});
                                    }
                                }else{ui.weak(lang.text("Keine passenden ursprünglichen Rechte im Protokoll.","No matching permission record."));}
                            }
                            if g.check.as_ref().is_some_and(|c|c.reference.is_some()) && ui.button(lang.text("Aus Sicherung wiederherstellen …","Restore from backup…")).on_hover_text(lang.text("Zuerst Sicherungsordner auswählen, dann einen Zielordner für die neue Datei.","First select the backup folder, then a destination for the new file.")).clicked(){
                                if let Some(from)=pick_folder_dialog(w.saved.last().and_then(|p|p.parent())){
                                    w.restore_from=Some(from);
                                }
                            }
                        });
                        if let Some(from)=&w.restore_from{
                            let mut close=false;
                            ui.horizontal_wrapped(|ui|{
                                ui.label(from.display().to_string());
                                if ui.button(lang.text("Ziel für neue Datei wählen …","Choose destination for new file…")).clicked(){
                                    if let Some(dir)=pick_folder_dialog(None){
                                        match Destination::new(&dir).and_then(|d|hardlinks::Recovery::prepare(src,info,from,d)){
                                            Ok(plan)=>{w.pending=Some(Operation::Restore(Box::new(plan)));close=true;}
                                            Err(e)=>w.message=Some((e.to_string(),true))
                                        }
                                    }
                                }
                                if ui.button("×").clicked(){close=true;}
                            });
                            if close{w.restore_from=None;}
                        }
                        ui.strong(format!(
                            "{} {} · {} {} · {} {}",
                            info.links,
                            lang.text("Hardlinks insgesamt", "links on volume"),
                            g.names.len(),
                            lang.text("im Scan", "in scan"),
                            fmt(info.allocated),
                            lang.text("belegt", "allocated")
                        ));
                        if info.links > g.names.len() as u64 {
                            ui.colored_label(
                                self.palette.accent,
                                lang.text(
                                    "Weitere Namen liegen außerhalb der erfassten Pfade.",
                                    "More names exist outside the scanned paths.",
                                ),
                            );
                        }
                        ui.label(format!(
                            "{} {} · ≈ {} {}",
                            lang.text(
                                "Zusätzlicher Platz pro Kopie ca.",
                                "Estimated space per detached copy"
                            ),
                            fmt(info.stamp.len),
                            fmt(g.saved),
                            lang.text("im Scan eingespart", "saved in scan")
                        ));
                    } else {
                        if w.method.select(ui,lang) && !bulk_allowed(&g.names) && w.marked.len()>1 {
                            w.marked.clear();
                        }
                        ui.label(lang.text(
                            "Quelle wählen, dann die zu ersetzenden Kopien markieren.",
                            "Choose the source, then select copies to replace.",
                        ));
                        if ui
                            .add_enabled(
                                !w.marked.is_empty()
                                    && (!w.before_link || !w.destinations.is_empty()),
                                egui::Button::new(format!(
                                    "{} ({})",
                                    lang.text("Auswahl prüfen", "Review"),
                                    w.marked.len()
                                )),
                            )
                            .clicked()
                        {
                            let plan = (|| -> Result<Operation, String> {
                                let expected = info.clone();
                                if file_info(src).as_ref().ok() != Some(&expected) {
                                    return Err(lang
                                        .text(
                                            "Quelle geändert. Neu suchen.",
                                            "Source changed. Rescan.",
                                        )
                                        .into());
                                }
                                let mut targets = Vec::new();
                                for (i, p) in g
                                    .names
                                    .iter()
                                    .enumerate()
                                    .filter(|(i, _)| w.marked.contains(i))
                                {
                                    let stamp = g.copies[i].clone();
                                    if file_info(p).as_ref().ok() != Some(&stamp) {
                                        return Err(lang
                                            .text(
                                                "Kopie geändert. Neu suchen.",
                                                "Copy changed. Rescan.",
                                            )
                                            .into());
                                    }
                                    if i == w.keep
                                        || stamp.links != 1
                                        || expected.links != 1
                                        || stamp.stamp.volume != expected.stamp.volume
                                        || self.basket.mark(p) != basket::BasketMark::None
                                        || self.basket.mark(src) != basket::BasketMark::None
                                    {
                                        return Err(lang
                                            .text(
                                                "Auswahl geändert oder im Löschkorb.",
                                                "Selection changed or marked in basket.",
                                            )
                                            .into());
                                    }
                                    targets.push((p.clone(), stamp));
                                }
                                Ok(Operation::Link {
                                    method:w.method,
                                    source: src.clone(),
                                    expected,
                                    targets,
                                    dirs: if w.before_link {
                                        w.destinations.clone()
                                    } else {
                                        vec![]
                                    },
                                })
                            })();
                            match plan {
                                Ok(p) => w.pending = Some(p),
                                Err(e) => w.message = Some((e, true)),
                            }
                        }
                    }
                    if w.duplicates {
                        let bulk=w.method==Method::Cow || bulk_allowed(&g.names);
                        if !bulk{
                            ui.colored_label(self.palette.accent,lang.text(
                                "Getrennte Updates möglich. Programmdateien nur einzeln verknüpfen.",
                                "Independent updates possible. Link program files individually."));
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(
                                &mut w.before_link,
                                lang.text("Vorher sichern", "Back up before linking"),
                            );
                            if w.before_link && w.destinations.is_empty() {
                                ui.weak(lang.text(
                                    "Unten Zielordner hinzufügen",
                                    "Add a destination below",
                                ));
                            }
                            if bulk && ui
                                .small_button(
                                    lang.text("Alle Kopien markieren", "Select all copies"),
                                )
                                .clicked()
                            {
                                w.marked = (0..g.names.len())
                                    .filter(|&i| {
                                        i != w.keep
                                            && self.basket.mark(&g.names[i])
                                                == basket::BasketMark::None
                                    })
                                    .collect();
                            }
                            if ui.small_button(lang.text("Keine", "Clear")).clicked() {
                                w.marked.clear();
                            }
                        });
                    }
                    ui.collapsing(
                        lang.text("Sicherungskopien · SHA-512", "Backup copies · SHA-512"),
                        |ui| {
                            ui.label(src.display().to_string());
                            let mut remove = None;
                            for (n, dest) in w.destinations.iter().enumerate() {
                                ui.horizontal_wrapped(|ui| {
                                    if ui.small_button("×").clicked() {
                                        remove = Some(n);
                                    }
                                    ui.label(dest.folder.display().to_string());
                                });
                            }
                            if let Some(i) = remove {
                                w.destinations.remove(i);
                            }
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .button(lang.text("+ Zielordner", "+ Destination"))
                                    .clicked()
                                {
                                    if let Some(dir) = pick_folder_dialog(None) {
                                        match Destination::new(&dir) {
                                            Ok(dest) => {
                                                if !w
                                                    .destinations
                                                    .iter()
                                                    .any(|d| d.folder == dest.folder)
                                                {
                                                    w.destinations.push(dest);
                                                }
                                            }
                                            Err(e) => w.message = Some((e.to_string(), true)),
                                        }
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        !w.destinations.is_empty(),
                                        egui::Button::new(format!(
                                            "{} · {} × {}",
                                            lang.text("Sichern …", "Back up…"),
                                            w.destinations.len(),
                                            fmt(info.stamp.len)
                                        )),
                                    )
                                    .clicked()
                                {
                                    match file_info(src) {
                                        Ok(expected) => {
                                            w.pending = Some(Operation::Backup {
                                                source: src.clone(),
                                                expected,
                                                dirs: w.destinations.clone(),
                                            })
                                        }
                                        Err(e) => w.message = Some((e.to_string(), true)),
                                    }
                                }
                            });
                        },
                    );
                    ui.separator();
                    ScrollArea::vertical()
                        .id_salt(("link-paths", w.index))
                        .show(ui, |ui| {
                            for (i, path) in g.names.iter().enumerate() {
                                let busy = self.basket.mark(path) != basket::BasketMark::None;
                                ui.push_id(i, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        if w.duplicates {
                                            if ui
                                                .radio_value(
                                                    &mut w.keep,
                                                    i,
                                                    lang.text("Quelle", "Source"),
                                                )
                                                .changed()
                                            {
                                                w.marked.clear();
                                            }
                                            if w.keep != i {
                                                let mut marked = w.marked.contains(&i);
                                                if ui
                                                    .add_enabled(
                                                        !busy,
                                                        egui::Checkbox::new(
                                                            &mut marked,
                                                            lang.text("Ersetzen", "Replace"),
                                                        ),
                                                    )
                                                    .changed()
                                                {
                                                    if marked {
                                                        if w.method!=Method::Cow && !bulk_allowed(&g.names){ w.marked.clear(); }
                                                        w.marked.insert(i);
                                                    } else {
                                                        w.marked.remove(&i);
                                                    }
                                                }
                                            }
                                        } else if ui
                                            .add_enabled(
                                                !busy && !g.managed && !blocked(path) && !g.readonly,
                                                egui::Button::new(lang.text(
                                                    "Hardlink auflösen …",
                                                    "Detach hard link…",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            match Detach::prepare(path, info) {
                                                Ok(plan) => {
                                                    w.pending = Some(Operation::Split(plan))
                                                }
                                                Err(e) => w.message = Some((e.to_string(), true)),
                                            }
                                        }
                                        if ui
                                            .small_button(lang.text("Pfad kopieren", "Copy path"))
                                            .clicked()
                                        {
                                            ui.ctx().copy_text(path.display().to_string());
                                        }
                                        if busy {
                                            ui.weak(lang.text("Im Löschkorb", "In basket"));
                                        }
                                    });
                                    ui.label(path.display().to_string());
                                    ui.separator();
                                });
                            }
                        });
                },
            );
        });
        if let Some(action) = request {
            w.verify(action, &matches, ui.ctx(), lang);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dirsize_core::temp_dir::TempDir;

    #[test]
    fn backup_failure_blocks_linking_and_preserves_every_original() {
        let d = TempDir::new().unwrap();
        let a = d.path().join("a.dll");
        let b = d.path().join("b.dll");
        std::fs::write(&a, b"same").unwrap();
        std::fs::write(&b, b"same").unwrap();
        let expected = file_info(&a).unwrap();
        let copy = file_info(&b).unwrap();
        let dest = TempDir::new_in(d.path()).unwrap();
        let location = Destination::new(dest.path()).unwrap();
        drop(dest);
        let op = Operation::Link {
            method: Method::Shared,
            source: a.clone(),
            expected: expected.clone(),
            targets: vec![(b.clone(), copy.clone())],
            dirs: vec![location],
        };
        let result = op.run(&Progress::default(), Lang::En).unwrap();
        assert!(matches!(
            result,
            Outcome::Done {
                changed: false,
                failed: true,
                ..
            }
        ));
        assert_eq!(file_info(&a).unwrap(), expected);
        assert_eq!(file_info(&b).unwrap(), copy);
    }
    #[test]
    fn bulk_linking_requires_the_same_versioned_package_path_for_dlls() {
        let a = PathBuf::from("a/packages/Zip.0.1.0/lib/net8.0/zip.dll");
        let b = PathBuf::from("b/packages/Zip.0.1.0/lib/net8.0/zip.dll");
        let c = PathBuf::from("c/packages/Zip.1.0.0/lib/net8.0/zip.dll");
        assert!(bulk_allowed(&[a.clone(), b]));
        assert!(!bulk_allowed(&[a, c]));
        assert!(!bulk_allowed(&["a/zip.dll".into(), "b/zip.dll".into()]));
        assert!(bulk_allowed(&["a/film.mp4".into(), "b/film.mp4".into()]));
    }
    #[test]
    fn managed_link_paths_are_conservative() {
        for p in [
            "repo/target/debug/deps/app",
            "one/.git/objects/pack/a",
            "app/node_modules/esbuild/bin",
            "my-target/release/a",
        ] {
            assert!(managed_link(Path::new(p)));
        }
        for p in [
            "photos/target/image.jpg",
            "one/.github/workflows/test",
            "archiv/note.txt",
        ] {
            assert!(!managed_link(Path::new(p)));
        }
    }
    #[test]
    fn package_filter_and_mutable_file_policy() {
        for file in [
            "solution/packages/Foo.1/lib/x.dll",
            ".nuget/packages/foo/1.0/net8.0/X.DLL",
            "share/Package.nupkg",
        ] {
            assert!(hardlinks::package_path(Path::new(file)));
            assert!(eligible(Path::new(file)));
        }
        for file in [
            "a.ini",
            "NuGet.Config",
            "test.sqlite",
            "bin/Debug/Foo.dll",
            "obj/net8/Foo.dll",
            "DirectorySize-Backup-aa/foo.dll",
        ] {
            assert!(!eligible(Path::new(file)));
        }
        assert!(!hardlinks::package_path(Path::new("otherpackages/Foo.dll")));
    }
}
