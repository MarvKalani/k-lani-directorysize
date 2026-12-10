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

fn protected(p: &Photo, protect: bool) -> bool {
    protect && dirsize_core::explain::managed_folder(&p.path).is_some()
}

impl Plan {
    pub fn add_group(
        &mut self,
        group: &Group,
        folder: Option<&Path>,
        chosen: Option<NodeId>,
        action: Action,
        protect: bool,
    ) {
        let inside = |p: &Photo| folder.is_none_or(|f| p.path.starts_with(f));
        let mut sources = HashMap::new();
        // Prefer a file outside the selected folder, then a protected file, then
        // the deterministic first file. An explicit group original always wins.
        for h in &group.photos {
            let p = &h.photo;
            if chosen.is_some_and(|id| id != p.id) {
                continue;
            }
            let device = if action == Action::Hardlink {
                if p.device.is_none() || protected(p, protect) {
                    continue;
                }
                p.device
            } else {
                None
            };
            let priority = (inside(p), !protected(p, protect), p.reclaimable_bytes);
            let (rank, keep) = sources.entry(device).or_insert((priority, p));
            if priority < *rank {
                *rank = priority;
                *keep = p;
            }
        }
        for h in &group.photos {
            let p = &h.photo;
            if !inside(p) || protected(p, protect) {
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
pub(super) fn folders(
    found: &Findings,
    root: &Path,
    protect: bool,
    originals: &HashSet<PathBuf>,
) -> Vec<Folder> {
    let mut totals: BTreeMap<&Path, (usize, u64)> = BTreeMap::new();
    for g in &found.groups {
        let mut within: HashMap<&Path, (usize, u64)> = HashMap::new();
        for h in &g.photos {
            let p = &h.photo;
            if protected(p, protect) {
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
            .find(|p| originals.contains(&p.path));
        for (dir, (mut count, mut bytes)) in within {
            if let Some(p) = pinned {
                if p.path.starts_with(dir) && !protected(p, protect) {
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
        std::thread::spawn(move || {
            let mut out = Outcome::default();
            for pair in review.plan.pairs {
                if !worker.before(&pair.target) {
                    out.cancelled = true;
                    break;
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
                        .map_err(|e| e.to_string())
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

pub(super) struct Selection {
    pub by_folder: bool,
    originals: HashSet<PathBuf>,
    pub dirty_folders: bool,
    pub folders: Vec<Folder>,
    folder: usize,
    query: String,
    matches: Vec<usize>,
    action: Action,
    plan: Option<Plan>,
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
            plan: None,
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
        self.folders = folders(found, scope, protect, &self.originals);
        self.dirty_folders = false;
        self.total_bytes = self
            .folders
            .iter()
            .find(|f| f.path == scope)
            .map_or(0, |f| f.bytes);
        self.folder = old
            .and_then(|p| self.folders.iter().position(|f| f.path == p))
            .or_else(|| self.folders.iter().position(|f| f.path != scope))
            .unwrap_or(0);
        self.filter();
        self.plan = None;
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
            self.plan = None;
        }
    }
    pub fn original(&self, g: &Group) -> Option<NodeId> {
        g.photos
            .iter()
            .find(|h| self.originals.contains(&h.photo.path))
            .map(|h| h.photo.id)
    }
    pub fn choose_original(&mut self, group: &Group, photo: &Photo) {
        for h in &group.photos {
            self.originals.remove(&h.photo.path);
        }
        self.originals.insert(photo.path.clone());
        self.dirty_folders = true;
        self.plan = None;
    }
    pub fn show_folders(
        &mut self,
        ui: &mut egui::Ui,
        scope: &Path,
        fmt: &impl Fn(u64) -> String,
        lang: Lang,
    ) {
        ui.heading(lang.text("Ordner aufräumen", "Clean up a folder"));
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
            .show_rows(ui, 48., self.matches.len(), |ui, range| {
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
                        lang.text("Kopien", "copies")
                    );
                    let (rect, response) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 48.), Sense::click());
                    let style = ui.style().interact_selectable(&response, self.folder == i);
                    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                    painter.rect_filled(rect, 0, style.weak_bg_fill);
                    let font = egui::FontId::proportional(14.);
                    let title = painter.layout_no_wrap(name.into_owned(), font, style.text_color());
                    // Preserve the distinguishing end of a long path.
                    let x = (rect.right() - 8. - title.size().x).min(rect.left() + 8.);
                    painter.galley(egui::pos2(x, rect.top() + 5.), title, style.text_color());
                    painter.text(
                        rect.left_top() + Vec2::new(8., 25.),
                        egui::Align2::LEFT_TOP,
                        detail,
                        egui::FontId::proportional(12.),
                        ui.visuals().weak_text_color(),
                    );
                    if response
                        .on_hover_text(f.path.display().to_string())
                        .clicked()
                    {
                        self.folder = i;
                        self.plan = None;
                    }
                }
            });
    }
    pub fn mode(&mut self, ui: &mut egui::Ui, lang: Lang) {
        ui.horizontal(|ui| {
            let old = self.by_folder;
            ui.selectable_value(&mut self.by_folder, true, lang.text("Ordner", "Folders"));
            ui.selectable_value(&mut self.by_folder, false, lang.text("Gruppen", "Groups"));
            if old != self.by_folder {
                self.plan = None;
            }
        });
    }
    pub fn summary(
        &mut self,
        ui: &mut egui::Ui,
        found: &Findings,
        group: usize,
        protect: bool,
        lang: Lang,
        fmt: &impl Fn(u64) -> String,
    ) {
        let dir = if self.by_folder {
            let Some(folder) = self.folders.get(self.folder) else {
                ui.label(lang.text("Kein passender Ordner.", "No matching folder."));
                return;
            };
            ui.heading(folder.path.display().to_string());
            ui.label(lang.text("Inklusive Unterordnern. Einzelstücke und gewählte Originale bleiben. Sonst wird ein Original außerhalb bevorzugt.",
                "Includes subfolders. Unique photos and chosen originals stay. Otherwise, an original outside this folder is preferred."));
            Some(folder.path.as_path())
        } else {
            None
        };
        if self.group != Some(group) {
            self.group = Some(group);
            self.plan = None;
        }
        let old = self.action;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut self.action,
                Action::Trash,
                lang.text("Kopien in den Papierkorb", "Trash copies"),
            );
            ui.selectable_value(
                &mut self.action,
                Action::Hardlink,
                lang.text("Pfade als Hardlinks behalten", "Keep paths as hard links"),
            );
        });
        if self.action != old {
            self.plan = None;
        }
        let originals = &self.originals;
        let plan = self.plan.get_or_insert_with(|| {
            let mut p = Plan::default();
            let groups = if dir.is_some() {
                found.groups.as_slice()
            } else {
                &found.groups[group..=group]
            };
            for g in groups {
                let chosen = g
                    .photos
                    .iter()
                    .find(|h| originals.contains(&h.photo.path))
                    .or_else(|| {
                        if dir.is_none() {
                            g.photos.first()
                        } else {
                            None
                        }
                    })
                    .map(|h| h.photo.id);
                p.add_group(g, dir, chosen, self.action, protect);
            }
            p
        });
        ui.horizontal_wrapped(|ui| {
            ui.heading(format!(
                "≈ {} {}",
                fmt(plan.bytes),
                lang.text("freigebbar", "reclaimable")
            ));
            ui.label(format!(
                "{} {}",
                plan.pairs.len(),
                lang.text("Kopien", "copies")
            ));
        });
        ui.label(lang.text(
            "Geschätzter Platzgewinn nach Leeren des Papierkorbs.",
            "Estimated space recovered after emptying the trash.",
        ));
        if self.action == Action::Hardlink {
            ui.label(lang.text(
                "Pro Laufwerk bleibt ein Original. Verknüpfte Namen teilen Inhalt und Dateirechte.",
                "One original per volume. Linked names share file contents and permissions.",
            ));
        }
        if plan.pairs.is_empty() && self.action == Action::Hardlink {
            ui.label(lang.text(
                "Keine Kopie mit einer nutzbaren Hardlink-Quelle auf demselben Laufwerk.",
                "No copy has an eligible hard-link source on the same volume.",
            ));
        }
        if plan.unavailable > 0 {
            ui.label(format!(
                "{} {}",
                plan.unavailable,
                lang.text("ohne passende Quelle", "without an eligible source")
            ));
        }
        if ui
            .add_enabled(
                !plan.pairs.is_empty(),
                egui::Button::new(lang.text("Auswahl prüfen …", "Review selection…")),
            )
            .clicked()
        {
            self.review = Some(Review {
                plan: self.plan.take().unwrap(),
                action: self.action,
                label: dir.map_or_else(
                    || format!("{} {}", lang.text("Gruppe", "Group"), group + 1),
                    |p| p.display().to_string(),
                ),
            });
            return;
        }
        if self.by_folder {
            ui.separator();
            show_pairs(ui, &plan.pairs, lang, fmt);
        }
    }
}

fn show_pairs(ui: &mut egui::Ui, pairs: &[Pair], lang: Lang, fmt: &impl Fn(u64) -> String) {
    ScrollArea::vertical().id_salt("duplicate-plan").show_rows(
        ui,
        46.,
        pairs.len(),
        |ui, range| {
            for i in range {
                let p = &pairs[i];
                let src = format!("{}  {}", lang.text("Bleibt", "Keep"), p.source.display());
                let dst = format!("{}  ·  {}", fmt(p.bytes), p.target.display());
                ui.add(egui::Label::new(RichText::new(&dst).strong()).truncate())
                    .on_hover_text(&dst);
                ui.add(egui::Label::new(&src).truncate())
                    .on_hover_text(&src);
            }
        },
    );
}

impl Review {
    pub fn show(
        &self,
        ui: &mut egui::Ui,
        lang: Lang,
        fmt: &impl Fn(u64) -> String,
    ) -> Option<bool> {
        ui.heading(&self.label);
        ui.heading(format!(
            "{} {} · ≈ {} {}",
            self.plan.pairs.len(),
            lang.text("Kopien", "copies"),
            fmt(self.plan.bytes),
            lang.text("nach Leeren des Papierkorbs", "after emptying the trash")
        ));
        let action = match self.action {
            Action::Trash => lang.text(
                "Kopien in den Papierkorb verschieben",
                "Move copies to trash",
            ),
            Action::Hardlink => lang.text(
                "Kopien durch Hardlinks ersetzen",
                "Replace copies with hard links",
            ),
        };
        ui.label(if self.action==Action::Hardlink{lang.text("Die bisherigen Kopien kommen in den Papierkorb. Beide Pfade greifen danach auf dieselbe Datei zu. Änderungen am Inhalt und an den Rechten betreffen beide Namen.","Previous copies go to trash. Both paths will point to the same file. Edits and permission changes affect both names.")}
            else{lang.text("Die aufgeführten Originale bleiben erhalten. Jede Kopie wird vor dem Verschieben erneut byteweise geprüft.","The listed originals stay in place. Each copy is compared byte for byte again before it is moved.")});
        let answer = ui
            .horizontal(|ui| {
                if ui
                    .button(lang.text("Zurück zur Auswahl", "Back to selection"))
                    .clicked()
                {
                    Some(false)
                } else if ui.button(action).clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner;
        ui.separator();
        show_pairs(ui, &self.plan.pairs, lang, fmt);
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
        for folder in folders(&found, root, false, &HashSet::new()) {
            let mut plan = Plan::default();
            for g in &found.groups {
                plan.add_group(g, Some(&folder.path), None, Action::Trash, false);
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
            plan.add_group(g, Some(folder), selection.original(g), action, false);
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
        p.add_group(&g, None, Some(NodeId(3)), Action::Hardlink, false);
        assert_eq!((p.pairs.len(), p.unavailable, p.bytes), (1, 1, 100));
        assert_eq!(p.pairs[0].source, Path::new("/scan/k/b"));
        let mut folder = Plan::default();
        folder.add_group(&g, Some(Path::new("/scan")), None, Action::Hardlink, false);
        assert_eq!(folder.pairs.len(), 1);
        assert_eq!(folder.pairs[0].source, Path::new("/scan/c/a"));
    }
}
