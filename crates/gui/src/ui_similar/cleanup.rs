//! Plan verified duplicate operations without ever targeting the last copy.
use super::*;
use dirsize_analysis::duplicates::{self, Action};
use dirsize_analysis::similar::{Group, Photo};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone)]
pub(super) struct Pair {
    pub source: PathBuf,
    pub target: PathBuf,
    pub bytes: u64,
}

#[derive(Default)]
pub(super) struct Plan {
    pub pairs: Vec<Pair>,
    pub bytes: u64,
    pub unavailable: usize,
}

#[derive(Clone, Copy, Default)]
struct Protection<'a> {
    managed: bool,
    archives: &'a [PathBuf],
    preferred: &'a [PathBuf],
}

impl Protection<'_> {
    fn rank(self, p: &Photo) -> usize {
        self.preferred
            .iter()
            .position(|dir| p.path.starts_with(dir))
            .unwrap_or(usize::MAX)
    }
    fn contains(self, p: &Photo) -> bool {
        self.archives.iter().any(|dir| p.path.starts_with(dir))
            || self.managed && dirsize_core::explain::managed_folder(&p.path).is_some()
    }
}

impl Plan {
    fn add_group(
        &mut self,
        group: &Group,
        folder: Option<&Path>,
        chosen: Option<NodeId>,
        action: Action,
        protect: Protection<'_>,
    ) {
        let inside = |p: &Photo| folder.is_none_or(|f| p.path.starts_with(f));
        let mut sources = HashMap::new();
        // Pinned originals take priority. For a trash plan keep protected
        // and preferred copies before considering location and allocation.
        for h in &group.photos {
            let p = &h.photo;
            if chosen.is_some_and(|id| id != p.id) {
                continue;
            }
            let device = if action == Action::Hardlink {
                if p.device.is_none() || protect.contains(p) {
                    continue;
                }
                p.device
            } else {
                None
            };
            let priority = (
                !protect.contains(p),
                protect.rank(p),
                inside(p),
                p.reclaimable_bytes,
            );
            let (rank, keep) = sources.entry(device).or_insert((priority, p));
            if priority < *rank {
                *rank = priority;
                *keep = p;
            }
        }
        for h in &group.photos {
            let p = &h.photo;
            if !inside(p) || protect.contains(p) {
                continue;
            }
            let key = if action == Action::Hardlink {
                p.device
            } else {
                None
            };
            let Some((_, keep)) = sources.get(&key) else {
                self.unavailable += 1;
                continue;
            };
            if p.path == keep.path {
                continue;
            }
            self.bytes += p.reclaimable_bytes;
            self.pairs.push(Pair {
                source: keep.path.clone(),
                target: p.path.clone(),
                bytes: p.reclaimable_bytes,
            });
        }
    }
}

pub(super) struct Folder {
    pub path: PathBuf,
    pub bytes: u64,
    pub copies: usize,
}

/// Accumulate each group's contribution once per ancestor. Folder totals overlap;
/// the root is the total, not the sum of rows.
fn folders(
    found: &Findings,
    root: &Path,
    protect: Protection<'_>,
    originals: &HashSet<PathBuf>,
) -> Vec<Folder> {
    let mut totals: BTreeMap<&Path, (usize, u64)> = BTreeMap::new();
    for g in &found.groups {
        let mut within: HashMap<&Path, (usize, u64)> = HashMap::new();
        for h in &g.photos {
            let p = &h.photo;
            if protect.contains(p) {
                continue;
            }
            for parent in p
                .path
                .ancestors()
                .skip(1)
                .take_while(|d| d.starts_with(root))
            {
                let v = within.entry(parent).or_default();
                v.0 += 1;
                v.1 += p.reclaimable_bytes;
            }
        }
        let keep_bytes = g
            .photos
            .iter()
            .map(|h| h.photo.reclaimable_bytes)
            .min()
            .unwrap_or(0);
        let pinned = g
            .photos
            .iter()
            .map(|h| &h.photo)
            .find(|p| originals.contains(&p.path))
            .or_else(|| {
                g.photos
                    .iter()
                    .map(|h| &h.photo)
                    .find(|p| protect.contains(p))
            })
            .or_else(|| {
                g.photos
                    .iter()
                    .map(|h| &h.photo)
                    .filter(|p| protect.rank(p) != usize::MAX)
                    .min_by_key(|p| (protect.rank(p), p.reclaimable_bytes))
            });
        for (dir, (mut count, mut bytes)) in within {
            if let Some(p) = pinned {
                if p.path.starts_with(dir) && !protect.contains(p) {
                    count -= 1;
                    bytes -= p.reclaimable_bytes;
                }
            } else if count == g.photos.len() {
                count -= 1;
                bytes -= keep_bytes;
            }
            if count > 0 {
                let v = totals.entry(dir).or_default();
                v.0 += count;
                v.1 += bytes;
            }
        }
    }
    let mut result: Vec<_> = totals
        .into_iter()
        .map(|(p, (copies, bytes))| Folder {
            path: p.to_owned(),
            bytes,
            copies,
        })
        .collect();
    result.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    result
}

pub(in crate::ui_similar) struct Review {
    pub plan: Plan,
    pub action: Action,
    pub label: String,
    expanded: Option<usize>,
    thumbs: Thumbs,
}

pub(crate) struct Batch {
    rx: mpsc::Receiver<Outcome>,
    pub progress: Arc<crate::ui_delete::Control>,
    pub action: Action,
    pub total: usize,
    pub scope: PathBuf,
    pub close_when_done: bool,
}

#[derive(Default)]
pub(super) struct Outcome {
    pub report: crate::ui_delete::Receipt,
    pub done: HashSet<PathBuf>,
    pub linked_sources: HashSet<PathBuf>,
    pub skipped: HashSet<PathBuf>,
    pub bytes: u64,
    pub errors: Vec<String>,
    pub cancelled: bool,
}

impl Batch {
    pub(super) fn start(review: Review, scope: PathBuf, ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(crate::ui_delete::Control::default());
        let worker = progress.clone();
        let total = review.plan.pairs.len();
        let action = review.action;
        let volume = scope.clone();
        std::thread::spawn(move || {
            let before = crate::ui_delete::free(&volume);
            let mut out = Outcome::default();
            out.report.planned = total;
            out.report.linked = action == Action::Hardlink;
            for pair in review.plan.pairs {
                if !worker.before(&pair.target) {
                    out.cancelled = true;
                    break;
                }
                if [&pair.source, &pair.target]
                    .iter()
                    .any(|p| !std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
                {
                    out.report.skipped += 1;
                    out.errors.push(format!(
                        "{} — missing or replaced / fehlt oder ersetzt",
                        pair.target.display()
                    ));
                    out.skipped.insert(pair.target);
                    worker.failed();
                    continue;
                }
                let mut interrupted = false;
                let result = platform::require_scan_access(&pair.source)
                    .and_then(|_| platform::require_destination_access(&pair.target))
                    .and_then(|_| {
                        duplicates::dedupe_observed(
                            &pair.source,
                            &pair.target,
                            review.action,
                            true,
                            || {
                                if worker.before(&pair.target) {
                                    Ok(())
                                } else {
                                    interrupted = true;
                                    Err(std::io::ErrorKind::Interrupted.into())
                                }
                            },
                        )
                        .map_err(|e| {
                            if e.kind() == std::io::ErrorKind::InvalidData {
                                out.report.skipped += 1;
                            }
                            e.to_string()
                        })
                    });
                if interrupted {
                    out.cancelled = true;
                    break;
                }
                match result {
                    Ok(()) => {
                        worker.removed();
                        out.bytes += pair.bytes;
                        if review.action == Action::Hardlink {
                            out.linked_sources.insert(pair.source);
                        }
                        out.done.insert(pair.target);
                    }
                    Err(e) => {
                        worker.failed();
                        out.errors.push(format!("{} — {e}", pair.target.display()));
                        out.skipped.insert(pair.target);
                    }
                }
            }
            out.report.delta = crate::ui_delete::delta(&volume, before);
            out.report.completed = out.done.len();
            out.report.failed = out.errors.len().saturating_sub(out.report.skipped);
            out.report.bytes = out.bytes;
            let _ = dirsize_core::cleanup::history::record(
                out.report.completed,
                out.report.bytes,
                out.report.delta,
            );
            let _ = tx.send(out);
            ctx.request_repaint();
        });
        Self {
            rx,
            progress,
            action,
            total,
            scope,
            close_when_done: false,
        }
    }

    pub(crate) fn single(
        source: PathBuf,
        target: PathBuf,
        bytes: u64,
        action: Action,
        scope: PathBuf,
        ctx: egui::Context,
    ) -> Self {
        Self::start(
            Review {
                expanded: None,
                plan: Plan {
                    pairs: vec![Pair {
                        source,
                        target,
                        bytes,
                    }],
                    bytes,
                    unavailable: 0,
                },
                action,
                label: String::new(),
                thumbs: Thumbs::default(),
            },
            scope,
            ctx,
        )
    }
    pub(super) fn poll(&self) -> Option<Outcome> {
        match self.rx.try_recv() {
            Ok(out) => Some(out),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Outcome {
                errors: vec!["Worker disconnected".into()],
                ..Outcome::default()
            }),
        }
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.progress.stop();
    }
}

pub(super) const ROW_HEIGHT: f32 = 46.0;

pub(super) fn index_row(
    ui: &mut egui::Ui,
    selected: bool,
    title: &str,
    detail: &str,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::click());
    let style = ui.style().interact_selectable(&response, selected);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0, style.weak_bg_fill);
    let text = painter.layout_no_wrap(
        title.to_owned(),
        egui::FontId::proportional(14.),
        style.text_color(),
    );
    let x = (rect.right() - 8. - text.size().x).min(rect.left() + 8.);
    painter.galley(egui::pos2(x, rect.top() + 5.), text, style.text_color());
    painter.text(
        rect.left_top() + Vec2::new(8., 25.),
        egui::Align2::LEFT_TOP,
        detail,
        egui::FontId::proportional(12.),
        ui.visuals().weak_text_color(),
    );
    response
}

pub(super) struct Selection {
    pub by_folder: bool,
    originals: HashSet<PathBuf>,
    pub dirty_folders: bool,
    pub folders: Vec<Folder>,
    folder: usize,
    query: String,
    matches: Vec<usize>,
    action: Action,
    draft: Option<Draft>,
    pub archives: Vec<PathBuf>,
    pub preferred: Vec<PathBuf>,
    thumbs: Thumbs,
    pub review: Option<Review>,
    pub outcome: Option<Outcome>,
    pub total_bytes: u64,
    pub protected: bool,
    group: Option<usize>,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            by_folder: true,
            originals: Default::default(),
            dirty_folders: false,
            folders: Vec::new(),
            folder: 0,
            query: String::new(),
            matches: Vec::new(),
            action: Action::Trash,
            draft: None,
            archives: Vec::new(),
            preferred: Vec::new(),
            thumbs: Thumbs::default(),
            review: None,
            outcome: None,
            total_bytes: 0,
            protected: true,
            group: None,
        }
    }
}
impl Selection {
    pub fn reset(&mut self, found: &Findings, scope: &Path, protect: bool) {
        let old = self.folders.get(self.folder).map(|f| f.path.clone());
        self.protected = protect;
        self.folders = folders(found, scope, self.protection(), &self.originals);
        self.dirty_folders = false;
        self.total_bytes = self
            .folders
            .iter()
            .find(|f| f.path == scope)
            .map_or(0, |f| f.bytes);
        self.folder = old
            .and_then(|p| self.folders.iter().position(|f| f.path == p))
            .or_else(|| self.folders.iter().position(|f| f.path == scope))
            .unwrap_or(0);
        self.filter();
        self.draft = None;
        self.review = None;
        self.group = None;
    }
    fn filter(&mut self) {
        let q = self.query.to_lowercase();
        self.matches = self
            .folders
            .iter()
            .enumerate()
            .filter(|(_, f)| q.is_empty() || f.path.to_string_lossy().to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();
        if !self.matches.contains(&self.folder) {
            self.folder = self.matches.first().copied().unwrap_or(usize::MAX);
            self.draft = None;
        }
    }
    fn protection(&self) -> Protection<'_> {
        Protection {
            managed: self.protected,
            archives: &self.archives,
            preferred: &self.preferred,
        }
    }

    pub fn locked(&self, photo: &Photo) -> bool {
        self.protection().contains(photo)
    }

    pub fn set_archive(&mut self, archive: Option<PathBuf>) {
        if let Some(path) = archive {
            if !self.archives.contains(&path) {
                self.archives.push(path);
            }
        } else {
            self.archives.clear();
        }
        self.dirty_folders = true;
        self.draft = None;
        self.review = None;
    }

    pub fn original(&self, g: &Group) -> Option<NodeId> {
        g.photos
            .iter()
            .find(|h| self.originals.contains(&h.photo.path))
            .or_else(|| g.photos.iter().find(|h| self.locked(&h.photo)))
            .or_else(|| {
                g.photos
                    .iter()
                    .filter(|h| self.protection().rank(&h.photo) != usize::MAX)
                    .min_by_key(|h| (self.protection().rank(&h.photo), h.photo.reclaimable_bytes))
            })
            .or_else(|| g.photos.first())
            .map(|h| h.photo.id)
    }
    pub fn reason(&self, photo: &Photo, lang: Lang) -> &'static str {
        if self.originals.contains(&photo.path) {
            lang.text("Manuelle Wahl", "Manually chosen")
        } else if self.locked(photo) {
            lang.text("Geschützter Ordner", "Protected folder")
        } else if self.protection().rank(photo) != usize::MAX {
            lang.text("Bevorzugter Ordner", "Preferred folder")
        } else {
            lang.text("Erster Pfad", "First path")
        }
    }

    pub fn choose_original(&mut self, group: &Group, photo: &Photo) {
        for h in &group.photos {
            self.originals.remove(&h.photo.path);
        }
        self.originals.insert(photo.path.clone());
        self.dirty_folders = true;
        self.draft = None;
    }
    pub fn show_folders(
        &mut self,
        ui: &mut egui::Ui,
        scope: &Path,
        fmt: &impl Fn(u64) -> String,
        lang: Lang,
    ) {
        if ui
            .add(
                TextEdit::singleline(&mut self.query)
                    .hint_text(lang.text("Ordner suchen", "Find folder")),
            )
            .changed()
        {
            self.filter();
        }
        ScrollArea::vertical()
            .id_salt("duplicate-folders")
            .show_rows(ui, ROW_HEIGHT, self.matches.len(), |ui, range| {
                for n in range {
                    let i = self.matches[n];
                    let f = &self.folders[i];
                    let p = f.path.strip_prefix(scope).unwrap_or(&f.path);
                    let name = if p.as_os_str().is_empty() {
                        lang.text("Gesamter Scan", "Entire scan").into()
                    } else {
                        p.to_string_lossy()
                    };
                    let detail = format!(
                        "{} · {} {}",
                        fmt(f.bytes),
                        f.copies,
                        if f.copies == 1 {
                            lang.text("Kopie", "copy")
                        } else {
                            lang.text("Kopien", "copies")
                        }
                    );
                    let response = index_row(ui, self.folder == i, name.as_ref(), &detail);
                    if response
                        .on_hover_text(f.path.display().to_string())
                        .clicked()
                        && self.folder != i
                    {
                        self.folder = i;
                        self.draft = None;
                    }
                }
            });
    }
    pub fn mode(&mut self, ui: &mut egui::Ui, lang: Lang) {
        ui.horizontal(|ui| {
            let old = self.by_folder;
            ui.selectable_value(
                &mut self.by_folder,
                true,
                lang.text("Nach Ordner", "By folder"),
            );
            ui.selectable_value(
                &mut self.by_folder,
                false,
                lang.text("Einzelvergleich", "Compare groups"),
            );
            if old != self.by_folder {
                self.draft = None;
            }
        });
    }
    pub fn group_bytes(&self, g: &Group) -> u64 {
        let mut plan = Plan::default();
        plan.add_group(g, None, self.original(g), self.action, self.protection());
        plan.bytes
    }

    pub fn clear_draft(&mut self) {
        self.review = None;
        self.draft = None;
    }

    pub fn summary(
        &mut self,
        ui: &mut egui::Ui,
        found: &Findings,
        group: usize,
        scope: &Path,
        basket: &basket::Basket,
        settings: &crate::settings::AppSettings,
    ) {
        let lang = settings.lang;
        let fmt = |b| format_size_locale(b, settings.size_unit_style, lang);
        let dir = if self.by_folder {
            let Some(folder) = self.folders.get(self.folder) else {
                ui.label(lang.text("Keine passenden Kopien.", "No matching copies."));
                return;
            };
            let path = &folder.path;
            let name = if path == scope {
                lang.text("Gesamter Scan", "Entire scan").into()
            } else {
                path.strip_prefix(scope).unwrap_or(path).to_string_lossy()
            };
            let lock = ui
                .horizontal_wrapped(|ui| {
                    ui.heading(name.as_ref())
                        .on_hover_text(path.display().to_string());
                    ui.weak(lang.text("inkl. Unterordner", "including subfolders"));
                    if path == scope {
                        return false;
                    }
                    if ui.add_enabled(!self.preferred.contains(path),egui::Button::new(lang.text("Bevorzugen","Prefer this folder")))
                        .on_hover_text(lang.text("Zur Prioritätenliste hinzufügen. Schutz und manuelle Wahl haben Vorrang.","Append to priorities. Protection and manual choices take precedence.")).clicked(){
                        self.preferred.push(path.clone());
                        self.dirty_folders=true;
                        self.draft=None;
                        self.review=None;
                    }
                    let overlap = basket
                        .entries()
                        .iter()
                        .any(|e| e.path.starts_with(path) || path.starts_with(&e.path));
                    ui.add_enabled(
                        !overlap,
                        egui::Button::new(lang.text("Ordner schützen", "Protect folder")),
                    )
                    .on_disabled_hover_text(lang.text(
                        "Zuerst die Einträge dieses Ordners aus dem Löschkorb nehmen.",
                        "Remove items in this folder from the basket first.",
                    ))
                    .on_hover_text(lang.text(
                        "In dieser Fotoanalyse alle Fotos hier und in Unterordnern behalten.",
                        "Keep all photos here and in subfolders during this comparison.",
                    ))
                    .clicked()
                })
                .inner;
            if lock {
                self.set_archive(Some(path.clone()));
                return;
            }
            Some(path.as_path())
        } else {
            None
        };
        if self.group != Some(group) {
            self.group = Some(group);
            self.draft = None;
        }
        let old = self.action;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut self.action,
                Action::Trash,
                lang.text("Papierkorb", "Trash"),
            );
            ui.selectable_value(
                &mut self.action,
                Action::Hardlink,
                lang.text("Hardlinks", "Hard links"),
            );
            ui.weak(if self.action == Action::Trash {
                lang.text(
                    "Speicher wird erst beim Leeren des Papierkorbs frei.",
                    "Space is freed when the trash is emptied.",
                )
            } else {
                lang.text(
                    "Pfade bleiben, Inhalt und Rechte werden geteilt. Kopien landen im Papierkorb.",
                    "Paths share contents and permissions. Old copies go to trash.",
                )
            });
        });
        if self.action != old {
            self.draft = None;
        }
        if self.draft.is_none() {
            let mut plan = Plan::default();
            let groups = if dir.is_some() {
                &found.groups[..]
            } else {
                &found.groups[group..=group]
            };
            for g in groups {
                let chosen = if dir.is_none() {
                    self.original(g)
                } else {
                    g.photos
                        .iter()
                        .find(|h| self.originals.contains(&h.photo.path))
                        .map(|h| h.photo.id)
                };
                plan.add_group(g, dir, chosen, self.action, self.protection());
            }
            self.thumbs = Thumbs::default();
            self.draft = Some(Draft::new(plan));
        }
        let draft = self.draft.as_mut().unwrap();
        if draft.plan.pairs.is_empty() {
            ui.label(if self.action == Action::Hardlink {
                lang.text("Keine geeigneten Kopien. Für Hardlinks wird ein ungeschütztes Original auf demselben Laufwerk benötigt.",
                    "No eligible copies. Hard links need an unprotected original on the same volume.")
            } else {
                lang.text("In dieser Gruppe bleiben alle Fotos erhalten.", "All photos in this group will be kept.")
            });
            return;
        }
        if draft.plan.unavailable > 0 {
            ui.label(format!(
                "{} {}",
                draft.plan.unavailable,
                lang.text("ohne passende Quelle", "without an eligible source")
            ));
        }
        let review = ui
            .horizontal_wrapped(|ui| {
                let all = draft.count == draft.plan.pairs.len();
                if ui
                    .button(if all {
                        lang.text("Auswahl aufheben", "Clear selection")
                    } else {
                        lang.text("Alle Kopien markieren", "Select all copies")
                    })
                    .clicked()
                {
                    draft.select_all(!all);
                }
                ui.strong(format!(
                    "{} / {} {}  ·  {} / {}",
                    draft.count,
                    draft.plan.pairs.len(),
                    lang.text("markiert", "selected"),
                    fmt(draft.bytes),
                    fmt(draft.plan.bytes)
                ));
                let clicked = ui
                    .add_enabled(
                        draft.count > 0,
                        egui::Button::new(lang.text("Auswahl prüfen …", "Review selection…")),
                    )
                    .clicked();
                if self.by_folder && ui.available_width() > 235. {
                    ui.weak(lang.text("Umschalt + Klick für Bereich", "Shift + click for a range"));
                }
                clicked
            })
            .inner;
        if review {
            self.review = Some(Review {
                expanded: (draft.count == 1).then_some(0),
                plan: draft.selected(),
                action: self.action,
                label: dir.map_or_else(
                    || format!("{} {}", lang.text("Gruppe", "Group"), group + 1),
                    |p| p.display().to_string(),
                ),
                thumbs: Thumbs::default(),
            });
            return;
        }
        if self.by_folder {
            ui.separator();
            let change = show_pairs(
                ui,
                &draft.plan.pairs,
                &mut self.thumbs,
                scope,
                lang,
                &fmt,
                Some(&draft.marked),
            );
            if let Some(i) = change {
                draft.click(i, ui.input(|input| input.modifiers.shift));
            }
        }
    }

    pub fn group_checkbox(&mut self, ui: &mut egui::Ui, path: &Path, lang: Lang) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        if let Some(i) = draft.plan.pairs.iter().position(|p| p.target == path) {
            let mut selected = draft.marked[i];
            if ui
                .checkbox(&mut selected, lang.text("Kopie markieren", "Select copy"))
                .changed()
            {
                draft.toggle(i);
            }
        }
    }
}

/// A selection belongs to exactly one scope, action and original assignment.
struct Draft {
    plan: Plan,
    marked: Vec<bool>,
    anchor: Option<usize>,
    count: usize,
    bytes: u64,
}
impl Draft {
    fn new(plan: Plan) -> Self {
        Self {
            marked: vec![false; plan.pairs.len()],
            anchor: None,
            plan,
            count: 0,
            bytes: 0,
        }
    }
    fn select_all(&mut self, yes: bool) {
        self.anchor = None;
        self.marked.fill(yes);
        self.count = if yes { self.marked.len() } else { 0 };
        self.bytes = if yes { self.plan.bytes } else { 0 };
    }
    fn click(&mut self, i: usize, extend: bool) {
        if let Some(start) = self.anchor.filter(|_| extend) {
            for j in start.min(i)..=start.max(i) {
                if self.marked[j] != self.marked[start] {
                    self.toggle(j);
                }
            }
        } else {
            self.toggle(i);
            self.anchor = Some(i);
        }
    }

    fn toggle(&mut self, i: usize) {
        self.marked[i] = !self.marked[i];
        if self.marked[i] {
            self.count += 1;
            self.bytes += self.plan.pairs[i].bytes;
        } else {
            self.count -= 1;
            self.bytes -= self.plan.pairs[i].bytes;
        }
    }
    fn selected(&self) -> Plan {
        let pairs = self
            .plan
            .pairs
            .iter()
            .zip(&self.marked)
            .filter(|(_, picked)| **picked)
            .map(|(p, _)| p.clone())
            .collect();
        Plan {
            pairs,
            bytes: self.bytes,
            unavailable: 0,
        }
    }
}

fn show_pairs(
    ui: &mut egui::Ui,
    pairs: &[Pair],
    thumbs: &mut Thumbs,
    scope: &Path,
    lang: Lang,
    fmt: &impl Fn(u64) -> String,
    picking: Option<&[bool]>,
) -> Option<usize> {
    let mut change = None;
    let pick = picking.is_some();
    let height = 68.;
    ScrollArea::vertical()
        .id_salt(("photo-pairs", pick))
        .show_rows(ui, height, pairs.len(), |ui, range| {
            thumbs.visible(ui, 0, range.clone(), |i| pairs[i].target.clone());
            for i in range {
                let p = &pairs[i];
                let (r, resp) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click());
                let painter = ui.painter_at(r);
                let selected = picking.is_some_and(|marked| marked[i]);
                let style = ui.style().interact_selectable(&resp, selected);
                painter.rect_filled(
                    r,
                    0,
                    if selected || resp.hovered() {
                        style.weak_bg_fill
                    } else {
                        ui.visuals().faint_bg_color
                    },
                );
                let mut x = r.left() + 8.;
                if resp.clicked() {
                    change = Some(i);
                }
                if pick {
                    let check = egui::Rect::from_center_size(
                        egui::pos2(x + 8., r.center().y),
                        Vec2::splat(16.),
                    );
                    painter.rect_stroke(
                        check,
                        0,
                        egui::Stroke::new(1., ui.visuals().text_color()),
                        egui::StrokeKind::Inside,
                    );
                    if selected {
                        painter.rect_filled(
                            check.shrink(3.),
                            0,
                            ui.visuals().selection.stroke.color,
                        );
                    }

                    x += 28.;
                }
                let image =
                    egui::Rect::from_min_size(egui::pos2(x, r.top() + 4.), Vec2::new(86., 60.));
                if let Some((tex, [w, h])) = thumbs.images.get(&i) {
                    let dims = Vec2::new(*w as f32, *h as f32);
                    let scale = (image.width() / dims.x).min(image.height() / dims.y);
                    egui::Image::new(tex).paint_at(
                        ui,
                        egui::Rect::from_center_size(image.center(), dims * scale),
                    );
                } else {
                    painter.text(
                        image.center(),
                        egui::Align2::CENTER_CENTER,
                        "–",
                        egui::FontId::proportional(14.),
                        ui.visuals().weak_text_color(),
                    );
                }
                x += 98.;
                let w = ((r.right() - x - 82.) / 2.).max(1.);
                for (file, label) in [
                    (&p.target, lang.text("Kopie", "Copy")),
                    (&p.source, lang.text("Bleibt", "Keep")),
                ] {
                    let area = egui::Rect::from_min_size(
                        egui::pos2(x, r.top()),
                        Vec2::new((w - 10.).max(1.), height),
                    );
                    let clipped = painter.with_clip_rect(area.intersect(painter.clip_rect()));
                    let dir = file.parent().unwrap_or(scope);
                    let rel = dir.strip_prefix(scope).unwrap_or(dir);
                    let folder = if rel.as_os_str().is_empty() {
                        scope.file_name().unwrap_or_default()
                    } else {
                        rel.as_os_str()
                    };
                    let mut title = format!("{}   ·   {}", label, folder.to_string_lossy());
                    if title.chars().count() as f32 * 7. > area.width() {
                        let other = if file == &p.source {
                            &p.target
                        } else {
                            &p.source
                        };
                        if let Some((part, _)) = path_parts(dir, other.parent().unwrap_or(scope))
                            .into_iter()
                            .find(|(_, d)| *d)
                        {
                            title = format!("{label} · …/{part}");
                        }
                    }
                    clipped.text(
                        area.left_top() + Vec2::new(0., 13.),
                        egui::Align2::LEFT_TOP,
                        title,
                        egui::FontId::proportional(13.),
                        ui.visuals().weak_text_color(),
                    );
                    clipped.text(
                        area.left_top() + Vec2::new(0., 35.),
                        egui::Align2::LEFT_TOP,
                        file.file_name().unwrap_or_default().to_string_lossy(),
                        egui::FontId::proportional(15.),
                        ui.visuals().text_color(),
                    );
                    x += w;
                }
                painter.text(
                    r.right_center() - Vec2::new(8., 0.),
                    egui::Align2::RIGHT_CENTER,
                    fmt(p.bytes),
                    egui::FontId::proportional(14.),
                    ui.visuals().text_color(),
                );
                resp.on_hover_text(format!(
                    "{}  {}\n{}  {}",
                    lang.text("Kopie", "Copy"),
                    p.target.display(),
                    lang.text("Bleibt", "Keep"),
                    p.source.display()
                ));
            }
        });
    change
}

impl Review {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        scope: &Path,
        lang: Lang,
        fmt: &impl Fn(u64) -> String,
    ) -> Option<bool> {
        ui.heading(&self.label);
        let count = self.plan.pairs.len();
        ui.heading(format!(
            "{} {} · ≈ {} {}",
            count,
            if count == 1 {
                lang.text("Kopie", "copy")
            } else {
                lang.text("Kopien", "copies")
            },
            fmt(self.plan.bytes),
            lang.text("nach Leeren des Papierkorbs", "after emptying the trash")
        ));
        let action = match self.action {
            Action::Trash => lang.text("In den Papierkorb verschieben", "Move to trash"),
            Action::Hardlink => lang.text("Durch Hardlinks ersetzen", "Replace with hard links"),
            Action::Clone => lang.text("Unabhängig klonen", "Clone independently"),
        };
        let explanation = if self.action == Action::Hardlink {
            lang.text("Die bisherigen Kopien kommen in den Papierkorb. Verknüpfte Namen teilen Inhalt und Rechte.",
                "Old copies go to trash. Linked names share file contents and permissions.")
        } else {
            lang.text("Nur die aufgeführten Kopien werden verschoben. Jede Datei wird erneut byteweise mit dem Original verglichen.",
            "Only the listed copies will move. Each is compared byte for byte with its original again.")
        };
        ui.label(explanation);
        let answer = ui
            .horizontal_wrapped(|ui| {
                if ui
                    .button(lang.text("Zurück zur Auswahl", "Back to selection"))
                    .clicked()
                {
                    Some(false)
                } else if ui.button(format!("{action} ({count})")).clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner;
        ui.separator();
        ui.weak(lang.text(
            "Zeile anklicken für vollständige Pfade",
            "Click a row to compare full paths",
        ));
        if let Some(p) = self.expanded.and_then(|i| self.plan.pairs.get(i)) {
            ScrollArea::vertical()
                .id_salt("full-photo-paths")
                .max_height(130.)
                .show(ui, |ui| {
                    for (title, file, other) in [
                        (lang.text("Kopie", "Copy"), &p.target, &p.source),
                        (lang.text("Bleibt", "Keep"), &p.source, &p.target),
                    ] {
                        ui.strong(title);
                        let mut line = egui::text::LayoutJob::default();
                        let font = egui::FontId::proportional(14.);
                        for (piece, different) in path_parts(file, other) {
                            line.append(
                                &piece,
                                0.,
                                egui::TextFormat {
                                    font_id: font.clone(),
                                    color: if different {
                                        ui.visuals().selection.stroke.color
                                    } else {
                                        ui.visuals().text_color()
                                    },
                                    ..Default::default()
                                },
                            );
                        }
                        ui.add(egui::Label::new(line).wrap().selectable(true));
                    }
                });
        }
        if let Some(i) = show_pairs(
            ui,
            &self.plan.pairs,
            &mut self.thumbs,
            scope,
            lang,
            fmt,
            None,
        ) {
            self.expanded = (self.expanded != Some(i)).then_some(i);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dirsize_analysis::similar::Hashed;

    fn group(paths: &[(&str, u64, u64)]) -> Group {
        Group {
            photos: paths
                .iter()
                .enumerate()
                .map(|(i, (path, device, bytes))| Hashed {
                    hash: 0,
                    photo: Photo {
                        path: path.into(),
                        id: NodeId(i as u32 + 1),
                        mtime: 0,
                        bytes: 1024,
                        reclaimable_bytes: *bytes,
                        device: Some(*device),
                    },
                })
                .collect(),
        }
    }

    #[test]
    fn folder_plan_keeps_external_original_and_only_one_internal_original() {
        let groups = vec![
            group(&[
                ("/scan/copies/a.png", 1, 4096),
                ("/scan/keep/a.png", 1, 2048),
                ("/scan/copies/sub/a.png", 1, 0),
            ]),
            group(&[
                ("/scan/copies/b.png", 1, 4096),
                ("/scan/copies/sub/b.png", 1, 8192),
            ]),
        ];
        let found = Findings {
            groups,
            ..Default::default()
        };
        let root = Path::new("/scan");
        for folder in folders(&found, root, Protection::default(), &HashSet::new()) {
            let mut plan = Plan::default();
            for g in &found.groups {
                plan.add_group(
                    g,
                    Some(&folder.path),
                    None,
                    Action::Trash,
                    Protection::default(),
                );
            }
            assert_eq!(
                (folder.bytes, folder.copies),
                (plan.bytes, plan.pairs.len())
            );
            assert!(plan.pairs.iter().all(|p| p.target.starts_with(&folder.path)
                && plan.pairs.iter().all(|q| q.target != p.source)));
            if folder.path == root.join("copies") {
                assert_eq!((plan.bytes, plan.pairs.len()), (12288, 3));
                assert_eq!(plan.pairs[0].source, root.join("keep/a.png"));
            }
        }
    }

    #[test]
    fn chosen_original_survives_switching_to_folder_cleanup() {
        let found = Findings {
            groups: vec![group(&[
                ("/scan/import/a", 1, 4096),
                ("/scan/import/b", 1, 8192),
                ("/scan/archive/c", 1, 4096),
            ])],
            ..Default::default()
        };
        let g = &found.groups[0];
        let folder = Path::new("/scan/import");
        let mut selection = Selection::default();
        selection.choose_original(g, &g.photos[1].photo);
        selection.reset(&found, Path::new("/scan"), false);
        let entry = selection.folders.iter().find(|f| f.path == folder).unwrap();
        assert_eq!((entry.copies, entry.bytes), (1, 4096));
        for action in [Action::Trash, Action::Hardlink] {
            let mut plan = Plan::default();
            plan.add_group(
                g,
                Some(folder),
                selection.original(g),
                action,
                Protection::default(),
            );
            assert_eq!(plan.bytes, entry.bytes);
            assert_eq!(plan.pairs[0].source, folder.join("b"));
            assert_eq!(plan.pairs[0].target, folder.join("a"));
        }
    }

    #[test]
    fn chosen_original_and_hardlink_volume_are_respected() {
        let g = group(&[
            ("/scan/c/a", 1, 100),
            ("/scan/k/a", 2, 100),
            ("/scan/k/b", 1, 100),
        ]);
        let mut p = Plan::default();
        p.add_group(
            &g,
            None,
            Some(NodeId(3)),
            Action::Hardlink,
            Protection::default(),
        );
        assert_eq!((p.pairs.len(), p.unavailable, p.bytes), (1, 1, 100));
        assert_eq!(p.pairs[0].source, Path::new("/scan/k/b"));
        let mut folder = Plan::default();
        folder.add_group(
            &g,
            Some(Path::new("/scan")),
            None,
            Action::Hardlink,
            Protection::default(),
        );
        assert_eq!(folder.pairs.len(), 1);
        assert_eq!(folder.pairs[0].source, Path::new("/scan/c/a"));
    }

    #[test]
    fn group_filter_keeps_real_group_ids_and_matches_non_reference_paths() {
        let found = Findings {
            groups: vec![
                group(&[("/p/a", 1, 100), ("/p/a2", 1, 100)]),
                group(&[("/p/b", 1, 100), ("/p/Archive/Copy", 1, 100)]),
            ],
            ..Default::default()
        };
        let mut current = 0;
        let mut filter = GroupFilter {
            query: "archive".to_owned(),
            ..Default::default()
        };
        filter.refresh(&found, &mut current);
        assert_eq!(filter.matches, vec![1]);
        assert_eq!(current, 1);
        filter.query = "nothing".to_owned();
        filter.refresh(&found, &mut current);
        assert!(filter.matches.is_empty());
    }

    #[test]
    fn shift_range_preserves_exceptions_outside_the_range_and_counts_each_item_once() {
        let g = group(&[
            ("/p/a", 1, 100),
            ("/p/b", 1, 200),
            ("/p/c", 1, 300),
            ("/p/d", 1, 400),
            ("/p/e", 1, 500),
        ]);
        let mut plan = Plan::default();
        plan.add_group(&g, None, None, Action::Trash, Protection::default());
        let mut d = Draft::new(plan);
        d.click(3, false);
        d.click(1, true);
        d.click(1, true);
        assert_eq!((d.count, d.bytes), (3, 1200));
        d.click(1, false);
        d.click(2, true);
        assert_eq!((d.count, d.bytes), (1, 500));
        d.select_all(false);
        d.click(0, true);
        assert_eq!((d.count, d.bytes), (1, 200));
    }

    #[test]
    fn ranked_folders_and_manual_original() {
        let g = group(&[("/p/a/1", 1, 100), ("/p/b/1", 1, 100), ("/p/c/1", 1, 100)]);
        let mut sel = Selection {
            preferred: vec!["/p/c".into(), "/p/b".into()],
            ..Default::default()
        };
        assert_eq!(sel.original(&g), Some(NodeId(3)));
        sel.preferred.swap(0, 1);
        assert_eq!(sel.original(&g), Some(NodeId(2)));
        let mut plan = Plan::default();
        plan.add_group(&g, None, None, Action::Trash, sel.protection());
        assert!(plan.pairs.iter().all(|p| p.source == Path::new("/p/b/1")));
        sel.choose_original(&g, &g.photos[0].photo);
        assert_eq!(sel.original(&g), Some(NodeId(1)));
    }

    #[test]
    fn multiple_archives_override_preference_and_manual_original_never_unlocks_them() {
        let g = group(&[
            ("/p/a/1", 1, 100),
            ("/p/a/2", 1, 100),
            ("/p/b/1", 1, 100),
            ("/p/c/1", 1, 100),
        ]);
        let mut sel = Selection {
            preferred: vec!["/p/c".into()],
            ..Default::default()
        };
        assert_eq!(sel.original(&g), Some(NodeId(4)));
        sel.set_archive(Some("/p/b".into()));
        sel.set_archive(Some("/p/a".into()));
        let mut plan = Plan::default();
        plan.add_group(&g, None, None, Action::Trash, sel.protection());
        assert_eq!(plan.pairs.len(), 1);
        assert_eq!(plan.pairs[0].target, Path::new("/p/c/1"));
        sel.choose_original(&g, &g.photos[3].photo);
        assert_eq!(sel.group_bytes(&g), 0);
    }

    #[test]
    fn protected_archive_and_descendants_are_never_targets() {
        let g = group(&[
            ("/photos/backup/a", 1, 200),
            ("/photos/backup/old/a", 1, 200),
            ("/photos/import/a", 1, 200),
            ("/photos/import/b", 1, 200),
        ]);
        let protected = Protection {
            archives: &["/photos/backup".into()],
            preferred: &[],
            managed: false,
        };
        for action in [Action::Trash, Action::Hardlink] {
            let mut plan = Plan::default();
            plan.add_group(&g, Some(Path::new("/photos")), None, action, protected);
            assert!(plan
                .pairs
                .iter()
                .all(|p| p.target.starts_with("/photos/import")));
            if action == Action::Trash {
                assert_eq!(plan.bytes, 400);
                assert!(plan
                    .pairs
                    .iter()
                    .all(|p| p.source.starts_with("/photos/backup")));
            } else {
                assert_eq!(plan.bytes, 200);
                assert!(plan.pairs[0].source.starts_with("/photos/import"));
            }
        }
        let found = Findings {
            groups: vec![g],
            ..Default::default()
        };
        let rows = folders(&found, Path::new("/photos"), protected, &HashSet::new());
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.copies == 2 && row.bytes == 400));
    }

    #[test]
    fn bulk_selection_only_reviews_checked_rows_and_clears_on_scope_change() {
        let g = group(&[("/p/a", 1, 100), ("/p/b", 1, 200), ("/p/c", 1, 300)]);
        let mut plan = Plan::default();
        plan.add_group(&g, None, None, Action::Trash, Protection::default());
        let mut draft = Draft::new(plan);
        assert!(draft.selected().pairs.is_empty());
        draft.select_all(true);
        draft.toggle(0);
        let checked = draft.selected();
        assert_eq!((checked.pairs.len(), checked.bytes), (1, 300));
        assert_eq!(checked.pairs[0].target, Path::new("/p/c"));
        draft.select_all(false);
        assert_eq!((draft.count, draft.bytes), (0, 0));
        assert_eq!(checked.pairs.len(), 1);
        let mut sel = Selection {
            draft: Some(draft),
            ..Selection::default()
        };
        sel.set_archive(Some("/p".into()));
        assert!(sel.draft.is_none());
    }

    #[test]
    fn visual_selection_is_explicit_and_never_queues_the_last_photo() {
        let g = group(&[
            ("/p/A/a.jpg", 1, 100),
            ("/p/B/b.jpg", 1, 100),
            ("/p/C/c.jpg", 1, 100),
        ]);
        let mut basket = basket::Basket::default();
        let mut selection = Selection::default();
        selection.set_archive(Some("/p/A".into()));
        assert!(!toggle_visual(&g, 0, &selection, &mut basket));
        assert!(toggle_visual(&g, 1, &selection, &mut basket));
        assert_eq!(basket.len(), 1);
        selection.set_archive(None);
        basket.add(basket::BasketEntry::new("/p/C".into(), 100, true));
        assert!(!toggle_visual(&g, 0, &selection, &mut basket));
        assert!(!toggle_visual(&g, 2, &selection, &mut basket));
        assert!(toggle_visual(&g, 1, &selection, &mut basket));
        assert!(toggle_visual(&g, 0, &selection, &mut basket));
    }
}

fn path_parts(file: &Path, other: &Path) -> Vec<(String, bool)> {
    let mut parts = Vec::new();
    let mut rest = file.as_os_str();
    let mut against = other.components();
    for component in file.components() {
        // Windows components normalize the root separator even for forward-slash input.
        let token = if component == std::path::Component::RootDir
            && rest.to_string_lossy().starts_with('/')
        {
            std::ffi::OsStr::new("/")
        } else {
            component.as_os_str()
        };
        let text = token.to_string_lossy();
        let remaining = rest.to_string_lossy();
        let Some(at) = remaining.find(text.as_ref()) else {
            return vec![(file.display().to_string(), true)];
        };
        parts.push((remaining[..at].into(), false));
        parts.push((text.to_string(), Some(component) != against.next()));
        let len = at + text.len();
        let Some(next) = rest.to_str().and_then(|r| r.get(len..)) else {
            return vec![(file.display().to_string(), true)];
        };
        rest = std::ffi::OsStr::new(next);
    }
    parts.push((rest.to_string_lossy().into(), false));
    parts
}
#[cfg(test)]
mod path_tests {
    use super::*;
    #[test]
    fn paths_keep_unicode_components_and_highlight_distinct_ancestors() {
        for (src, dst) in [
            ("/Archiv/alt/ä/gleich.jpg", "/Archiv/neu/ä/gleich.jpg"),
            ("D:/Bilder/Foto.jpg", "C:/Bilder/Foto.jpg"),
        ] {
            let parts = path_parts(Path::new(src), Path::new(dst));
            assert_eq!(parts.iter().map(|p| p.0.as_str()).collect::<String>(), src);
            assert!(parts
                .iter()
                .any(|(s, d)| *d && (s == "alt" || s.starts_with('D'))));
        }
    }
}
