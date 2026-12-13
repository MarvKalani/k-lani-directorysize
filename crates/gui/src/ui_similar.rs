//! Photo analysis workspace for byte-identical copies and visually similar photos.
//! Fingerprints come from `dirsize_analysis::similar`; this file decodes the pictures with the
//! existing image library. Visual matches can be collected in the basket; byte-identical copies
//! can be reviewed and moved to trash or replaced with hardlinks.

mod cleanup;
mod compare;
mod merge;
use super::*;
pub(super) use cleanup::Batch;
use cleanup::{Outcome, Selection};
use dirsize_analysis::duplicates::Progress;
use dirsize_analysis::similar::{self, Findings, Gray};
use std::path::Path;
use std::sync::{mpsc, Arc};

/// Pictures above this size are not decoded (panoramas, scans).
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;

pub(super) struct Similar {
    scope: Option<PathBuf>,
    exact: bool,
    minimum: u32,
    open: bool,
    search: Option<SimilarSearch>,
    hashes: Option<Arc<Vec<similar::Hashed>>>,
    found: Option<Findings>,
    group: usize,
    filter: GroupFilter,
    tools: compare::Tools,
    thumbs: Thumbs,
    cleanup: Selection,
    icon: Option<egui::TextureHandle>,
}

impl Default for Similar {
    fn default() -> Self {
        Self {
            scope: None,
            exact: true,
            minimum: 100,
            open: false,
            search: None,
            hashes: None,
            found: None,
            group: 0,
            filter: GroupFilter::default(),
            tools: Default::default(),
            thumbs: Default::default(),
            cleanup: Default::default(),
            icon: None,
        }
    }
}

#[derive(Default)]
struct GroupFilter {
    query: String,
    matches: Vec<usize>,
}
impl GroupFilter {
    fn refresh(&mut self, found: &Findings, current: &mut usize) {
        let q = self.query.to_lowercase();
        self.matches = found
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                q.is_empty()
                    || g.photos
                        .iter()
                        .any(|h| h.photo.path.to_string_lossy().to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        if !self.matches.contains(current) {
            *current = self.matches.first().copied().unwrap_or(0);
        }
    }
}

type SearchResult = (Findings, Option<Arc<Vec<similar::Hashed>>>, Vec<u64>);
struct SimilarSearch {
    progress: Arc<Progress>,
    count: usize,
    rx: mpsc::Receiver<Option<SearchResult>>,
}

impl Drop for SimilarSearch {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

type Preview = (egui::ColorImage, [u32; 2]);

#[derive(Default)]
struct Thumbs {
    group: Option<usize>,
    visible: std::ops::Range<usize>,
    images: std::collections::HashMap<usize, (egui::TextureHandle, [u32; 2])>,
    rx: Option<mpsc::Receiver<(usize, Option<Preview>)>>,
    cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        if let Some(token) = &self.cancel {
            token.store(true, Ordering::Relaxed);
        }
    }
}
impl Thumbs {
    fn visible(
        &mut self,
        ui: &egui::Ui,
        group: usize,
        range: std::ops::Range<usize>,
        path_at: impl Fn(usize) -> PathBuf,
    ) {
        if self.group != Some(group) {
            *self = Self::default();
            self.group = Some(group);
        }
        if self.visible != range {
            self.images.retain(|i, _| range.contains(i));
            self.visible = range.clone();
            if let Some(old) = self.cancel.take() {
                old.store(true, Ordering::Relaxed);
            }
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            self.cancel = Some(cancel.clone());
            let paths: Vec<_> = range
                .filter(|i| !self.images.contains_key(i))
                .map(|i| (i, path_at(i)))
                .collect();
            let (tx, rx) = mpsc::sync_channel(2);
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                for (i, p) in paths {
                    static DECODE: std::sync::Mutex<()> = std::sync::Mutex::new(());
                    let image = {
                        let _guard = DECODE.lock().unwrap_or_else(|e| e.into_inner());
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        preview(&p, group == usize::MAX)
                    };
                    if tx.send((i, image)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
            self.rx = Some(rx);
        }
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok((i, Some((img, size)))) => {
                        self.images.insert(
                            i,
                            (
                                ui.ctx().load_texture(
                                    format!("photo-{group}-{i}"),
                                    img,
                                    egui::TextureOptions::LINEAR,
                                ),
                                size,
                            ),
                        );
                    }
                    Ok((_, None)) => {}
                    Err(mpsc::TryRecvError::Empty) => {
                        ui.ctx().request_repaint_after(Duration::from_millis(80));
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.rx = None;
                        break;
                    }
                }
            }
        }
    }
}

fn is_jpeg(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

/// Full decode with the camera's rotation applied.
fn decode_full(path: &Path) -> Option<image::DynamicImage> {
    use image::ImageDecoder;
    if std::fs::metadata(path).ok()?.len() > MAX_DECODE_BYTES {
        return None;
    }
    let mut decoder = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = decoder.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Some(img)
}

/// Gray values for the fingerprint: the EXIF preview of a JPEG when there is one (much faster),
/// otherwise the whole picture reduced to 128 pixels.
fn decode_gray(path: &Path) -> Option<Gray> {
    let small = is_jpeg(path)
        .then(|| similar::exif_thumbnail(path))
        .flatten()
        .and_then(|t| image::load_from_memory_with_format(&t, image::ImageFormat::Jpeg).ok())
        .filter(|img| img.width() >= 64 && img.height() >= 48);
    let img = match small {
        Some(img) => img,
        None => decode_full(path)?.thumbnail(128, 128),
    };
    let luma = img.to_luma8();
    Some(Gray {
        width: luma.width(),
        height: luma.height(),
        luma: luma.into_raw(),
    })
}

fn preview(path: &Path, large: bool) -> Option<Preview> {
    let img = decode_full(path)?;
    let size = [img.width(), img.height()];
    let rgba = if large {
        img.thumbnail(2048, 2048)
    } else {
        img.thumbnail(640, 480)
    }
    .to_rgba8();
    Some((
        egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            rgba.as_raw(),
        ),
        size,
    ))
}

impl Similar {
    pub fn is_open(&self) -> bool {
        self.open
    }
    fn icon(&mut self, ui: &mut egui::Ui, side: f32) {
        let handle = self.icon.get_or_insert_with(|| {
            let icon = theme::build_window_icon();
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            ui.ctx()
                .load_texture("photo-app-icon", image, egui::TextureOptions::LINEAR)
        });
        ui.add(egui::Image::new(&*handle).fit_to_exact_size(Vec2::splat(side)));
    }
    fn start(&mut self, store: &dirsize_core::TreeStore, root: NodeId, ctx: &egui::Context) {
        let hashes = self.hashes.clone().filter(|_| !self.exact);
        let photos = if hashes.is_none() {
            similar::comparison_candidates(store, root, self.exact)
        } else {
            Vec::new()
        };
        let max_distance = similar::max_distance(self.minimum);
        let exact = self.exact;
        let progress = Arc::new(Progress::default());
        let worker = progress.clone();
        let count = photos.len();
        let skipped = self.found.as_ref().map_or(0, |f| f.skipped);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = if exact {
                similar::exact(photos, &worker).ok().map(|f| (f, None))
            } else {
                let (hashes, skipped) = if let Some(h) = hashes {
                    (h, skipped)
                } else {
                    let (h, s) = similar::hash_all(photos, &decode_gray, &worker);
                    (Arc::new(h), s)
                };
                if worker.cancel.load(Ordering::Relaxed) {
                    None
                } else {
                    let groups = similar::group((*hashes).clone(), max_distance);
                    Some((
                        Findings {
                            groups,
                            checked: hashes.len(),
                            skipped,
                        },
                        Some(hashes),
                    ))
                }
            };
            let result = result.map(|(found, hashes)| {
                let keys = found.groups.iter().map(compare::signature).collect();
                (found, hashes, keys)
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.tools.interrupted = false;
        self.tools.zoom = None;
        self.tools.difference = None;
        self.search = Some(SimilarSearch {
            progress,
            count,
            rx,
        });
        self.found = None;
        self.thumbs = Default::default();
        self.group = 0;
    }
}

impl DirectorySizeApp {
    pub(super) fn open_photo_comparison(&mut self, ctx: &egui::Context) {
        self.ensure_valid_nav_dir();
        let Some(store) = self.vm.store() else { return };
        let scope = store.full_path(self.nav_dir);
        let sim = &mut self.analysis.similar;
        if sim.scope.as_ref() != Some(&scope) {
            *sim = Similar {
                scope: Some(scope),
                exact: sim.exact,
                minimum: sim.minimum,
                ..Default::default()
            };
        }
        sim.open = true;
        if sim.search.is_none() {
            sim.hashes = None;
            sim.start(store, self.nav_dir, ctx);
        }
    }

    pub(super) fn poll_photo_batch(&mut self, ctx: &egui::Context) {
        let Some(batch) = &mut self.photo_batch else {
            return;
        };
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            batch.close_when_done = true;
            batch.progress.stop();
        }
        let Some(out) = batch.poll() else {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        };
        let scope = batch.scope.clone();
        if batch.close_when_done {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.photo_batch = None;
        self.basket.retain(|entry| !out.done.contains(&entry.path));
        self.log_dirty = true;
        if !out.done.is_empty() || !out.skipped.is_empty() {
            self.analysis.clear_duplicate_results();
            self.analysis.links = Default::default();
        }
        if !self.analysis.similar.open {
            let msg = out.errors.first().cloned().unwrap_or_else(|| {
                format!(
                    "{} {}",
                    out.done.len(),
                    self.settings.lang.text("bearbeitet", "processed")
                )
            });
            let msg = if out.cancelled {
                format!("{msg} · {}", self.settings.lang.text("gestoppt", "stopped"))
            } else {
                msg
            };
            self.status_toast = Some((msg, !out.errors.is_empty()));
        }
        self.basket_sync_key = None;
        let sim = &mut self.analysis.similar;
        if let Some(found) = &mut sim.found {
            for group in &mut found.groups {
                for h in &mut group.photos {
                    if out.linked_sources.contains(&h.photo.path) {
                        h.photo.reclaimable_bytes = 0;
                    }
                }
                group.photos.retain(|h| {
                    !out.done.contains(&h.photo.path) && !out.skipped.contains(&h.photo.path)
                });
            }
            found.groups.retain(|g| g.photos.len() > 1);
            if let Some(root) = sim.scope.as_deref() {
                sim.cleanup
                    .reset(found, root, self.settings.hide_managed_cleanup);
            }
            sim.tools.keys = found.groups.iter().map(compare::signature).collect();
            sim.filter.refresh(found, &mut sim.group);
            sim.thumbs = Default::default();
        }
        let refresh = !out.done.is_empty() || !out.errors.is_empty();
        sim.cleanup.outcome = Some(out);
        if refresh {
            if let Some(id) = self
                .vm
                .store()
                .and_then(|store| store.find_node_by_path(&scope))
            {
                let opts = self.scan_options();
                let _ = self.vm.start_refresh_subtree_async(id, opts);
            }
            self.lists_cache = ListsCache::default();
        }
    }

    /// The comparison is a full-size page of the main viewport. Shortcuts and drop
    /// targets of the underlying directory view are inactive while it is open.
    pub(super) fn photo_workspace(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.analysis.similar.open {
            return false;
        }
        let lang = self.settings.lang;
        let sim = &mut self.analysis.similar;
        let unit = self.settings.size_unit_style;
        egui::Panel::top("photo-heading").show(ui, |ui| {
            ui.horizontal(|ui| {
                sim.icon(ui, 28.);
                ui.heading(lang.text("Fotoanalyse", "Photo analysis"));
                if sim.exact && sim.found.is_some() && sim.cleanup.review.is_none() {
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "≈ {} · {}",
                            format_size_locale(sim.cleanup.total_bytes, unit, lang),
                            lang.text("insgesamt freigebbar", "reclaimable in total")
                        ))
                        .strong()
                        .size(19.0),
                    );
                }
                if sim.cleanup.review.is_none()
                    && ui.button(lang.text("← Zurück", "← Back")).clicked()
                {
                    sim.open = false;
                    sim.cleanup.clear_draft();
                }
                if let Some(scope) = &sim.scope {
                    let path = scope.to_string_lossy();
                    ui.add(egui::Label::new(path.as_ref()).truncate())
                        .on_hover_text(path.as_ref());
                }
            });
        });
        if let Some(out) = &sim.cleanup.outcome {
            let unit = self.settings.size_unit_style;
            let dismiss = egui::Panel::top("photo-outcome")
                .show(ui, |ui| {
                    out.report.line(ui, lang, unit);
                    if out.cancelled {
                        ui.strong(lang.text("Gestoppt", "Stopped"));
                    }
                    if !out.errors.is_empty() {
                        ui.collapsing(
                            format!("{} {}", out.errors.len(), lang.text("Hinweise", "details")),
                            |ui| {
                                ScrollArea::vertical().max_height(90.).show_rows(
                                    ui,
                                    20.,
                                    out.errors.len(),
                                    |ui, r| {
                                        for i in r {
                                            ui.label(&out.errors[i]);
                                        }
                                    },
                                );
                            },
                        );
                    }
                    ui.small_button(lang.text("Schließen", "Dismiss")).clicked()
                })
                .inner;
            if dismiss {
                sim.cleanup.outcome = None;
            }
        }
        if !sim.open || ui.input(|i| i.viewport().close_requested()) {
            if let Err(e) = sim.tools.persist(&mut self.settings) {
                self.status_toast = Some((e, true));
            }
            if !sim.open {
                return true;
            }
        }
        if let Some(review) = &mut sim.cleanup.review {
            let unit = self.settings.size_unit_style;
            let answer = egui::CentralPanel::default()
                .show(ui, |ui| {
                    review.show(
                        ui,
                        sim.scope.as_deref().unwrap_or(Path::new("")),
                        lang,
                        &|b| format_size_locale(b, unit, lang),
                    )
                })
                .inner;
            if let Some(apply) = answer {
                let review = sim.cleanup.review.take().unwrap();
                if apply {
                    if review
                        .plan
                        .pairs
                        .iter()
                        .any(|p| self.basket.mark(&p.source) != basket::BasketMark::None)
                    {
                        sim.cleanup.outcome=Some(Outcome{errors:vec![lang.text("Ein Original ist im Löschkorb vorgemerkt. Nimm es dort heraus und prüfe die Auswahl erneut.","An original is marked in the delete basket. Unmark it and review the selection again.").into()],..Default::default()});
                    } else if let Some(scope) = sim.scope.clone() {
                        self.photo_batch = Some(Batch::start(review, scope, ui.ctx().clone()));
                    }
                }
            }
        } else {
            self.photo_comparison(ui, lang);
        }
        true
    }

    fn photo_comparison(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let sim = &mut self.analysis.similar;
        let Some(store) = self.vm.store() else {
            sim.open = false;
            return;
        };
        let Some(root) = sim
            .scope
            .as_deref()
            .and_then(|path| store.find_node_by_path(path))
        else {
            sim.open = false;
            return;
        };
        if let Some(job) = &sim.search {
            match job.rx.try_recv() {
                Ok(result) => {
                    sim.tools.interrupted =
                        result.is_none() || job.progress.cancel.load(Ordering::Relaxed);
                    if !job.progress.cancel.load(Ordering::Relaxed) {
                        if let Some((f, h, keys)) = result {
                            sim.tools.load(
                                keys,
                                sim.scope.as_deref().unwrap(),
                                sim.minimum,
                                &mut sim.group,
                                &self.settings.photo_sessions,
                            );
                            sim.cleanup.reset(
                                &f,
                                sim.scope.as_deref().unwrap_or(store.root_path()),
                                self.settings.hide_managed_cleanup,
                            );
                            sim.filter = GroupFilter::default();
                            sim.filter.refresh(&f, &mut sim.group);
                            sim.found = Some(f);
                            sim.hashes = h;
                        }
                    }
                    sim.search = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    sim.search = None;
                    sim.tools.interrupted = true;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(100))
                }
            }
        }
        if sim.cleanup.dirty_folders || sim.cleanup.protected != self.settings.hide_managed_cleanup
        {
            if let Some(found) = &sim.found {
                sim.cleanup.reset(
                    found,
                    sim.scope.as_deref().unwrap_or(store.root_path()),
                    self.settings.hide_managed_cleanup,
                );
            }
        }
        egui::Panel::top("photo-controls").show(ui, |ui| {
            let mut search = false;
            ui.horizontal_wrapped(|ui| {
                let exact_mode = lang.text("Identische Dateien", "Exact duplicates");
                let visual_mode = lang.text("Ähnliche Motive", "Visually similar");
                if ui.selectable_label(sim.exact, exact_mode).clicked() && !sim.exact {
                    sim.minimum = 100;
                    search = true;
                }
                if ui.selectable_label(!sim.exact, visual_mode).clicked() && sim.exact {
                    sim.minimum = 90;
                    search = true;
                }
                if !sim.exact && !search {
                    let slider = egui::Slider::new(&mut sim.minimum, 75..=99)
                        .suffix(" %")
                        .text(lang.text("Mindestähnlichkeit", "Minimum similarity"));
                    let response = ui.add_enabled(sim.search.is_none(), slider);
                    search |= response.drag_stopped() || response.changed() && !response.dragged();
                }
                if sim.tools.interrupted {
                    ui.colored_label(
                        self.palette.danger,
                        lang.text(
                            "Suche abgebrochen oder fehlgeschlagen",
                            "Search cancelled or failed",
                        ),
                    );
                }
                if let Some(job) = &sim.search {
                    ui.spinner();
                    if job.count > 0 {
                        ui.label(format!(
                            "{} / {}",
                            job.progress.checked.load(Ordering::Relaxed),
                            job.count
                        ));
                    }
                    if ui.button(lang.text("Abbrechen", "Cancel")).clicked() {
                        job.progress.cancel.store(true, Ordering::Relaxed);
                    }
                } else if ui.button(lang.text("Neu suchen", "Search again")).clicked() {
                    sim.hashes = None;
                    search = true;
                }
            });
            if search {
                if let Err(e) = sim.tools.persist(&mut self.settings) {
                    self.status_toast = Some((e, true));
                }
                sim.exact = sim.minimum == 100;
                sim.start(store, root, ui.ctx());
            }
            ui.horizontal_wrapped(|ui| {
                ui.weak(if sim.exact {
                    lang.text(
                        "Byte für Byte geprüft, einschließlich Metadaten.",
                        "Compared byte for byte, including metadata.",
                    )
                } else {
                    lang.text(
                        "Ähnlichkeit der Helligkeitsmuster, kein Beweis für identische Dateien.",
                        "Brightness pattern match. Files may differ even at 100%.",
                    )
                });
                if let Some(found) = &sim.found {
                    ui.strong(format!(
                        "{} {}",
                        found.groups.len(),
                        if found.groups.len() == 1 {
                            lang.text("Gruppe", "group")
                        } else {
                            lang.text("Gruppen", "groups")
                        }
                    ));
                    ui.weak(if sim.exact {
                        "JPEG · PNG · WebP"
                    } else {
                        "JPEG · PNG · WebP ≥ 30 KiB"
                    });
                    let denied = self.last_scan.as_ref().map_or(0, |t| t.denied_dirs.len());
                    if denied > 0 || self.vm.last_scan_stopped() {
                        ui.colored_label(
                            self.palette.danger,
                            format!(
                                "{} · {} {}",
                                lang.text("Scan unvollständig", "Incomplete scan"),
                                denied,
                                lang.text("Ordner ohne Zugriff", "unreadable folders")
                            ),
                        );
                    }
                    if found.skipped > 0 {
                        ui.label(format!(
                            "{} {}",
                            found.skipped,
                            lang.text("übersprungen", "skipped")
                        ));
                    }
                }
            });
            let mut unlock = None;
            for (i, path) in sim.cleanup.archives.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.colored_label(
                        self.palette.success,
                        lang.text("Hier geschützt", "Protected here"),
                    );
                    if ui
                        .small_button(lang.text("Schutz aufheben", "Unlock"))
                        .clicked()
                    {
                        unlock = Some(i);
                    }
                    ui.add(egui::Label::new(path.display().to_string()).truncate())
                        .on_hover_text(path.display().to_string());
                });
            }
            if let Some(i) = unlock {
                sim.cleanup.archives.remove(i);
                sim.cleanup.dirty_folders = true;
                sim.cleanup.clear_draft();
            }
            if !sim.cleanup.preferred.is_empty() {
                ui.strong(lang.text(
                    "Originale bevorzugen · höchste Priorität zuerst",
                    "Preferred originals · highest priority first",
                ));
                let mut edit = None;
                egui::ScrollArea::vertical()
                    .id_salt("priorities")
                    .max_height(102.)
                    .show(ui, |ui| {
                        for (i, path) in sim.cleanup.preferred.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(format!("{}.", i + 1));
                                if ui.add_enabled(i > 0, egui::Button::new("↑")).clicked() {
                                    edit = Some((i, Some(i - 1)));
                                }
                                if ui
                                    .add_enabled(
                                        i + 1 < sim.cleanup.preferred.len(),
                                        egui::Button::new("↓"),
                                    )
                                    .clicked()
                                {
                                    edit = Some((i, Some(i + 1)));
                                }
                                if ui.small_button("×").clicked() {
                                    edit = Some((i, None));
                                }
                                ui.add(egui::Label::new(path.display().to_string()).truncate())
                                    .on_hover_text(path.display().to_string());
                            });
                        }
                    });
                if let Some((i, other)) = edit {
                    if let Some(j) = other {
                        sim.cleanup.preferred.swap(i, j);
                    } else {
                        sim.cleanup.preferred.remove(i);
                    }
                    sim.cleanup.dirty_folders = true;
                    sim.cleanup.clear_draft();
                }
            }
        });
        let Some(found) = &sim.found else {
            return;
        };
        if sim.exact
            && sim.tools.compare_folders(
                ui,
                store,
                root,
                found,
                lang,
                !self.vm.last_scan_stopped()
                    && self.last_scan.as_ref().is_none_or(|s| s.errors == 0),
            )
        {
            return;
        }
        if found.groups.is_empty() {
            if found.skipped > 0
                || self.vm.last_scan_stopped()
                || self.last_scan.as_ref().is_some_and(|s| s.errors > 0)
            {
                ui.label(lang.text(
                    "Keine bestätigten Treffer im lesbaren Teil. Suche unvollständig.",
                    "No confirmed matches in readable files. Incomplete results.",
                ));
                return;
            }
            ui.label(lang.text(
                "Keine passenden Fotos gefunden.",
                "No matching photos found.",
            ));
            return;
        }
        let count = found.groups.len();
        if sim.tools.zoom.is_some() {
            egui::CentralPanel::default().show(ui, |ui| {
                sim.tools.show_zoom(
                    ui,
                    &found.groups[sim.group],
                    lang,
                    self.settings.size_unit_style,
                )
            });
            return;
        }
        sim.group = sim.group.min(count - 1);
        egui::Panel::left("photo-groups")
            .default_size(266.)
            .show(ui, |ui| {
                let fmt = |b| format_size_locale(b, self.settings.size_unit_style, lang);
                if sim.exact {
                    sim.cleanup.mode(ui, lang);
                    if sim.cleanup.by_folder {
                        sim.cleanup.show_folders(
                            ui,
                            sim.scope.as_deref().unwrap_or(store.root_path()),
                            &fmt,
                            lang,
                        );
                        return;
                    }
                }
                sim.tools
                    .review_controls(ui, lang, &mut sim.group, &sim.filter.matches);
                let filtered = ui
                    .add(
                        TextEdit::singleline(&mut sim.filter.query).hint_text(lang.text(
                            "Gruppe nach Name oder Pfad suchen",
                            "Find group by name or path",
                        )),
                    )
                    .changed();
                if filtered {
                    sim.filter.refresh(found, &mut sim.group);
                    sim.cleanup.clear_draft();
                }
                let ids = &sim.filter.matches;
                let Some(old) = ids.binary_search(&sim.group).ok() else {
                    return;
                };
                let mut pos = old;
                let keys = !ui.ctx().egui_wants_keyboard_input();
                ui.horizontal(|ui| {
                    if ui.add_enabled(pos > 0, egui::Button::new("←")).clicked()
                        || keys && ui.input(|i| i.key_pressed(egui::Key::ArrowLeft))
                    {
                        pos = pos.saturating_sub(1);
                    }
                    let mut n = pos + 1;
                    ui.add(egui::DragValue::new(&mut n).range(1..=ids.len()))
                        .on_hover_text(lang.text("Treffernummer eingeben", "Enter result number"));
                    ui.label(format!("/ {}", ids.len()));
                    pos = n - 1;
                    if ui
                        .add_enabled(pos + 1 < ids.len(), egui::Button::new("→"))
                        .clicked()
                        || keys && ui.input(|i| i.key_pressed(egui::Key::ArrowRight))
                    {
                        pos = (pos + 1).min(ids.len() - 1);
                    }
                });
                sim.group = ids[pos];
                let row_h = cleanup::ROW_HEIGHT;
                let mut area = ScrollArea::vertical().id_salt("photo-group-index");
                if pos != old || filtered {
                    area = area
                        .vertical_scroll_offset(pos as f32 * (row_h + ui.spacing().item_spacing.y));
                }
                area.show_rows(ui, row_h, ids.len(), |ui, range| {
                    for row in range {
                        let i = ids[row];
                        let g = &found.groups[i];
                        let reference = &g.photos[0];
                        let name = reference
                            .photo
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        let details = if sim.exact {
                            fmt(sim.cleanup.group_bytes(g))
                        } else {
                            let min = g
                                .photos
                                .iter()
                                .skip(1)
                                .map(|h| similar::similarity_percent(reference.hash, h.hash))
                                .fold(100_f32, f32::min);
                            if min == 100.0 {
                                lang.text("gleiches Bildmuster", "same pattern").to_owned()
                            } else {
                                format!("≥ {min:.1} %")
                            }
                        };
                        let label = format!(
                            "{} · {} {} · {}",
                            i + 1,
                            g.photos.len(),
                            lang.text("Fotos", "photos"),
                            details
                        );
                        if cleanup::index_row(ui, sim.group == i, &name, &label)
                            .on_hover_text(reference.photo.path.display().to_string())
                            .clicked()
                        {
                            sim.group = i;
                        }
                    }
                });
            });
        if !sim.exact || !sim.cleanup.by_folder {
            sim.tools.position(sim.group);
        }
        if (!sim.exact || !sim.cleanup.by_folder) && sim.filter.matches.is_empty() {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.label(lang.text("Keine passende Gruppe.", "No matching group."));
            });
            return;
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let sim = &mut self.analysis.similar;
            if sim.exact {
                sim.cleanup.summary(
                    ui,
                    sim.found.as_ref().unwrap(),
                    sim.group,
                    sim.scope.as_deref().unwrap(),
                    &self.basket,
                    &self.settings,
                );
                if sim.cleanup.by_folder || sim.cleanup.review.is_some() {
                    return;
                }
            }
            self.photo_group(ui, lang);
        });
    }

    fn photo_group(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let sim = &mut self.analysis.similar;
        let Some(group) = sim.found.as_ref().and_then(|f| f.groups.get(sim.group)) else {
            return;
        };
        let photos = &group.photos;
        let mut reveal = None;
        let pal_text = self.palette.text_secondary;
        let mut change = None;
        let remaining = if sim.exact {
            0
        } else {
            unmarked(group, &self.basket)
        };
        if !sim.exact {
            ui.horizontal_wrapped(|ui| {
                ui.heading(format!(
                    "{} {} · {} {}",
                    lang.text("Gruppe", "Group"),
                    sim.group + 1,
                    photos.len(),
                    lang.text("Fotos", "photos")
                ));
                ui.label(lang.text(
                    "Ein Bild muss bleiben. ← → wechselt die Gruppe.",
                    "Keep at least one photo. ← → changes group.",
                ));
                if ui
                    .add_enabled(
                        !self.basket.is_empty(),
                        egui::Button::new(format!(
                            "{} ({}) · {}",
                            lang.text("Löschkorb prüfen", "Review basket"),
                            self.basket.len(),
                            format_size_locale(
                                self.basket.total_bytes(),
                                self.settings.size_unit_style,
                                lang
                            )
                        )),
                    )
                    .clicked()
                {
                    self.basket_open = true;
                    sim.open = false;
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(lang.text("Groß vergleichen", "Compare enlarged"))
                .clicked()
            {
                sim.tools.zoom = Some(Default::default());
            }
            if ui
                .add(
                    egui::Slider::new(&mut sim.tools.tile, 150.0..=500.0)
                        .text(lang.text("Vorschau", "Preview")),
                )
                .changed()
            {
                sim.tools.dirty = true;
            }
        });
        let cols = ((ui.available_width() / sim.tools.tile) as usize)
            .clamp(1, 6)
            .min(photos.len());
        let w =
            (ui.available_width() - ui.spacing().item_spacing.x * (cols - 1) as f32) / cols as f32;
        let image_size = Vec2::new((w - 10.).max(60.), (w * 0.68).clamp(130., 310.));
        let height = image_size.y + 174.;
        ScrollArea::vertical()
            .id_salt(("photo-grid", sim.group))
            .show_rows(ui, height, photos.len().div_ceil(cols), |ui, rows| {
                let range = rows.start * cols..(rows.end * cols).min(photos.len());
                sim.thumbs
                    .visible(ui, sim.group, range, |i| photos[i].photo.path.clone());
                for row in rows {
                    ui.horizontal_top(|ui| {
                        for i in row * cols..((row + 1) * cols).min(photos.len()) {
                            let h = &photos[i];
                            ui.allocate_ui_with_layout(
                                Vec2::new(w, height),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    let (rect, resp) =
                                        ui.allocate_exact_size(image_size, Sense::click());
                                    ui.painter().rect_filled(rect, 0, self.palette.bg_panel);
                                    if let Some((tex, [width, height])) = sim.thumbs.images.get(&i)
                                    {
                                        let size = Vec2::new(*width as f32, *height as f32);
                                        let scale =
                                            (rect.width() / size.x).min(rect.height() / size.y);
                                        egui::Image::new(tex).paint_at(
                                            ui,
                                            egui::Rect::from_center_size(
                                                rect.center(),
                                                size * scale,
                                            ),
                                        );
                                    } else if sim.thumbs.rx.is_none() {
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            lang.text("Keine Vorschau", "No preview"),
                                            egui::FontId::proportional(14.0),
                                            pal_text,
                                        );
                                    }
                                    if resp.double_clicked() {
                                        reveal = Some(h.photo.path.clone());
                                    }
                                    let name = h
                                        .photo
                                        .path
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy();
                                    ui.add(
                                        egui::Label::new(RichText::new(name.as_ref()).strong())
                                            .truncate(),
                                    )
                                    .on_hover_text(name.as_ref());
                                    let dir = h
                                        .photo
                                        .path
                                        .parent()
                                        .unwrap_or(Path::new(""))
                                        .display()
                                        .to_string();
                                    ui.add(egui::Label::new(&dir).truncate())
                                        .on_hover_text(&dir);
                                    if !sim.exact && i == 0 {
                                        ui.label(lang.text("Referenzfoto", "Reference photo"));
                                    } else if sim.exact {
                                        ui.label(lang.text("Bytegleich", "Byte-identical"));
                                    } else {
                                        ui.label(format!(
                                            "{:.1} % · {}",
                                            similar::similarity_percent(photos[0].hash, h.hash),
                                            lang.text(
                                                "Bildmuster zur Referenz",
                                                "pattern match to reference"
                                            )
                                        ));
                                    }
                                    let size = format_size_locale(
                                        h.photo.bytes,
                                        self.settings.size_unit_style,
                                        lang,
                                    );
                                    let dims = sim
                                        .thumbs
                                        .images
                                        .get(&i)
                                        .map(|(_, [w, h])| format!("{w}×{h} · "))
                                        .unwrap_or_default();
                                    ui.label(format!(
                                        "{dims}{size} · {}",
                                        format_date_locale(h.photo.mtime, lang)
                                    ));
                                    if sim.exact {
                                        let chosen = sim
                                            .cleanup
                                            .original(group)
                                            .unwrap_or(photos[0].photo.id);
                                        if ui
                                            .radio(
                                                chosen == h.photo.id,
                                                lang.text("Original behalten", "Keep as original"),
                                            )
                                            .clicked()
                                        {
                                            sim.cleanup.choose_original(group, &h.photo);
                                        }
                                        if chosen == h.photo.id {
                                            ui.weak(sim.cleanup.reason(&h.photo, lang));
                                        } else if sim.cleanup.locked(&h.photo) {
                                            ui.colored_label(
                                                self.palette.success,
                                                lang.text("Geschützt", "Protected"),
                                            );
                                        } else {
                                            sim.cleanup.group_checkbox(ui, &h.photo.path, lang);
                                        }
                                    } else {
                                        let mark = self.basket.mark(&h.photo.path);
                                        let label = match mark {
                                            basket::BasketMark::Exact => lang
                                                .text("Aus Löschkorb nehmen", "Remove from basket"),
                                            basket::BasketMark::Covered => {
                                                lang.text("Ordner im Löschkorb", "Folder in basket")
                                            }
                                            _ if sim.cleanup.locked(&h.photo) => {
                                                lang.text("Geschützt", "Protected")
                                            }
                                            _ if remaining < 2 => {
                                                lang.text("Bleibt erhalten", "Will be kept")
                                            }
                                            _ => lang.text("In den Löschkorb", "Add to basket"),
                                        };
                                        let can_toggle = mark == basket::BasketMark::Exact
                                            || (mark == basket::BasketMark::None
                                                && remaining > 1
                                                && !sim.cleanup.locked(&h.photo));
                                        if ui
                                            .add_enabled(
                                                can_toggle,
                                                egui::Button::selectable(
                                                    mark != basket::BasketMark::None,
                                                    label,
                                                ),
                                            )
                                            .clicked()
                                        {
                                            change = Some(i);
                                        }
                                    }
                                },
                            );
                        }
                    });
                }
            });
        if let Some(i) = change {
            if toggle_visual(group, i, &sim.cleanup, &mut self.basket) {
                self.basket.sort_by_size();
                self.basket_sync_key = None;
            }
        }
        if let Some(id) = reveal.and_then(|path| self.vm.store()?.find_node_by_path(&path)) {
            sim.open = false;
            self.reveal_from_top_files(id);
        }
    }
}

fn unmarked(group: &similar::Group, basket: &basket::Basket) -> usize {
    group
        .photos
        .iter()
        .filter(|h| basket.mark(&h.photo.path) == basket::BasketMark::None)
        .count()
}

fn toggle_visual(
    group: &similar::Group,
    i: usize,
    selection: &Selection,
    basket: &mut basket::Basket,
) -> bool {
    let photo = &group.photos[i].photo;
    match basket.mark(&photo.path) {
        basket::BasketMark::Exact => basket.remove(&photo.path),
        basket::BasketMark::Covered => false,
        basket::BasketMark::None => {
            if selection.locked(photo) || unmarked(group, basket) < 2 {
                return false;
            }
            let mut entry =
                basket::BasketEntry::new(photo.path.clone(), photo.reclaimable_bytes, false);
            entry.node = Some(photo.id);
            basket.add(entry)
        }
    }
}
