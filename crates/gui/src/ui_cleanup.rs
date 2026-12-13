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
    pub(super) rules: Vec<Rule>,
    pub(super) findings: Vec<Finding>,
    pub(super) downloads: Option<
        std::sync::mpsc::Receiver<std::collections::HashMap<NodeId, cleanup::InstallerReason>>,
    >,
    #[cfg(windows)]
    recycle_bytes: Option<u64>,
    elapsed: Duration,
}

/// Eingabefelder für eine neue eigene Regel.
#[derive(Default)]
pub(super) struct RuleForm {
    profile_name: String,
    delta: Option<(i64, i128)>,
    active: Option<crate::settings::CleanupProfile>,
    previous: std::collections::HashMap<(PathBuf, String), (usize, u64, u64)>,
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
    pub(super) fn ensure_cleanup_cache(&mut self) {
        let Some(store) = self.vm.store() else {
            self.cleanup_cache = None;
            return;
        };
        let profile = self.cleanup_form.active.as_ref();
        let key = (
            store.root_path().to_path_buf(),
            store.generation(),
            format!("{} · {:?}", rules_key(&self.settings), profile),
        );
        let home = cleanup::user_home();
        let fresh = self.cleanup_cache.as_ref().is_none_or(|c| c.key != key);
        if fresh {
            let rules = if let Some(p) = profile {
                let custom = p
                    .custom
                    .iter()
                    .filter_map(|s| CustomRule::from_config_value(s))
                    .collect::<Vec<_>>();
                cleanup::active_rules(&p.disabled, &custom)
            } else {
                rules_from(&self.settings)
            };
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
        if self.settings.hide_managed_cleanup || profile.is_some_and(|p| p.hide_managed) {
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
        self.agent.show(
            ui,
            self.vm.store().map(|s| s.full_path(self.nav_dir)),
            self.settings.lang,
        );
        self.cleanup_profiles_ui(ui);
        self.show_cleanup_history(ui);
        if self.cleanup_form.active.is_none() {
            let mut rust = !self
                .settings
                .cleanup_disabled
                .iter()
                .any(|id| id == "rust-target");
            if ui
                .checkbox(
                    &mut rust,
                    t(
                        de,
                        "Rust-Compiler-Caches prüfen",
                        "Check Rust compiler caches",
                    ),
                )
                .changed()
            {
                self.settings
                    .cleanup_disabled
                    .retain(|id| id != "rust-target");
                if !rust {
                    self.settings.cleanup_disabled.push("rust-target".into());
                }
                self.save_settings();
            }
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
                !cleanup::overlaps_ignored(&store.full_path(f.node), &self.settings.cleanup_ignored)
            })
            .filter(|f| {
                if cache.rules[f.rule].id == "trash" {
                    min_age == 0
                } else {
                    f.age_days(now) >= min_age
                }
            })
            .collect();
        self.agent.direct.show(
            ui,
            self.settings.lang,
            store,
            &visible,
            &cache.rules,
            &store.full_path(self.nav_dir),
        );
        #[cfg(windows)]
        let recycle_bytes = cache.recycle_bytes.filter(|bytes| {
            *bytes > 0 && min_age == 0 && cache.rules.iter().any(|r| r.id == "trash")
        });
        #[cfg(not(windows))]
        let recycle_bytes: Option<u64> = None;
        let total: u64 = visible.iter().map(|f| f.bytes).chain(recycle_bytes).sum();
        let count = visible.len() + usize::from(recycle_bytes.is_some());

        if let Some(profile) = &self.cleanup_form.active {
            let key = (store.root_path().to_owned(), profile.name.clone());
            let last = self
                .cleanup_form
                .previous
                .entry(key)
                .or_insert((count, total, 0));
            if last.2 != store.generation() {
                self.cleanup_form.delta = Some((
                    count as i64 - last.0 as i64,
                    i128::from(total) - i128::from(last.1),
                ));
                *last = (count, total, store.generation());
            }
            if let Some((n, bytes)) = self.cleanup_form.delta {
                ui.label(format!(
                    "{} · {n:+} {} · {}{}",
                    profile.name,
                    t(de, "Treffer", "matches"),
                    if bytes < 0 { "−" } else { "+" },
                    self.fmt_size(bytes.unsigned_abs() as u64)
                ));
            }
        }
        let safe_bytes: u64 = visible
            .iter()
            .filter(|f| f.risk == cleanup::Risk::Low)
            .map(|f| f.bytes)
            .sum();
        // Gruppen nach Regel-Kennung, in Reihenfolge der Kategorie, darin nach Größe.
        let mut groups: Vec<(String, Category, usize, Vec<&Finding>)> = Vec::new();
        for f in &visible {
            let rule = &cache.rules[f.rule];
            match groups
                .iter_mut()
                .find(|g| g.0 == rule.id && g.3[0].risk == f.risk)
            {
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
                g.3[0].risk,
                cat_order(g.1),
                std::cmp::Reverse(g.3.iter().map(|f| f.bytes).sum::<u64>()),
            )
        });

        let mut ignore = None;
        let mut toggle: Option<Vec<NodeId>> = None;
        let mut reveal: Option<NodeId> = None;
        let mut new_min_age = self.cleanup_min_age;
        let unit = self.settings.size_unit_style;
        let lang = self.settings.lang;
        let fmt = |b: u64| format_size_locale(b, unit, lang);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} {} · ≈ {} {}",
                    count,
                    t(de, "Vorschläge", "suggestions"),
                    fmt(total),
                    t(de, "freigebbar", "reclaimable")
                ))
                .size(15.0)
                .strong()
                .color(pal.text_primary),
            );
            ui.colored_label(
                pal.success,
                format!("{} · {}", t(de, "Risikoarm", "Low risk"), fmt(safe_bytes)),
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
                "Jeder Vorschlag wird einzeln geschätzt. Der Löschkorb berücksichtigt gemeinsame Dateien der gesamten Auswahl. Platz wird erst nach dem endgültigen Löschen frei.",
                "Each estimate covers one suggestion. The basket accounts for shared files across the selection. Space is reclaimed after permanent deletion.",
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
                    let risk=items[0].risk;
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
                                ui.colored_label(if risk==cleanup::Risk::Low{pal.success}else{pal.accent},risk.label(de));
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
                                    if risk!=cleanup::Risk::Low && !all_marked {
                                        ui.weak(t(de,"Nur einzeln auswählen","Select individually"));
                                    } else if ui.button(lbl).clicked() {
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
                            if gid=="rust-target" && risk==cleanup::Risk::Rebuild{
                                ui.colored_label(pal.accent,t(de,"In den letzten 24 Stunden geändert. Erst nach Abschluss der Entwicklung aufräumen.","Modified within 24 hours. Wait for development to finish."));
                            }
                            ui.label(
                                RichText::new(rule.warning(de))
                                    .size(11.5)
                                    .color(if rule.is_custom() {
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
                                    if ui.small_button(t(de,"Warum?","Why?")).on_hover_ui(|ui|{
                                        ui.strong(rule.label(de));
                                        ui.label(rule.warning(de));
                                    }).clicked() {ui.data_mut(|d|{let key=egui::Id::unique(("why",f.node));let old=d.get_temp::<bool>(key).unwrap_or(false);d.insert_temp(key,!old);});}
                                    if ui.small_button(t(de,"Nie vorschlagen","Never suggest")).clicked(){ignore=Some(path.clone());}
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
                                if ui.data(|d|d.get_temp::<bool>(egui::Id::unique(("why",f.node))).unwrap_or(false)){
                                    ui.label(path.display().to_string());
                                    if let Some(e)=dirsize_core::explain::explain_path(&path,de){ui.strong(e.what);ui.label(e.how);}
                                    ui.label(rule.warning(de));
                                }
                                if let Some(reason) = &f.installer_reason {
                                    ui.label(RichText::new(reason.label(de)).size(12.0).color(pal.text_secondary));
                                }
                            }
                        });
                    ui.add_space(8.0);
                }
            });

        if let Some(path) = ignore {
            self.never_suggest(path);
        }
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
            if ui.checkbox(&mut self.settings.hide_managed_cleanup, t(de, "System- und Programmordner in der einfachen Ansicht, den Vorschlägen und im Löschkorb ausblenden", "Hide system and application folders in simple view, suggestions and the basket"))
                .on_hover_text(t(de, "Gilt auch für Inhalte. Bereits gesammelte betroffene Einträge werden aus dem Korb genommen.", "Includes their contents. Enabling this removes matching items from the basket.")).changed() {
                changed = true;
                if self.settings.hide_managed_cleanup { self.basket.retain(|e| managed_folder(&e.path).is_none()); self.basket_sync_key=None; }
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

impl DirectorySizeApp {
    pub(super) fn never_suggest(&mut self, path: PathBuf) {
        if path.to_str().is_none() || !path.is_absolute() {
            self.status_toast = Some((
                self.settings
                    .lang
                    .text("Pfad nicht speicherbar", "Cannot save this path")
                    .into(),
                true,
            ));
            return;
        }
        if !self.settings.cleanup_ignored.contains(&path) {
            self.settings.cleanup_ignored.push(path.clone());
        }
        self.basket
            .retain(|entry| !cleanup::overlaps_ignored(&entry.path, std::slice::from_ref(&path)));
        self.basket_sync_key = None;
        self.save_settings();
    }

    fn cleanup_profiles_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let mut save = false;
        if let Some(p) = &self.cleanup_form.active {
            if ui
                .button(format!(
                    "{} · {} ×",
                    lang.text("Profil beenden", "Exit profile"),
                    p.name
                ))
                .clicked()
            {
                self.cleanup_form.active = None;
                self.cleanup_cache = None;
                self.cleanup_min_age = 0;
            }
        }
        ui.collapsing(format!("{} ({}) · {} ({})",lang.text("Ausnahmen","Exceptions"),self.settings.cleanup_ignored.len(),lang.text("Profile","Profiles"),self.settings.cleanup_profiles.len()),|ui|{
            ui.weak(lang.text("Ausnahmen gelten für diesen Pfad und Unterordner. Profile speichern Alter, Regeln und Systemordnerfilter. Laden startet einen neuen Scan.","Exceptions cover this path and descendants. Profiles save age, rules and system folder filter. Loading rescans."));
            let mut drop=None;
            ScrollArea::vertical().id_salt("cleanup-exceptions").max_height(100.).show(ui,|ui|{
                for (i,p) in self.settings.cleanup_ignored.iter().enumerate(){ui.horizontal_wrapped(|ui|{
                    if ui.small_button(lang.text("Zulassen","Allow")).clicked(){drop=Some(i);}
                    ui.label(p.display().to_string());
                });}
            });
            if let Some(i)=drop{self.settings.cleanup_ignored.remove(i);save=true;}
            ui.horizontal_wrapped(|ui|{
                let name=&mut self.cleanup_form.profile_name;
                ui.add(TextEdit::singleline(name).hint_text(lang.text("Profilname","Profile name")));
                if ui.add_enabled(!name.trim().is_empty()&&!self.settings.cleanup_profiles.iter().any(|p|p.name==name.trim()),egui::Button::new(lang.text("Profil speichern","Save profile"))).clicked(){
                    self.settings.cleanup_profiles.push(crate::settings::CleanupProfile{name:name.trim().into(),days:self.cleanup_min_age,disabled:self.settings.cleanup_disabled.clone(),hide_managed:self.settings.hide_managed_cleanup,custom:self.settings.cleanup_rules.iter().map(|r|r.to_config_value()).collect()});
                    name.clear();save=true;
                }
            });
            let mut load=None;
            let mut remove=None;
            for (i,p) in self.settings.cleanup_profiles.iter().enumerate(){
                ui.horizontal_wrapped(|ui|{
                    ui.strong(&p.name);
                    ui.label(format!("{} {} · {} {}",p.days,lang.text("Tage","days"),p.disabled.len(),lang.text("Regeln aus","rules off")));
                    if ui.button(lang.text("Neu prüfen","Rescan")).clicked(){load=Some(p.clone());}
                    if ui.small_button("×").clicked(){remove=Some(i);}
                });
            }
            if let Some(i)=remove{self.settings.cleanup_profiles.remove(i);save=true;}
            if let Some(p)=load{
                self.cleanup_min_age=p.days;self.cleanup_form.active=Some(p);
                for old in self.cleanup_form.previous.values_mut(){old.2=u64::MAX;}
                self.cleanup_cache=None;
                if let Some(root)=self.vm.store().map(|s|s.root_path().to_path_buf()){self.start_scan_with(root,false);}
            }
        });
        if save {
            if let Err(e) = self.settings.save() {
                self.status_toast = Some((e, true));
            }
        }
    }
}

impl DirectorySizeApp {
    fn show_cleanup_history(&self, ui: &mut egui::Ui) {
        use dirsize_core::cleanup::history;
        let l = self.settings.lang;
        ui.collapsing(l.text("Aufräumverlauf","Cleanup history"),|ui|{
            if !ActionLog::is_persistent(){ui.weak(l.text("Aktionsprotokoll ist deaktiviert.","Action log disabled."));return;}
            let key=egui::Id::unique("history-loaded");
            let now=ui.input(|i|i.time);
            let mut rows=ui.data(|d|d.get_temp::<(f64,std::sync::Arc<std::collections::BTreeMap<u64,history::Daily>>)>(key));
            if rows.as_ref().is_none_or(|(t,_)|now-*t>2.) {
                match history::load(){
                    Ok(v)=>{let item=(now,std::sync::Arc::new(v));ui.data_mut(|d|d.insert_temp(key,item.clone()));rows=Some(item);}
                    Err(e)=>{ui.label(e.to_string());return;}
                }
            }
            let (_,days)=rows.unwrap();
            if days.is_empty(){ui.label(l.text("Noch keine abgeschlossenen Aktionen.","No completed actions yet."));return;}
            let today=history::day();
            egui::Grid::new("cleanup-stats").striped(true).show(ui,|ui|{
                for title in [l.text("Tage","Days"),l.text("Aktionen","Runs"),l.text("Bearbeitet","Processed"),l.text("Freier Platz Δ","Free space Δ"),l.text("Messungen","Samples")]{ui.strong(title);}ui.end_row();
                for period in [7,30,90,365]{
                    let mut sum=history::Daily::default();
                    for (_,v) in days.range(today.saturating_sub(period-1)..=today){sum.add(v);}
                    ui.label(period.to_string());ui.label(sum.runs.to_string());ui.label(self.fmt_size(sum.bytes));
                    ui.label(if sum.measured==0{"—".into()}else{format!("{}{}",if sum.delta<0{"−"}else{"+"},self.fmt_size(sum.delta.unsigned_abs().min(u64::MAX as u128) as u64))});
                    ui.label(sum.measured.to_string());ui.end_row();
                }
            });
            ui.weak(l.text("Alle Laufwerke · Summe der beobachteten Änderungen während der Aktionen, einschließlich anderer Schreibvorgänge. Im Papierkorb bleibt Platz belegt.","All drives · Sum of observed changes during operations including concurrent activity. Trashed data still occupies storage."));
        });
    }
}
