use super::*;
use dirsize_core::{
    cleanup::{self, Finding, Risk, Rule},
    explain::managed_folder,
    snapshot::stamp,
};
use std::path::Path;

// Guided mode never expands a grant to an ancestor or imports an expert selection.
fn eligible(path: &Path, f: &Finding, rule: &Rule, ignored: &[PathBuf]) -> bool {
    f.node != NodeId::ROOT
        && f.risk == Risk::Low
        && rule.id != "trash"
        && !rule.is_custom()
        && !cleanup::safety::protected_path(path)
        && managed_folder(path).is_none()
        && !cleanup::overlaps_ignored(path, ignored)
}

fn explanation(rule: &Rule, f: &Finding, path: &Path, l: Lang) -> String {
    let de = l == Lang::De;
    if f.risk == Risk::Low && path.ends_with(".pytest_cache") {
        return l.text("Testergebnisse im Zwischenspeicher. Beim nächsten Test wird der Cache neu angelegt.","Cached test results. The next test run recreates this cache.").into();
    }
    if f.risk == Risk::Low && path.ends_with("var/cache/fontconfig") {
        return l.text("Zwischengespeicherte Schriftdaten. Beim nächsten Start kann das Laden länger dauern.","Cached font data. Loading fonts may take longer next time.").into();
    }
    if let Some(reason) = &f.installer_reason {
        return format!("{} · {}", reason.label(de), rule.warning(de));
    }
    rule.warning(de).into()
}

impl Guide {
    fn select(&mut self, store: &TreeStore, ids: &[NodeId]) -> std::io::Result<()> {
        let selected: HashMap<_, _> = ids
            .iter()
            .map(|&id| {
                let p = store.full_path(id);
                let meta = stamp(&p)?;
                let modified = meta
                    .modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |t| t.as_secs() as i64);
                if meta.link
                    || !store.get(id).is_some_and(|n| {
                        !n.is_deleted()
                            && !n.has_error()
                            && n.is_dir() == meta.dir
                            && (n.mtime_secs == 0 || n.mtime_secs == modified)
                    })
                {
                    return Err(std::io::Error::other(format!(
                        "Datei geändert / File changed: {}",
                        p.display()
                    )));
                }
                Ok((id, meta))
            })
            .collect::<std::io::Result<_>>()?;
        self.picks.extend(selected);
        self.recount(store);
        Ok(())
    }

    fn recount(&mut self, store: &TreeStore) {
        let ids = store.dedup_selection(&self.picks.keys().copied().collect::<Vec<_>>());
        self.estimate = store.reclaimable_sizes(&ids).into_iter().sum();
    }

    fn verified(
        &self,
        store: &TreeStore,
        allowed: &[&Finding],
    ) -> Option<(Vec<PathBuf>, Vec<Stamp>)> {
        if self.picks.is_empty()
            || self
                .scope
                .as_ref()
                .is_none_or(|(root, g)| root != store.root_path() || *g != store.generation())
        {
            return None;
        }
        let ids: Vec<_> = allowed
            .iter()
            .map(|f| f.node)
            .filter(|id| self.picks.contains_key(id))
            .collect();
        if ids.len() != self.picks.len() || store.dedup_selection(&ids) != ids {
            return None;
        }
        let mut paths = Vec::new();
        let mut stamps = Vec::new();
        for id in ids {
            let path = store.full_path(id);
            let old = self.picks.get(&id)?;
            if stamp(&path).ok().as_ref() != Some(old) {
                return None;
            }
            paths.push(path);
            stamps.push(old.clone());
        }
        Some((paths, stamps))
    }
}
impl DirectorySizeApp {
    pub(super) fn guide_review(&mut self, ui: &mut egui::Ui) {
        let l = self.settings.lang;
        let pal = self.palette;
        let de = l == Lang::De;
        let unit = self.settings.size_unit_style;
        let fmt = |b| format_size_locale(b, unit, l);
        if self.vm.last_scan_stopped() {
            ui.heading(l.text("Der Scan wurde gestoppt.", "The scan was stopped."));
            ui.label(l.text(
                "Für eine sichere Auswahl bitte vollständig scannen.",
                "Finish the scan before reviewing cleanup suggestions.",
            ));
            if ui.button(l.text("Erneut scannen", "Rescan")).clicked() {
                if let Some(root) = self.vm.store().map(|s| s.root_path().to_owned()) {
                    self.start_scan_with(root, false);
                }
            }
            return;
        }
        self.ensure_cleanup_cache();
        let (Some(cache), Some(store)) = (self.cleanup_cache.as_ref(), self.vm.store()) else {
            return;
        };
        if cache.downloads.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(l.text(
                    "Installationspakete werden geprüft …",
                    "Checking installers…",
                ));
            });
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return;
        }

        let mut low = Vec::new();
        let mut other = Vec::new();
        let now = cleanup::safety::now();
        for f in &cache.findings {
            let path = store.full_path(f.node);
            let rule = &cache.rules[f.rule];
            if !self.guide.area.complete(f.node)
                || f.risk == Risk::Protected
                || cleanup::overlaps_ignored(&path, &self.settings.cleanup_ignored)
                || f.age_days(now) < self.cleanup_min_age as i64
                || f.node == NodeId::ROOT
                || managed_folder(&path).is_some()
                || cleanup::safety::protected_path(&path)
            {
                continue;
            }
            if eligible(&path, f, rule, &self.settings.cleanup_ignored) {
                low.push(f);
            } else {
                other.push(f);
            }
        }
        let guide = &mut self.guide;
        let reviewing = guide.step == Step::Review;
        let count = guide.picks.len();
        let stale = low
            .iter()
            .filter(|f| guide.picks.contains_key(&f.node))
            .count()
            != count;
        let mut pick = Vec::new();
        let mut remove = None;
        let mut clear = false;
        let mut proceed = false;
        let mut expert = false;
        let mut back = false;
        let mut show_files = false;
        let mut inspect = None;
        let mut home = false;
        let mut switch = None;
        let narrow = ui.available_width() < 650.;
        let root = store.root_path();
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "{} · {}",
                    l.text("Gesamter Scan", "Entire scan"),
                    root.display()
                ))
                .color(pal.text_secondary),
            )
            .truncate(),
        )
        .on_hover_text(root.display().to_string());
        ui.add_space(8.);
        let height = (ui.available_height() - if narrow { 105. } else { 79. }).max(80.);
        let rows = ScrollArea::vertical()
            .id_salt(("guide-review", reviewing))
            .max_height(height)
            .auto_shrink([false, false]);
        if reviewing {
            let time = ui.input(|i| i.time);
            let elapsed = time - *guide.entered_review.get_or_insert(time);
            // Do not let a double click on the preceding page confirm a move.
            let armed = elapsed >= 0.45;
            if !armed {
                ui.ctx().request_repaint_after(Duration::from_millis(460));
            }
            rows.show(ui,|ui|{
                ui.horizontal_wrapped(|ui|{
                    ui.strong(RichText::new(format!("≈ {}",fmt(guide.estimate))).font(theme::title_font(34.)).color(pal.success));
                    ui.label(RichText::new(l.text("nach dem Leeren des Papierkorbs","after emptying the trash")).size(19.));
                });
                if count==0{
                    ui.label(l.text("Noch nichts ausgewählt. Markiere zuerst die Einträge, die du entfernen möchtest.","Nothing selected yet. Choose the items you want to remove first."));
                    return;
                }
                ui.label(l.text("Die Dateien bleiben zunächst im Papierkorb und belegen dort weiter Platz.","Your files will stay in the trash and still take up space until you empty it."));
                ui.add_space(18.);
                ui.label(RichText::new(format!("{} · {count}",l.text("Deine Auswahl","Your selection"))).size(18.).strong());
                for f in low.iter().filter(|f|guide.picks.contains_key(&f.node)){
                    let path=store.full_path(f.node);
                    ui.separator();
                    ui.horizontal_wrapped(|ui|{
                        let title=if path.ends_with(".pytest_cache"){l.text("Test-Cache","Test cache")}else{cache.rules[f.rule].label(de)};
                        ui.label(RichText::new(title).size(15.).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                            if ui.button(l.text("Abwählen","Deselect")).clicked(){remove=Some(f.node);}
                            ui.add_space(8.);
                            ui.label(RichText::new(fmt(f.bytes)).size(15.).strong());
                        });
                    });
                    ui.label(RichText::new(path.display().to_string()).color(pal.text_secondary));
                    ui.add_space(6.);
                }
                ui.separator();
                ui.add_space(12.);
                proceed=primary(ui,pal,l.text("Auswahl in den Papierkorb verschieben","Move selection to trash"),armed&&!stale&&remove.is_none()).clicked();
                ui.add_space(8.);
                ui.weak(l.text("Nur die angezeigten Einträge werden verschoben. Dateien mit mehreren Namen zählen einmal, wenn alle Namen ausgewählt sind.","Only listed paths will move. Shared files count once when all names are selected."));
            });
        } else {
            rows.show(ui,|ui|{
                let low_sum:u64=low.iter().map(|f|f.bytes).sum();
                ui.horizontal_wrapped(|ui|{
                    ui.label(RichText::new(l.text("Risikoarm","Low risk")).font(theme::title_font(24.)).color(pal.success));
                    ui.strong(format!("{} {} · ≈ {}",low.len(),l.text("Treffer","matches"),fmt(low_sum)));
                    let all_selected=count==low.len();
                    let action=if all_selected {l.text("Auswahl aufheben","Clear selection")} else {l.text("Alle risikoarmen auswählen","Select all low-risk items")};
                    if !low.is_empty() && ui.button(action).clicked(){
                        if all_selected {clear=true;} else {
                            pick.extend(low.iter().filter(|f|!guide.picks.contains_key(&f.node)).map(|f|f.node));
                        }
                    }
                });
                if low.is_empty(){
                    ui.label(l.text("In diesem Scan wurden keine risikoarmen Treffer gefunden. Große Dateien sind nicht automatisch entbehrlich.","No low-risk items found in this scan. Large files may still be important."));
                    ui.horizontal_wrapped(|ui|{
                        if ui.button(l.text("Größte Dateien ansehen","See largest files")).clicked(){show_files=true;}
                        if !platform::MAC_APP_STORE && cleanup::user_home().as_deref()!=Some(root) && ui.button(l.text("Persönlichen Ordner scannen","Scan home folder")).clicked(){home=true;}
                    });
                }else{
                    ui.label(l.text("Diese Daten lassen sich neu erzeugen. Prüfe die Pfade und wähle selbst aus.","These files can be regenerated. Review the paths and choose what to remove."));
                }
                for f in &low{
                    ui.add_space(8.);
                    let path=store.full_path(f.node);
                    let mut checked=guide.picks.contains_key(&f.node);
                    let rule=&cache.rules[f.rule];
                    egui::Frame::NONE.fill(if checked {pal.bg_row_selected}else{pal.bg_panel}).inner_margin(12).show(ui,|ui|{
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui|{
                            if ui.checkbox(&mut checked,RichText::new(path.strip_prefix(root).unwrap_or(&path).display().to_string()).strong().size(16.)).changed(){
                                if checked{pick.push(f.node);}else{remove=Some(f.node);}
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                                ui.label(RichText::new(fmt(f.bytes)).size(16.).strong());
                            });
                        });
                        ui.label(RichText::new(explanation(rule,f,&path,l)).color(pal.text_secondary));
                    });
                }
                ui.add_space(20.);
                if !other.is_empty(){
                    ui.horizontal_wrapped(|ui|{
                        ui.label(RichText::new(l.text("Selbst prüfen","Review individually")).font(theme::title_font(21.)).color(pal.accent));
                        ui.label(format!("{}",other.len()));
                    });
                    ui.label(l.text("Diese Einträge bleiben hier unangetastet. Über die Expertenansicht kannst du sie einzeln prüfen.","These items are left untouched here. You can inspect them individually in expert mode."));
                    for f in &other{
                        let path=store.full_path(f.node);
                        let rule=&cache.rules[f.rule];
                        ui.separator();
                        ui.horizontal_wrapped(|ui|{
                            if ui.selectable_label(guide.detail==Some(f.node),if guide.detail==Some(f.node){l.text("Weniger","Less")}else{l.text("Warum?","Why?")}).clicked(){
                                guide.detail=if guide.detail==Some(f.node){None}else{Some(f.node)};
                            }
                            ui.strong(fmt(f.bytes));
                            ui.label(path.strip_prefix(root).unwrap_or(&path).display().to_string());
                        });
                        if guide.detail==Some(f.node){
                            ui.label(rule.label(de));
                            ui.label(explanation(rule,f,&path,l));
                            if ui.button(l.text("Im Scan ansehen","Show in scan")).clicked(){inspect=Some(f.node);}
                        }
                    }
                }
                ui.add_space(10.);
                if ui.button(l.text("Alle Aufräumwerkzeuge öffnen","Open all cleanup tools")).clicked(){expert=true;}
            });
        }
        ui.add_space(7.);
        ui.separator();
        if stale {
            clear = true;
        }
        ui.horizontal_wrapped(|ui| {
            back = ui
                .add_sized([85., 35.], egui::Button::new(l.text("← Zurück", "← Back")))
                .clicked();
            if !reviewing {
                ui.strong(format!(
                    "{} {} · ≈ {}",
                    count,
                    l.text("ausgewählt", "selected"),
                    fmt(guide.estimate)
                ));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !reviewing || count == 0 {
                    let label = if reviewing {
                        l.text("Vorschläge ansehen", "See suggestions")
                    } else {
                        l.text("Auswahl prüfen  →", "Review selection  →")
                    };
                    if primary(ui, pal, label, reviewing || count > 0).clicked() {
                        switch = Some(if reviewing {
                            Step::Suggestions
                        } else {
                            Step::Review
                        });
                    }
                }
            });
        });
        if clear {
            guide.picks.clear();
            guide.estimate = 0;
        } else if let Some(id) = remove {
            guide.picks.remove(&id);
            guide.recount(store);
        } else if !pick.is_empty() {
            if let Err(e) = guide.select(store, &pick) {
                self.status_toast = Some((e.to_string(), true));
            }
        }
        if back {
            guide.step = if reviewing {
                Step::Suggestions
            } else {
                Step::Space
            };
        }
        if let Some(step) = switch {
            guide.entered_review = None;
            guide.step = step;
        }
        if proceed
            && !clear
            && remove.is_none()
            && !back
            && self.preview_modal.is_none()
            && !self.show_errors_modal
            && !self.update_dialog
        {
            if let Some((paths, stamps)) = guide.verified(store, &low).filter(|(paths, _)| {
                let activity = cleanup::safety::Activity::current();
                paths.iter().all(|p| !activity.busy(p))
            }) {
                self.queue_delete_paths(paths, stamps, DeleteMode::Trash, false);
                self.guide = Guide::default();
            } else {
                self.status_toast = Some((
                    l.text(
                        "Auswahl verändert. Bitte erneut scannen.",
                        "Selection changed. Rescan before proceeding.",
                    )
                    .into(),
                    true,
                ));
            }
        } else if expert {
            self.enter_expert(false);
            self.main_view = MainView::Cleanup;
        } else if home {
            if let Some(p) = cleanup::user_home() {
                self.start_scan(p);
            }
        } else if show_files {
            self.guide.step = Step::Space;
            self.guide.overview.files = true;
            self.navigate_to_dir(NodeId::ROOT, false);
        } else if let Some(id) = inspect {
            self.guide.step = Step::Space;
            self.guide.overview.files = false;
            if store.get(id).is_some_and(|n| n.is_dir()) {
                self.navigate_to_dir(id, false);
            } else {
                self.open_preview(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dirsize_core::temp_dir::TempDir;
    use std::fs;

    fn item(node: NodeId, risk: Risk) -> Finding {
        Finding {
            node,
            risk,
            installer_reason: None,
            rule: 0,
            bytes: 4096,
            last_modified: 0,
        }
    }

    #[test]
    fn only_low_risk_unprotected_suggestions_can_be_selected() {
        let rules = cleanup::builtin_rules();
        let cache = rules.iter().find(|r| r.id == "cachedir-tag").unwrap();
        let trash = rules.iter().find(|r| r.id == "trash").unwrap();
        let dir = TempDir::new().unwrap();
        let p = dir.path().join("cache");
        let f = item(NodeId(1), Risk::Low);
        assert!(eligible(&p, &f, cache, &[]));
        for risk in [Risk::Review, Risk::Rebuild, Risk::Protected] {
            assert!(!eligible(&p, &item(NodeId(1), risk), cache, &[]));
        }
        assert!(!eligible(&p, &item(NodeId::ROOT, Risk::Low), cache, &[]));
        assert!(!eligible(&p, &f, trash, &[]));
        assert!(!eligible(&p, &f, cache, &[p.join("keep")]));
        assert!(!eligible(&p.join(".git"), &f, cache, &[]));
    }

    #[test]
    fn approval_is_scoped_to_the_actual_selection_and_current_scan() {
        let d = TempDir::new().unwrap();
        let a = d.path().join("first");
        let b = d.path().join("second");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let store = dirsize_scanner::scan_path(d.path(), &Default::default())
            .unwrap()
            .store;
        let x = item(store.find_node_by_path(&a).unwrap(), Risk::Low);
        let y = item(store.find_node_by_path(&b).unwrap(), Risk::Low);
        let all = [&x, &y];
        let mut guide = Guide {
            scope: Some((store.root_path().to_owned(), store.generation())),
            ..Default::default()
        };
        assert!(guide.verified(&store, &all).is_none());
        guide.select(&store, &[x.node, y.node]).unwrap();
        assert!(guide.verified(&store, &[&x]).is_none());
        guide.picks.remove(&x.node);
        guide.recount(&store);
        assert_eq!(guide.estimate, store.get(y.node).unwrap().allocated_size);
        assert_eq!(
            guide.verified(&store, &all).unwrap().0.as_slice(),
            std::slice::from_ref(&b)
        );
        let prior = guide.scope.take();
        assert!(guide.verified(&store, &all).is_none());
        guide.scope = prior;
        fs::rename(&b, d.path().join("old")).unwrap();
        fs::create_dir(&b).unwrap();
        assert!(guide.verified(&store, &all).is_none());
    }
}
