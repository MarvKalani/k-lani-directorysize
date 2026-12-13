//! Only non-destructive review state is resumable. No basket, rule or selection is restored.
use super::*;
use similar::{Group, Photo};
use std::collections::{BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

fn hash(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}
pub(super) fn signature(group: &Group) -> u64 {
    let mut h = DefaultHasher::new();
    for p in &group.photos {
        p.photo.path.hash(&mut h);
        let Ok(stamp) = dirsize_core::snapshot::stamp(&p.photo.path) else {
            return 0;
        };
        stamp.hash(&mut h);
    }
    h.finish()
}

#[derive(Default)]
pub(super) struct Tools {
    pub keys: Vec<u64>,
    pub interrupted: bool,
    pub difference: Option<Difference>,
    pub zoom: Option<Zoom>,
    pub tile: f32,
    checked: HashSet<u64>,
    scope: u64,
    position: u64,
    pub dirty: bool,
}

impl Tools {
    pub fn load(
        &mut self,
        keys: Vec<u64>,
        root: &Path,
        min: u32,
        current: &mut usize,
        saved: &[String],
    ) {
        self.keys = keys;
        self.scope = hash((root, min));
        self.checked.clear();
        self.tile = 230.;
        self.dirty = false;
        self.position = 0;
        for data in saved {
            let mut fields = data.split_whitespace();
            if fields.next().and_then(|s| s.parse().ok()) != Some(self.scope) {
                continue;
            }
            self.position = fields
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or_default();
            self.tile = fields
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(230)
                .clamp(150, 500) as f32;
            let ids: HashSet<u64> = fields.filter_map(|s| s.parse().ok()).collect();
            self.checked.extend(
                self.keys
                    .iter()
                    .filter(|&&id| id != 0 && ids.contains(&id))
                    .copied(),
            );
            *current = self
                .keys
                .iter()
                .position(|&id| id != 0 && id == self.position)
                .unwrap_or_default();
            break;
        }
    }

    pub fn position(&mut self, index: usize) {
        if let Some(&key) = self.keys.get(index) {
            if self.position != key {
                self.position = key;
                self.dirty = true;
            }
        }
    }

    pub fn persist(&mut self, settings: &mut AppSettings) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let prefix = format!("{} ", self.scope);
        let mut data = format!("{prefix}{} {:.0}", self.position, self.tile);
        for id in &self.checked {
            data.push_str(&format!(" {id}"));
        }
        settings.photo_sessions.retain(|s| !s.starts_with(&prefix));
        settings.photo_sessions.insert(0, data);
        settings.photo_sessions.truncate(12);
        settings.save()?;
        self.dirty = false;
        Ok(())
    }

    pub fn review_controls(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        current: &mut usize,
        ids: &[usize],
    ) {
        if ids.is_empty() {
            return;
        }
        let Some(&key) = self.keys.get(*current) else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            let mut seen = self.checked.contains(&key);
            if ui
                .add_enabled(
                    key != 0,
                    egui::Checkbox::new(&mut seen, lang.text("Geprüft", "Reviewed")),
                )
                .changed()
            {
                if seen {
                    self.checked.insert(key);
                } else {
                    self.checked.remove(&key);
                }
                self.dirty = true;
            }
            if ui
                .button(lang.text("Nächste offene →", "Next unreviewed →"))
                .clicked()
            {
                let at = ids.partition_point(|i| *i <= *current);
                if let Some(&next) = ids[at..]
                    .iter()
                    .chain(&ids[..at])
                    .find(|&&i| !self.checked.contains(&self.keys[i]))
                {
                    *current = next;
                }
            }
        });
    }

    pub fn compare_folders(
        &mut self,
        ui: &mut egui::Ui,
        store: &dirsize_core::TreeStore,
        root: NodeId,
        found: &Findings,
        lang: Lang,
        complete: bool,
    ) -> bool {
        if self.difference.is_none()
            && ui
                .small_button(lang.text("A ↔ B · Ordner vergleichen", "A ↔ B · Compare folders"))
                .clicked()
        {
            self.difference = Some(Difference::new(
                similar::comparison_candidates(store, root, true),
                store.full_path(root),
            ));
        }
        let Some(d) = &mut self.difference else {
            return false;
        };
        let mut close = false;
        egui::CentralPanel::default().show(ui,|ui|{
            if d.merge.active(ui,lang){return;}
            close=ui.button(lang.text("← Zurück zum Fotovergleich","← Back to photos")).clicked();
            ui.weak(lang.text("Vergleich der erfassten Fotos · Gleiche Inhalte zählen einmal. Originale bleiben erhalten.","Scanned photos only · Identical contents count once. Originals are preserved."));
            if !complete || found.skipped>0 {ui.colored_label(ui.visuals().warn_fg_color,lang.text("Unvollständige Prüfung","Incomplete comparison"));return;}
            for side in 0..2 {
                let mut changed=false;
                egui::ComboBox::from_id_salt(("side",side)).width(380.).selected_text(format!("{} · {}",if side==0{"A"}else{"B"},d.dirs[d.selection[side]].display())).show_ui(ui,|ui|{
                    for (n,path) in d.dirs.iter().enumerate(){changed|=ui.selectable_value(&mut d.selection[side],n,path.display().to_string()).changed();}
                });
                if changed{d.lists=None;}
            }
            let [a,b]=d.selection.map(|n|&d.dirs[n]);
            if a.starts_with(b)||b.starts_with(a){ui.label(lang.text("Zwei getrennte Ordner wählen.","Select two separate folders."));return;}
            d.merge.offer(ui,lang,a,b,&d.photos);
            let sets=d.lists.get_or_insert_with(||difference(&d.photos,found,a,b));
            ui.horizontal_wrapped(|ui|{
                for (i,label) in [lang.text("Nur A","Only A"),lang.text("Beide","Both"),lang.text("Nur B","Only B")].iter().enumerate(){
                    ui.selectable_value(&mut d.tab,i,format!("{} · {}",label,sets[i].len()));
                }
            });
            let list=&sets[d.tab];
            ScrollArea::vertical().id_salt(("diff",d.tab)).show_rows(ui,25.,list.len(),|ui,r|{for i in r{ui.add(egui::Label::new(&list[i]).truncate()).on_hover_text(&list[i]);}});
        });
        if close {
            self.difference = None;
        }
        true
    }

    pub fn show_zoom(
        &mut self,
        ui: &mut egui::Ui,
        g: &Group,
        lang: Lang,
        unit: crate::settings::SizeUnitStyle,
    ) {
        if ui
            .button(lang.text("← Zur Gruppe", "← Back to group"))
            .clicked()
            || ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.zoom = None;
            return;
        }
        let z = self.zoom.as_mut().unwrap();
        ui.horizontal_wrapped(|ui| {
            for n in 0..2 {
                egui::ComboBox::from_id_salt(("compare", n))
                    .selected_text(format!(
                        "{} · {}",
                        if n == 0 { "A" } else { "B" },
                        z.indices[n] + 1
                    ))
                    .show_ui(ui, |ui| {
                        for (i, h) in g.photos.iter().enumerate() {
                            if i != z.indices[1 - n]
                                && ui
                                    .selectable_value(
                                        &mut z.indices[n],
                                        i,
                                        format!("{} · {}", i + 1, h.photo.path.display()),
                                    )
                                    .changed()
                            {
                                z.images = Default::default();
                            }
                        }
                    });
            }
            ui.add(egui::Slider::new(&mut z.scale, 1.0..=8.0).suffix("×"));
            if ui.button(lang.text("Einpassen", "Fit")).clicked() {
                z.scale = 1.;
                z.center = egui::pos2(0.5, 0.5);
            }
            ui.weak(lang.text(
                "Beide Bilder durch Ziehen verschieben",
                "Drag to pan both images",
            ));
        });
        z.images.visible(ui, usize::MAX, 0..2, |i| {
            g.photos[z.indices[i]].photo.path.clone()
        });
        let height = (ui.available_height() - 130.).max(140.);
        ui.columns(2, |cols| {
            for (i, col) in cols.iter_mut().enumerate() {
                let photo = &g.photos[z.indices[i]].photo;
                let (r, response) = col
                    .allocate_exact_size(Vec2::new(col.available_width(), height), Sense::drag());
                if let Some((tex, [w, h])) = z.images.images.get(&i) {
                    let size = Vec2::new(*w as f32, *h as f32);
                    let size = size * (r.width() / size.x).min(r.height() / size.y) * z.scale;
                    if response.dragged() {
                        z.center = (z.center - response.drag_delta() / size)
                            .clamp(egui::Pos2::ZERO, egui::pos2(1., 1.));
                    }
                    let area = egui::Rect::from_center_size(
                        r.center() + (egui::pos2(0.5, 0.5) - z.center) * size,
                        size,
                    );
                    col.painter_at(r).image(
                        tex.id(),
                        area,
                        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        Color32::WHITE,
                    );
                    col.strong(format!(
                        "{w}×{h} · {} · {}",
                        format_size_locale(photo.bytes, unit, lang),
                        format_date_locale(photo.mtime, lang)
                    ));
                } else if z.images.rx.is_none() {
                    col.label(lang.text("Keine Vorschau", "No preview"));
                }
                col.label(photo.path.display().to_string());
            }
        });
    }
}
pub(super) struct Zoom {
    indices: [usize; 2],
    scale: f32,
    center: egui::Pos2,
    images: Thumbs,
}
impl Default for Zoom {
    fn default() -> Self {
        Self {
            indices: [0, 1],
            scale: 1.,
            center: egui::pos2(0.5, 0.5),
            images: Default::default(),
        }
    }
}
pub(super) struct Difference {
    merge: merge::Merge,
    photos: Vec<Photo>,
    dirs: Vec<PathBuf>,
    selection: [usize; 2],
    tab: usize,
    lists: Option<[Vec<String>; 3]>,
}
impl Difference {
    fn new(photos: Vec<Photo>, root: PathBuf) -> Self {
        let dirs: Vec<_> = photos
            .iter()
            .flat_map(|p| {
                p.path
                    .ancestors()
                    .skip(1)
                    .take_while(|d| d.starts_with(&root))
            })
            .map(Path::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let dirs = if dirs.is_empty() { vec![root] } else { dirs };
        let a = usize::from(dirs.len() > 1);
        let b = dirs
            .iter()
            .position(|p| !p.starts_with(&dirs[a]) && !dirs[a].starts_with(p))
            .unwrap_or(a);
        Self {
            merge: Default::default(),
            photos,
            dirs,
            selection: [a, b],
            tab: 1,
            lists: None,
        }
    }
}
fn difference(photos: &[Photo], found: &Findings, a: &Path, b: &Path) -> [Vec<String>; 3] {
    let mut classes = HashMap::new();
    for g in &found.groups {
        for item in &g.photos {
            classes.insert(item.photo.id, g.photos[0].photo.id);
        }
    }
    let mut groups = std::collections::BTreeMap::new();
    for p in photos {
        let side = if p.path.starts_with(a) {
            0
        } else if p.path.starts_with(b) {
            1
        } else {
            continue;
        };
        let pair = groups
            .entry(classes.get(&p.id).unwrap_or(&p.id).0)
            .or_insert([None, None]);
        pair[side].get_or_insert(&p.path);
    }
    let mut result: [Vec<String>; 3] = Default::default();
    for pair in groups.values() {
        match pair {
            [Some(x), Some(y)] => result[1].push(format!("{} ↔ {}", x.display(), y.display())),
            [Some(x), None] => result[0].push(x.display().to_string()),
            [None, Some(y)] => result[2].push(y.display().to_string()),
            _ => {}
        }
    }
    for list in &mut result {
        list.sort();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn photo(n: u32, path: &str) -> Photo {
        Photo {
            id: NodeId(n),
            path: path.into(),
            bytes: 123,
            reclaimable_bytes: 123,
            mtime: 0,
            device: None,
        }
    }
    fn group(members: &[Photo]) -> Group {
        Group {
            photos: members
                .iter()
                .map(|p| similar::Hashed {
                    photo: p.clone(),
                    hash: 0,
                })
                .collect(),
        }
    }
    #[test]
    fn side_comparison_counts_contents_once_and_preserves_unique_photos() {
        let photos = vec![
            photo(1, "/A/1"),
            photo(2, "/A/2"),
            photo(3, "/A/3"),
            photo(4, "/B/dup"),
            photo(5, "/B/only"),
            photo(6, "/C/outside"),
        ];
        let f = Findings {
            groups: vec![group(&photos[..2]), group(&photos[2..4])],
            ..Default::default()
        };
        let r = difference(&photos, &f, Path::new("/A"), Path::new("/B"));
        assert_eq!(
            r,
            [
                vec!["/A/1".to_string()],
                vec!["/A/3 ↔ /B/dup".to_string()],
                vec!["/B/only".to_string()]
            ]
        );
    }
    #[test]
    fn changed_member_reopens_review_and_does_not_restore_marks() {
        let t = dirsize_core::temp_dir::TempDir::new().unwrap();
        let file = t.path().join("photo.jpg");
        std::fs::write(&file, b"first").unwrap();
        let g = group(&[photo(1, file.to_str().unwrap())]);
        let id = signature(&g);
        assert_ne!(id, 0);
        let saved = vec![format!("{} {id} 310 {id}", hash((t.path(), 100u32)))];
        let mut tools = Tools::default();
        let mut pos = 0;
        tools.load(vec![1, id], t.path(), 100, &mut pos, &saved);
        assert_eq!(pos, 1);
        assert_eq!(tools.tile, 310.);
        assert!(tools.checked.contains(&id));
        std::fs::write(file, b"second").unwrap();
        tools.load(vec![signature(&g)], t.path(), 100, &mut pos, &saved);
        assert!(tools.checked.is_empty());
    }
}
