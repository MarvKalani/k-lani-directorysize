//! Similar photos in the Analysis view: series shots and near-identical pictures.
//! Fingerprints come from `dirsize_analysis::similar`; this file decodes the pictures with the
//! existing image library. Visual matches can be collected in the basket; byte-identical copies
//! can be reviewed and moved to trash or replaced with hardlinks.

mod cleanup;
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
    keep: std::collections::HashMap<NodeId, bool>,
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
            keep: Default::default(),
            thumbs: Default::default(),
            cleanup: Default::default(),
            icon: None,
        }
    }
}

type SearchResult = (Findings, Option<Arc<Vec<similar::Hashed>>>);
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
}

impl Thumbs {
    fn visible(
        &mut self,
        ui: &egui::Ui,
        group: usize,
        photos: &[similar::Hashed],
        range: std::ops::Range<usize>,
    ) {
        if self.group != Some(group) {
            *self = Self {
                group: Some(group),
                ..Default::default()
            };
        }
        if self.visible != range {
            self.images.retain(|i, _| range.contains(i));
            self.visible = range.clone();
            let paths: Vec<_> = range
                .filter(|i| !self.images.contains_key(i))
                .map(|i| (i, photos[i].photo.path.clone()))
                .collect();
            let (tx, rx) = mpsc::sync_channel(2);
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                for (i, p) in paths {
                    if tx.send((i, preview(&p))).is_err() {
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

fn preview(path: &Path) -> Option<Preview> {
    let img = decode_full(path)?;
    let size = [img.width(), img.height()];
    let rgba = img.thumbnail(640, 480).to_rgba8();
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
            let _ = tx.send(result);
            ctx.request_repaint();
        });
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
    pub(super) fn show_similar_photos(&mut self, ui: &mut egui::Ui, lang: Lang) {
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
        ui.horizontal(|ui| {
            sim.icon(ui, 24.);
            ui.heading(lang.text("Fotovergleich", "Photo comparison"));
        });
        if ui
            .add_enabled(
                !self.vm.is_busy(),
                egui::Button::new(lang.text("Fotovergleich öffnen", "Open photo comparison")),
            )
            .clicked()
        {
            sim.open = true;
            if sim.found.is_none() && sim.search.is_none() {
                sim.start(store, self.nav_dir, ui.ctx());
            }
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
            sim.group = sim.group.min(found.groups.len().saturating_sub(1));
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
                ui.heading(lang.text("Fotovergleich", "Photo comparison"));
                if sim.found.is_some() {
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "≈ {} · {}",
                            format_size_locale(sim.cleanup.total_bytes, unit, lang),
                            lang.text("gesamtes Löschpotenzial", "total reclaimable")
                        ))
                        .strong()
                        .size(19.0),
                    );
                }
                if ui.button(lang.text("← Analyse", "← Analysis")).clicked() {
                    sim.open = false;
                    sim.cleanup.review = None;
                }
            });
        });
        if let Some(out) = &sim.cleanup.outcome {
            let unit = self.settings.size_unit_style;
            let dismiss = egui::Panel::top("photo-outcome")
                .show(ui, |ui| {
                    ui.label(format!(
                        "{} {} · ≈ {} {}{}",
                        out.done.len(),
                        lang.text("bearbeitet", "processed"),
                        format_size_locale(out.bytes, unit, lang),
                        lang.text("nach Leeren des Papierkorbs", "after emptying the trash"),
                        if out.cancelled {
                            lang.text(" · gestoppt", " · stopped")
                        } else {
                            ""
                        }
                    ));
                    if !out.errors.is_empty() {
                        ui.collapsing(
                            format!("{} {}", out.errors.len(), lang.text("Fehler", "errors")),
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
        if let Some(review) = &sim.cleanup.review {
            let unit = self.settings.size_unit_style;
            let answer = egui::CentralPanel::default()
                .show(ui, |ui| {
                    review.show(ui, lang, &|b| format_size_locale(b, unit, lang))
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
                    if !job.progress.cancel.load(Ordering::Relaxed) {
                        if let Some((f, h)) = result {
                            sim.cleanup.reset(
                                &f,
                                sim.scope.as_deref().unwrap_or(store.root_path()),
                                self.settings.hide_managed_cleanup,
                            );
                            sim.found = Some(f);
                            sim.hashes = h;
                        }
                    }
                    sim.search = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => sim.search = None,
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
                let exact_mode = lang.text("Bytegleiche Dateien", "Byte-identical files");
                let visual_mode = lang.text("Ähnliche Motive", "Visually similar");
                if ui.selectable_label(sim.exact, exact_mode).clicked() && !sim.exact {
                    sim.minimum = 100;
                    search = true;
                }
                if ui.selectable_label(!sim.exact, visual_mode).clicked() && sim.exact {
                    sim.minimum = 90;
                    search = true;
                }
                let slider = egui::Slider::new(&mut sim.minimum, 75..=100)
                    .suffix(" %")
                    .text(lang.text("Mindestähnlichkeit", "Minimum similarity"));
                let response = ui.add_enabled(sim.search.is_none(), slider);
                search |= response.drag_stopped() || response.changed() && !response.dragged();
                if let Some(job) = &sim.search {
                    ui.spinner();
                    if job.count > 0 {
                        ui.label(format!("{} / {}", job.progress.checked.load(Ordering::Relaxed), job.count));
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
                let exact = sim.minimum == 100;
                if exact != sim.exact { sim.keep.clear(); }
                sim.exact = exact;
                sim.start(store, root, ui.ctx());
            }
            ui.label(if sim.exact {
                lang.text("100 % vergleicht jedes Byte der Datei, einschließlich Metadaten.",
                    "100% compares every byte of the file, including metadata.")
            } else {
                lang.text("Unter 100 % zählt die Übereinstimmung der 64 Helligkeitsvergleiche mit dem Referenzfoto.",
                    "Below 100%, the score measures how many of 64 brightness comparisons match the reference photo.")
            });
        });
        let Some(found) = &sim.found else {
            return;
        };
        if found.groups.is_empty() {
            ui.label(lang.text(
                "Keine passenden Fotos gefunden.",
                "No matching photos found.",
            ));
            return;
        }
        let count = found.groups.len();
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
                ui.heading(format!("{count} {}", lang.text("Gruppen", "groups")));
                let old = sim.group;
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(sim.group > 0, egui::Button::new("←"))
                        .clicked()
                    {
                        sim.group -= 1;
                    }
                    let mut n = sim.group + 1;
                    ui.add(egui::DragValue::new(&mut n).range(1..=count))
                        .on_hover_text(lang.text("Gruppennummer eingeben", "Enter group number"));
                    sim.group = n - 1;
                    if ui
                        .add_enabled(sim.group + 1 < count, egui::Button::new("→"))
                        .clicked()
                    {
                        sim.group += 1;
                    }
                });
                let row_h = 22.;
                let mut area = ScrollArea::vertical().id_salt("photo-group-index");
                if sim.group != old {
                    area = area.vertical_scroll_offset(
                        sim.group as f32 * (row_h + ui.spacing().item_spacing.y),
                    );
                }
                area.show_rows(ui, row_h, count, |ui, range| {
                    for i in range {
                        let g = &found.groups[i];
                        let label = format!(
                            "{} · {} {} · {}",
                            i + 1,
                            g.photos.len(),
                            lang.text("Fotos", "photos"),
                            fmt(g.reclaimable())
                        );
                        if ui
                            .add_sized(
                                [ui.available_width(), row_h],
                                egui::Button::selectable(sim.group == i, label),
                            )
                            .clicked()
                        {
                            sim.group = i;
                        }
                    }
                });
            });
        let unit = self.settings.size_unit_style;
        egui::CentralPanel::default().show(ui, |ui| {
            let sim = &mut self.analysis.similar;
            if sim.exact {
                sim.cleanup.summary(
                    ui,
                    sim.found.as_ref().unwrap(),
                    sim.group,
                    self.settings.hide_managed_cleanup,
                    lang,
                    &|b| format_size_locale(b, unit, lang),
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
        let mut advance = false;
        let pal_text = self.palette.text_secondary;
        if !sim.exact {
            let drop: Vec<_> = photos
                .iter()
                .enumerate()
                .filter(|(i, h)| {
                    !sim.keep.get(&h.photo.id).copied().unwrap_or(*i == 0)
                        && (!self.settings.hide_managed_cleanup
                            || dirsize_core::explain::managed_folder(&h.photo.path).is_none())
                })
                .collect();
            let kept = photos
                .iter()
                .enumerate()
                .any(|(i, h)| sim.keep.get(&h.photo.id).copied().unwrap_or(i == 0));
            ui.horizontal_wrapped(|ui| {
                ui.heading(format!(
                    "{} {} · {} {}",
                    lang.text("Gruppe", "Group"),
                    sim.group + 1,
                    photos.len(),
                    lang.text("Fotos", "photos")
                ));
                let potential = drop.iter().map(|(_, h)| h.photo.reclaimable_bytes).sum();
                ui.strong(format!(
                    "≈ {} {}",
                    format_size_locale(potential, self.settings.size_unit_style, lang),
                    lang.text(
                        "freigebbar nach Leeren des Papierkorbs",
                        "reclaimable after emptying trash"
                    )
                ));
                if ui
                    .add_enabled(
                        kept && !drop.is_empty(),
                        egui::Button::new(format!(
                            "{} ({})",
                            lang.text("Übrige in den Löschkorb", "Add others to basket"),
                            drop.len()
                        )),
                    )
                    .clicked()
                {
                    for (_, h) in &drop {
                        let mut e =
                            basket::BasketEntry::new(h.photo.path.clone(), h.photo.bytes, false);
                        e.node = Some(h.photo.id);
                        self.basket.add(e);
                    }
                    advance = true;
                    self.basket.sort_by_size();
                    self.basket_sync_key = None;
                    self.status_toast = Some((
                        format!("{}: +{}", lang.strings().tab_basket, drop.len()),
                        false,
                    ));
                }
            });
        }
        let cols = ((ui.available_width() / 230.) as usize)
            .clamp(1, 6)
            .min(photos.len());
        let w =
            (ui.available_width() - ui.spacing().item_spacing.x * (cols - 1) as f32) / cols as f32;
        let image_size = Vec2::new((w - 10.).max(60.), (w * 0.68).clamp(130., 310.));
        let height = image_size.y + 145.;
        ScrollArea::vertical()
            .id_salt(("photo-grid", sim.group))
            .show_rows(ui, height, photos.len().div_ceil(cols), |ui, rows| {
                let range = rows.start * cols..(rows.end * cols).min(photos.len());
                sim.thumbs.visible(ui, sim.group, photos, range);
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
                                            lang.text("zur Referenz", "to reference")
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
                                    } else {
                                        let mut keep =
                                            sim.keep.get(&h.photo.id).copied().unwrap_or(i == 0);
                                        if ui
                                            .checkbox(&mut keep, lang.text("Behalten", "Keep"))
                                            .changed()
                                        {
                                            sim.keep.insert(h.photo.id, keep);
                                        }
                                    }
                                },
                            );
                        }
                    });
                }
            });
        if advance
            && sim
                .found
                .as_ref()
                .is_some_and(|f| sim.group + 1 < f.groups.len())
        {
            sim.group += 1;
        }
        if let Some(id) = reveal.and_then(|path| self.vm.store()?.find_node_by_path(&path)) {
            sim.open = false;
            self.reveal_from_top_files(id);
        }
    }
}
