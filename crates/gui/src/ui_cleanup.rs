//! Aufräumen-Ansicht: zeigt die Aufräum-Funde des Scans gruppiert nach Regel, mit Vormerken
//! (Sammelkorb), Altersfilter und den Regeln in den Einstellungen.

use super::*;
use basket::BasketMark;
use dirsize_core::cleanup::{self, Category, CustomRule, Finding, Rule};
use dirsize_core::explain::managed_folder;
use dirsize_core::TreeStore;
use std::time::{SystemTime, UNIX_EPOCH};

/// Funde eines Scans; gültig, solange Wurzel, Baum-Generation und Regeln gleich bleiben.
pub(super) struct CleanupCache {
    key: (PathBuf, u64, String),
    rules: Vec<Rule>,
    findings: Vec<Finding>,
    downloads: Option<
        std::sync::mpsc::Receiver<std::collections::HashMap<NodeId, cleanup::InstallerReason>>,
    >,
    #[cfg(windows)]
    recycle_bytes: Option<u64>,
    elapsed: Duration,
}

/// Eingabefelder für eine neue eigene Regel.
#[derive(Default)]
pub(super) struct RuleForm {
    pattern: String,
    sibling: String,
    min_age_days: String,
    min_mb: String,
}

fn t(de: bool, de_text: &'static str, en_text: &'static str) -> &'static str {
    if de {
        de_text
    } else {
        en_text
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn rules_from(settings: &AppSettings) -> Vec<Rule> {
    cleanup::active_rules(&settings.cleanup_disabled, &settings.cleanup_rules)
}

fn rules_key(settings: &AppSettings) -> String {
    let mut k = format!(
        "{}:{}",
        settings.hide_managed_cleanup,
        settings.cleanup_disabled.join(",")
    );
    for r in &settings.cleanup_rules {
        k.push(';');
        k.push_str(&r.to_config_value());
    }
    k
}

/// Hinweise für die Lösch-Rückfrage: eine Zeile je erkannter Regel.
pub(super) fn delete_warnings(
    store: &TreeStore,
    ids: &[NodeId],
    settings: &AppSettings,
) -> Vec<String> {
    let de = settings.lang == Lang::De;
    let rules = rules_from(settings);
    let home = cleanup::user_home();
    let mut seen: Vec<usize> = Vec::new();
    let mut counts: Vec<usize> = Vec::new();
    for &id in ids {
        if let Some(ri) = cleanup::classify(store, id, &rules, home.as_deref()) {
            match seen.iter().position(|&s| s == ri) {
                Some(i) => counts[i] += 1,
                None => {
                    seen.push(ri);
                    counts.push(1);
                }
            }
        }
    }
    let mut warnings: Vec<String> = seen
        .iter()
        .zip(counts)
        .map(|(&ri, n)| {
            let rule = &rules[ri];
            if n > 1 {
                format!("{n}× {}", rule.warning(de))
            } else {
                rule.warning(de).to_string()
            }
        })
        .collect();
    for &id in ids {
        if let Some(kind) = managed_folder(&store.full_path(id)) {
            let warning = kind.warning(de).to_string();
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
    }
    warnings
}

fn days_label(days: i64, de: bool) -> String {
    match (days, de) {
        (0, true) => "heute".into(),
        (0, false) => "today".into(),
        (1, true) => "vor 1 Tag".into(),
        (1, false) => "1 day ago".into(),
        (d, true) => format!("vor {d} Tagen"),
        (d, false) => format!("{d} days ago"),
    }
}

impl DirectorySizeApp {
    fn ensure_cleanup_cache(&mut self) {
        let Some(store) = self.vm.store() else {
            self.cleanup_cache = None;
            return;
        };
        let key = (
            store.root_path().to_path_buf(),
            store.generation(),
            rules_key(&self.settings),
        );
        let home = cleanup::user_home();
        let fresh = self.cleanup_cache.as_ref().is_none_or(|c| c.key != key);
        if fresh {
            let rules = rules_from(&self.settings);
            let candidates = cleanup::DownloadCandidates::collect(store, &rules, home.as_deref());
            let downloads = if candidates.is_empty() {
                None
            } else {
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(candidates.inspect());
                });
                Some(rx)
            };
            self.cleanup_cache = Some(CleanupCache {
                key,
                rules,
                findings: Vec::new(),
                #[cfg(windows)]
                recycle_bytes: crate::platform::recycle_bin_size(store.root_path()),
                elapsed: Duration::ZERO,
                downloads,
            });
        }
        let cache = self.cleanup_cache.as_mut().unwrap();
        let evidence = if let Some(rx) = &cache.downloads {
            match rx.try_recv() {
                Ok(results) => results,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Default::default(),
            }
        } else if fresh {
            Default::default()
        } else {
            return;
        };
        cache.downloads = None;
        let started = std::time::Instant::now();
        cache.findings = cleanup::find_with_downloads(
            store,
            &cache.rules,
            home.as_deref(),
            now_secs(),
            evidence,
        );
        if self.settings.hide_managed_cleanup {
            cache
                .findings
                .retain(|f| managed_folder(&store.full_path(f.node)).is_none());
        }
        cache.elapsed = started.elapsed();
    }

    pub(super) fn show_cleanup_view(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let de = self.settings.lang == Lang::De;
        if self.vm.is_busy() {
            ui.label(
                RichText::new(t(
                    de,
                    "Der Scan läuft noch. Die Aufräum-Vorschläge erscheinen, sobald er fertig ist.",
                    "The scan is still running. Cleanup suggestions appear once it is done.",
                ))
                .color(pal.text_muted),
            );
            return;
        }
        self.ensure_cleanup_cache();
        let Some(cache) = self.cleanup_cache.as_ref() else {
            return;
        };
        let Some(store) = self.vm.store() else {
            return;
        };
        if cache.downloads.is_some() {
            ui.label(t(
                de,
                "Installationspakete werden geprüft …",
                "Checking installer packages…",
            ));
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return;
        }
        let now = now_secs();
        let min_age = self.cleanup_min_age as i64;
        let visible: Vec<&Finding> = cache
            .findings
            .iter()
            .filter(|f| {
                if cache.rules[f.rule].id == "trash" {
                    min_age == 0
                } else {
                    f.age_days(now) >= min_age
                }
            })
            .collect();
        #[cfg(windows)]
        let recycle_bytes = cache.recycle_bytes.filter(|bytes| {
            *bytes > 0 && min_age == 0 && cache.rules.iter().any(|r| r.id == "trash")
        });
        #[cfg(not(windows))]
        let recycle_bytes: Option<u64> = None;
        let total: u64 = visible.iter().map(|f| f.bytes).sum::<u64>() + recycle_bytes.unwrap_or(0);
        let count = visible.len() + usize::from(recycle_bytes.is_some());

        // Gruppen nach Regel-Kennung, in Reihenfolge der Kategorie, darin nach Größe.
        let mut groups: Vec<(String, Category, usize, Vec<&Finding>)> = Vec::new();
        for f in &visible {
            let rule = &cache.rules[f.rule];
            match groups.iter_mut().find(|g| g.0 == rule.id) {
                Some(g) => g.3.push(f),
                None => groups.push((rule.id.clone(), rule.category, f.rule, vec![*f])),
            }
        }
        let cat_order = |c: Category| match c {
            Category::Build => 0,
            Category::Dependencies => 1,
            Category::Cache => 2,
            Category::Leftovers => 3,
            Category::Custom => 4,
        };
        groups.sort_by_key(|g| {
            (
                cat_order(g.1),
                std::cmp::Reverse(g.3.iter().map(|f| f.bytes).sum::<u64>()),
            )
        });

        let mut toggle: Option<Vec<NodeId>> = None;
        let mut reveal: Option<NodeId> = None;
        let mut new_min_age = self.cleanup_min_age;
        let unit = self.settings.size_unit_style;
        let lang = self.settings.lang;
        let fmt = |b: u64| format_size_locale(b, unit, lang);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} {} · {}",
                    count,
                    t(de, "Vorschläge", "suggestions"),
                    fmt(total)
                ))
                .size(15.0)
                .strong()
                .color(pal.text_primary),
            );
            ui.label(
                RichText::new(format!(
                    "{} {} ({:.0} ms)",
                    t(de, "im Scan von", "in the scan of"),
                    store.root_path().display(),
                    cache.elapsed.as_secs_f64() * 1000.0
                ))
                .size(11.5)
                .color(pal.text_muted),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(t(
                de,
                "Unverändert seit mindestens:",
                "Unchanged for at least:",
            ));
            for d in [0u32, 7, 30, 90, 180] {
                let lbl = if d == 0 {
                    t(de, "egal", "any").to_string()
                } else {
                    format!("{d} {}", t(de, "Tagen", "days"))
                };
                ui.radio_value(&mut new_min_age, d, lbl);
            }
        });
        ui.label(
            RichText::new(t(
                de,
                "Vorschläge, kein automatisches Löschen: vormerken, prüfen, dann im Löschkorb löschen. Gefunden wird nur, was im aktuellen Scan liegt; für Caches den Benutzerordner scannen.",
                "Suggestions only, nothing is deleted automatically: mark, review, then delete from the basket. Only items inside the current scan are found; scan your home folder for caches.",
            ))
            .size(11.5)
            .color(pal.text_muted),
        );
        ui.separator();

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(bytes) = recycle_bytes {
                    ui.horizontal(|ui|{
                        ui.label(format!("{} · {}",t(de,"Systempapierkorb","System Recycle Bin"), fmt(bytes)));
                        if ui.button(t(de,"Papierkorb öffnen","Open Recycle Bin")).clicked() {
                            if let Err(e)=crate::platform::open_system_trash() {self.status_toast=Some((e,true));}
                        }
                    });
                }
                if count == 0 {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(t(
                            de,
                            "Nichts gefunden. Mit einem kleineren Altersfilter oder einem größeren Scan (z. B. Benutzerordner) erscheinen eventuell Vorschläge.",
                            "Nothing found. A lower age filter or a larger scan (e.g. your home folder) may show suggestions.",
                        ))
                        .color(pal.text_muted),
                    );
                    return;
                }
                for (gid, cat, ri, items) in &groups {
                    let rule = &cache.rules[*ri];
                    // Leave disposal and recovery of trashed files to the system trash UI.
                    if gid == "trash" {
                        ui.horizontal(|ui| {
                            ui.label(format!("{} · {}", rule.label(de), fmt(items.iter().map(|f| f.bytes).sum())));
                            if ui.button(t(de, "Papierkorb öffnen", "Open Trash")).clicked() {
                                if let Err(e) = crate::platform::open_system_trash() { self.status_toast = Some((e, true)); }
                            }
                        });
                        continue;
                    }
                    let group_bytes: u64 = items.iter().map(|f| f.bytes).sum();
                    let ids: Vec<NodeId> = items.iter().map(|f| f.node).collect();
                    let marks: Vec<BasketMark> = ids
                        .iter()
                        .map(|&id| self.basket.mark(&store.full_path(id)))
                        .collect();
                    let all_marked = marks.iter().all(|m| *m != BasketMark::None);

                    egui::Frame::NONE
                        .fill(pal.bg_panel)
                        .stroke(Stroke::new(1.0, pal.border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(rule.label(de))
                                        .strong()
                                        .size(13.5)
                                        .color(pal.text_primary),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {} · {}",
                                        cat.label(de),
                                        items.len(),
                                        fmt(group_bytes)
                                    ))
                                    .size(12.0)
                                    .color(pal.text_secondary),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let lbl = if all_marked {
                                        t(de, "Vormerkungen aufheben", "Unmark all")
                                    } else {
                                        t(de, "Alle vormerken", "Mark all")
                                    };
                                    if ui.button(lbl).clicked() {
                                        let todo: Vec<NodeId> = if all_marked {
                                            ids.clone()
                                        } else {
                                            ids.iter()
                                                .zip(&marks)
                                                .filter(|(_, m)| **m == BasketMark::None)
                                                .map(|(id, _)| *id)
                                                .collect()
                                        };
                                        toggle = Some(todo);
                                    }
                                });
                            });
                            ui.label(
                                RichText::new(rule.warning(de))
                                    .size(11.5)
                                    .color(if gid == "rust-target" || rule.is_custom() {
                                        pal.danger
                                    } else {
                                        pal.text_muted
                                    }),
                            );
                            ui.add_space(4.0);
                            for (f, mark) in items.iter().zip(&marks) {
                                let path = store.full_path(f.node);
                                ui.horizontal(|ui| {
                                    let mut checked = *mark != BasketMark::None;
                                    if ui
                                        .add_enabled(
                                            *mark != BasketMark::Covered,
                                            egui::Checkbox::without_text(&mut checked),
                                        )
                                        .on_hover_text(lang.strings().basket_mark_tip)
                                        .changed()
                                    {
                                        toggle = Some(vec![f.node]);
                                    }
                                    ui.label(
                                        RichText::new(format!("{:>10}", fmt(f.bytes)))
                                            .monospace()
                                            .size(12.5)
                                            .color(pal.text_primary),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{:>14}",
                                            days_label(f.age_days(now), de)
                                        ))
                                        .monospace()
                                        .size(11.5)
                                        .color(pal.text_muted),
                                    );
                                    if let Some(kind) = managed_folder(&path) {
                                        ui.colored_label(pal.accent, kind.label(de)).on_hover_text(kind.warning(de));
                                    }
                                    if ui
                                        .add(
                                            egui::Label::new(
                                                RichText::new(path.to_string_lossy().as_ref())
                                                    .size(12.5)
                                                    .color(pal.text_secondary),
                                            )
                                            .truncate()
                                            .sense(Sense::click()),
                                        )
                                        .on_hover_text(t(
                                            de,
                                            "In der Ordneransicht zeigen",
                                            "Show in the folder view",
                                        ))
                                        .clicked()
                                    {
                                        reveal = Some(f.node);
                                    }
                                });
                                if let Some(reason) = &f.installer_reason {
                                    ui.label(RichText::new(reason.label(de)).size(12.0).color(pal.text_secondary));
                                }
                            }
                        });
                    ui.add_space(8.0);
                }
            });

        self.cleanup_min_age = new_min_age;
        if let Some(ids) = toggle {
            self.toggle_basket_nodes(&ids);
        }
        if let Some(id) = reveal {
            if let Some(parent) = self
                .vm
                .store()
                .and_then(|s| s.get(id))
                .map(|n| n.parent)
                .filter(|p| p.is_some())
            {
                self.navigate_to_dir(parent, true);
            }
            self.select_single(id);
            self.kbd_scroll = true;
            self.main_view = MainView::Details;
        }
    }

    /// Einstellungs-Karte „Aufräumen“: eingebaute Regeln an/aus, eigene Regeln.
    /// Liefert `true`, wenn sich etwas geändert hat.
    pub(super) fn show_cleanup_settings_card(&mut self, ui: &mut egui::Ui) -> bool {
        let pal = self.palette;
        let de = self.settings.lang == Lang::De;
        let mut changed = false;
        let mut remove: Option<usize> = None;
        let mut add: Option<CustomRule> = None;
        let mut form_error: Option<&'static str> = None;

        ui_settings::settings_card(ui, pal, t(de, "Aufräumen", "Cleanup"), |ui| {
            ui.label(
                RichText::new(t(
                    de,
                    "Welche Vorschläge die Aufräumen-Ansicht macht. Gelöscht wird nie automatisch.",
                    "Which suggestions the Cleanup view makes. Nothing is ever deleted automatically.",
                ))
                .size(11.5)
                .color(pal.text_muted),
            );
            ui.add_space(4.0);
            if ui.checkbox(&mut self.settings.hide_managed_cleanup, t(de, "System- und Programmordner aus Vorschlägen und Löschkorb ausnehmen", "Exclude system and application folders from suggestions and the basket"))
                .on_hover_text(t(de, "Gilt auch für Inhalte. Bereits gesammelte betroffene Einträge werden aus dem Korb genommen.", "Includes their contents. Enabling this removes matching items from the basket.")).changed() {
                changed = true;
                if self.settings.hide_managed_cleanup { self.basket.retain(|e| managed_folder(&e.path).is_none()); }
            }
            let rules = cleanup::builtin_rules();
            let mut shown = HashSet::new();
            let (developer, general): (Vec<_>, Vec<_>) = rules
                .iter()
                .filter(|r| shown.insert(r.id.as_str()))
                .partition(|r| {
                    matches!(r.category, Category::Build | Category::Dependencies)
                        || r.id == "package-caches"
                });
            let mut checkbox = |ui: &mut egui::Ui, rule: &Rule| {
                let mut on = !self.settings.cleanup_disabled.contains(&rule.id);
                if ui.checkbox(&mut on, rule.label(de)).changed() {
                    if on {
                        self.settings.cleanup_disabled.retain(|d| d != &rule.id);
                    } else {
                        self.settings.cleanup_disabled.push(rule.id.clone());
                    }
                    changed = true;
                }
            };
            for rule in general {
                checkbox(ui, rule);
            }
            ui.collapsing(t(de, "Entwicklerregeln", "Developer rules"), |ui| {
                for rule in developer {
                    checkbox(ui, rule);
                }
            });
            ui.add_space(8.0);
            ui.label(RichText::new(t(de, "Eigene Regeln", "Your rules")).strong());
            ui.label(
                RichText::new(t(
                    de,
                    "Name des Ordners oder der Datei (* und ? erlaubt), optional eine Datei, die daneben liegen muss (z. B. Cargo.toml), Mindestalter in Tagen und Mindestgröße in MB.",
                    "Name of the folder or file (* and ? allowed), optionally a file that must sit next to it (e.g. Cargo.toml), minimum age in days and minimum size in MB.",
                ))
                .size(11.5)
                .color(pal.text_muted),
            );
            for (i, r) in self.settings.cleanup_rules.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new("×").color(pal.danger).strong())
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    let sib = r
                        .sibling
                        .as_deref()
                        .map(|s| format!(" + {s}"))
                        .unwrap_or_default();
                    ui.label(
                        RichText::new(format!(
                            "{}{sib} · ≥ {} {} · ≥ {} MB",
                            r.pattern,
                            r.min_age_days,
                            t(de, "Tage", "days"),
                            r.min_mb
                        ))
                        .monospace()
                        .size(12.0),
                    );
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.cleanup_form.pattern)
                        .desired_width(140.0)
                        .hint_text(t(de, "Name, z. B. dist", "name, e.g. dist")),
                );
                ui.add(
                    TextEdit::singleline(&mut self.cleanup_form.sibling)
                        .desired_width(140.0)
                        .hint_text(t(de, "Datei daneben (optional)", "file next to it (optional)")),
                );
                ui.add(
                    TextEdit::singleline(&mut self.cleanup_form.min_age_days)
                        .desired_width(60.0)
                        .hint_text(t(de, "Tage", "days")),
                );
                ui.add(
                    TextEdit::singleline(&mut self.cleanup_form.min_mb)
                        .desired_width(60.0)
                        .hint_text("MB"),
                );
                if ui.button(t(de, "+ Regel", "+ Rule")).clicked() {
                    let pattern = self.cleanup_form.pattern.trim().to_string();
                    let age = self.cleanup_form.min_age_days.trim();
                    let mb = self.cleanup_form.min_mb.trim();
                    let age_ok = age.is_empty() || age.parse::<u32>().is_ok();
                    let mb_ok = mb.is_empty() || mb.parse::<u64>().is_ok();
                    if !cleanup::is_safe_pattern(&pattern) {
                        form_error = Some(t(
                            de,
                            "Bitte einen Namen angeben, der nicht nur aus * und ? besteht und keinen Pfad enthält.",
                            "Enter a name that is not only * and ? and contains no path.",
                        ));
                    } else if !age_ok || !mb_ok {
                        form_error = Some(t(
                            de,
                            "Tage und MB bitte als ganze Zahlen.",
                            "Days and MB must be whole numbers.",
                        ));
                    } else {
                        add = Some(CustomRule {
                            pattern,
                            sibling: Some(self.cleanup_form.sibling.trim().to_string())
                                .filter(|s| !s.is_empty()),
                            min_age_days: age.parse().unwrap_or(0),
                            min_mb: mb.parse().unwrap_or(0),
                        });
                    }
                }
            });
            if let Some(e) = form_error {
                ui.label(RichText::new(e).color(pal.danger).size(11.5));
            }
        });

        if let Some(i) = remove {
            self.settings.cleanup_rules.remove(i);
            changed = true;
        }
        if let Some(r) = add {
            self.settings.cleanup_rules.push(r);
            self.cleanup_form = RuleForm::default();
            changed = true;
        }
        changed
    }
}
