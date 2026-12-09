//! Similar photos in the Analysis view: series shots and near-identical pictures.
//! Fingerprints come from `dirsize_analysis::similar`; this file decodes the pictures with the
//! image library the app already uses and shows the groups. Nothing is deleted here: the pictures
//! the user does not keep go to the delete basket, where the usual review and trash flow applies.

use super::*;
use dirsize_analysis::duplicates::Progress;
use dirsize_analysis::similar::{self, Findings, Gray};
use std::path::Path;
use std::sync::{mpsc, Arc};

/// Pictures above this size are not decoded (panoramas, scans).
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;

pub(super) struct Similar {
    scope: Option<PathBuf>,
    distance: u32,
    search: Option<SimilarSearch>,
    found: Option<Findings>,
    group: usize,
    keep: HashSet<usize>,
    thumbs: Thumbs,
}

impl Default for Similar {
    fn default() -> Self {
        Self {
            scope: None,
            distance: similar::DEFAULT_DISTANCE,
            search: None,
            found: None,
            group: 0,
            keep: HashSet::from([0]),
            thumbs: Thumbs::default(),
        }
    }
}

struct SimilarSearch {
    progress: Arc<Progress>,
    count: usize,
    rx: mpsc::Receiver<Findings>,
}

impl Drop for SimilarSearch {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

/// A decoded preview and the picture's full size.
type Preview = (egui::ColorImage, [u32; 2]);

/// Preview pictures of the group on screen, decoded in the background.
#[derive(Default)]
struct Thumbs {
    group: Option<usize>,
    images: Vec<Option<(egui::TextureHandle, [u32; 2])>>,
    rx: Option<mpsc::Receiver<(usize, Option<Preview>)>>,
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
    let rgba = img.thumbnail(320, 240).to_rgba8();
    Some((
        egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            rgba.as_raw(),
        ),
        size,
    ))
}

impl DirectorySizeApp {
    pub(super) fn show_similar_photos(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let Some(store) = self.vm.store() else { return };
        let scope = store.full_path(self.nav_dir);
        let sim = &mut self.analysis.similar;
        if sim.scope.as_ref() != Some(&scope) {
            *sim = Similar {
                distance: sim.distance,
                scope: Some(scope.clone()),
                ..Similar::default()
            };
        }
        ui.heading(lang.text("Ähnliche Fotos", "Similar photos"));
        ui.label(
            RichText::new(lang.text(
                "Serienbilder und fast gleiche Fotos (JPEG, PNG, WebP) über einen Bild-Fingerabdruck, \
                 lokal und ohne KI-Modell.",
                "Series shots and near-identical photos (JPEG, PNG, WebP) by an image fingerprint, \
                 locally and without an AI model.",
            ))
            .color(self.palette.text_secondary),
        );
        let busy = self.vm.is_busy() || sim.search.is_some();
        ui.horizontal(|ui| {
            ui.label(lang.text("Genauigkeit:", "Strictness:"));
            for (d, de, en) in [
                (3, "fast gleich", "nearly identical"),
                (similar::DEFAULT_DISTANCE, "ähnlich", "similar"),
                (10, "Serie", "series"),
            ] {
                if ui
                    .add_enabled(
                        !busy,
                        egui::RadioButton::new(sim.distance == d, lang.text(de, en)),
                    )
                    .clicked()
                {
                    sim.distance = d;
                }
            }
        });
        if ui
            .add_enabled(
                !busy,
                egui::Button::new(lang.text("Ähnliche Fotos suchen", "Find similar photos")),
            )
            .clicked()
        {
            let photos = similar::candidates(store, self.nav_dir);
            let count = photos.len();
            let progress = Arc::new(Progress::default());
            let worker = progress.clone();
            let distance = sim.distance;
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let found = similar::find(photos, &decode_gray, &worker, distance);
                let _ = tx.send(found);
                ctx.request_repaint();
            });
            sim.found = None;
            sim.group = 0;
            sim.keep = HashSet::from([0]);
            sim.thumbs = Thumbs::default();
            sim.search = Some(SimilarSearch {
                progress,
                count,
                rx,
            });
        }
        if let Some(search) = &sim.search {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "{} / {}",
                    search.progress.checked.load(Ordering::Relaxed),
                    search.count
                ));
                if ui.button(lang.text("Abbrechen", "Cancel")).clicked() {
                    search.progress.cancel.store(true, Ordering::Relaxed);
                }
            });
            match search.rx.try_recv() {
                Ok(found) => {
                    sim.search = None;
                    sim.found = Some(found);
                }
                Err(mpsc::TryRecvError::Disconnected) => sim.search = None,
                Err(mpsc::TryRecvError::Empty) => {
                    ui.ctx().request_repaint_after(Duration::from_millis(150))
                }
            }
        }
        self.similar_results(ui, lang);
    }

    fn similar_results(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let unit_style = self.settings.size_unit_style;
        let pal = self.palette;
        let sim = &mut self.analysis.similar;
        let Some(found) = &sim.found else { return };
        ui.label(format!(
            "{} {} · {} {} · {} {}{}",
            found.groups.len(),
            lang.text("Gruppen", "groups"),
            format_size_locale(found.reclaimable(), unit_style, lang),
            lang.text(
                "frei, wenn nur das beste Foto bleibt",
                "freed when only the best photo stays"
            ),
            found.checked,
            lang.text("Fotos geprüft", "photos checked"),
            if found.skipped > 0 {
                format!(
                    " · {} {}",
                    found.skipped,
                    lang.text("nicht lesbar", "unreadable")
                )
            } else {
                String::new()
            }
        ));
        if found.groups.is_empty() {
            return;
        }
        sim.group = sim.group.min(found.groups.len() - 1);
        ui.horizontal(|ui| {
            let old = sim.group;
            if ui
                .add_enabled(sim.group > 0, egui::Button::new("«"))
                .clicked()
            {
                sim.group -= 1;
            }
            ui.label(format!("{} / {}", sim.group + 1, found.groups.len()));
            if ui
                .add_enabled(sim.group + 1 < found.groups.len(), egui::Button::new("»"))
                .clicked()
            {
                sim.group += 1;
            }
            if sim.group != old {
                sim.keep = HashSet::from([0]);
            }
        });
        let group = &found.groups[sim.group];

        // Load the previews of this group in the background.
        if sim.thumbs.group != Some(sim.group) {
            let paths: Vec<PathBuf> = group.photos.iter().map(|h| h.photo.path.clone()).collect();
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                for (i, p) in paths.iter().enumerate() {
                    if tx.send((i, preview(p))).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
            sim.thumbs = Thumbs {
                group: Some(sim.group),
                images: vec![None; group.photos.len()],
                rx: Some(rx),
            };
        }
        if let Some(rx) = &sim.thumbs.rx {
            while let Ok((i, img)) = rx.try_recv() {
                if let Some((color, size)) = img {
                    let tex = ui.ctx().load_texture(
                        format!("similar:{}:{i}", sim.group),
                        color,
                        egui::TextureOptions::LINEAR,
                    );
                    if let Some(slot) = sim.thumbs.images.get_mut(i) {
                        *slot = Some((tex, size));
                    }
                }
            }
        }

        let mut reveal = None;
        ScrollArea::horizontal()
            .id_salt("similar-photos")
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    for (i, h) in group.photos.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.set_width(170.0);
                            let kept = sim.keep.contains(&i);
                            let frame_col = if kept { pal.accent } else { pal.danger };
                            egui::Frame::new()
                                .stroke(egui::Stroke::new(2.0, frame_col))
                                .corner_radius(4)
                                .inner_margin(3)
                                .show(ui, |ui| {
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(160.0, 120.0),
                                        Sense::click(),
                                    );
                                    match sim.thumbs.images.get(i).and_then(|t| t.as_ref()) {
                                        Some((tex, _)) => {
                                            egui::Image::new(tex)
                                                .fit_to_exact_size(rect.size())
                                                .maintain_aspect_ratio(true)
                                                .paint_at(ui, rect);
                                        }
                                        None => {
                                            ui.painter().rect_filled(rect, 3.0, pal.bar_track);
                                        }
                                    }
                                    if resp
                                        .on_hover_text(h.photo.path.display().to_string())
                                        .double_clicked()
                                    {
                                        reveal = Some(h.photo.id);
                                    }
                                });
                            let name = h
                                .photo
                                .path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            ui.label(RichText::new(name).strong().size(12.0));
                            let dims = sim
                                .thumbs
                                .images
                                .get(i)
                                .and_then(|t| t.as_ref())
                                .map(|(_, [w, h])| format!("{w}×{h} · "))
                                .unwrap_or_default();
                            ui.label(
                                RichText::new(format!(
                                    "{dims}{} · {}",
                                    format_size_locale(h.photo.bytes, unit_style, lang),
                                    format_date_locale(h.photo.mtime, lang)
                                ))
                                .size(11.0)
                                .color(pal.text_secondary),
                            );
                            let mut k = kept;
                            if ui.checkbox(&mut k, lang.text("Behalten", "Keep")).changed() {
                                if k {
                                    sim.keep.insert(i);
                                } else {
                                    sim.keep.remove(&i);
                                }
                            }
                        });
                    }
                });
            });
        ui.label(
            RichText::new(lang.text(
                "Doppelklick zeigt das Foto in der Ordneransicht. Vorgeschlagen ist das größte Foto.",
                "Double-click shows the photo in the folder view. The largest photo is suggested.",
            ))
            .size(11.0)
            .color(pal.text_muted),
        );
        let drop: Vec<(PathBuf, NodeId, u64)> = group
            .photos
            .iter()
            .enumerate()
            .filter(|(i, h)| {
                !sim.keep.contains(i)
                    && (!self.settings.hide_managed_cleanup
                        || dirsize_core::explain::managed_folder(&h.photo.path).is_none())
            })
            .map(|(_, h)| (h.photo.path.clone(), h.photo.id, h.photo.bytes))
            .collect();
        let all_dropped = sim.keep.is_empty();
        let label = format!(
            "{} ({}, {})",
            lang.text(
                "Nicht behaltene in den Löschkorb",
                "Add the others to the delete basket"
            ),
            drop.len(),
            format_size_locale(drop.iter().map(|d| d.2).sum(), unit_style, lang)
        );
        let clicked = ui
            .add_enabled(!drop.is_empty() && !all_dropped, egui::Button::new(label))
            .on_disabled_hover_text(
                lang.text("Mindestens ein Foto behalten", "Keep at least one photo"),
            )
            .clicked();
        if clicked {
            let n = drop.len();
            for (path, id, bytes) in drop {
                let mut e = basket::BasketEntry::new(path, bytes, false);
                e.node = Some(id);
                self.basket.add(e);
            }
            self.basket.sort_by_size();
            self.basket_sync_key = None;
            let tr = self.settings.lang.strings();
            self.status_toast = Some((
                format!("{}: +{n} · {}", tr.tab_basket, self.basket.len()),
                false,
            ));
            // Next group.
            let sim = &mut self.analysis.similar;
            if let Some(found) = &sim.found {
                if sim.group + 1 < found.groups.len() {
                    sim.group += 1;
                    sim.keep = HashSet::from([0]);
                }
            }
        }
        if let Some(id) = reveal {
            self.reveal_from_top_files(id);
        }
    }
}
