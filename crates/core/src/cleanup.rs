//! Aufräum-Funde: Ordner und Dateien, die sich in der Regel gefahrlos löschen lassen, weil sie
//! neu erzeugt werden (Build-Ordner, Abhängigkeiten, Caches) oder Altlasten sind (alte Installer,
//! Papierkorb, Logs).
//!
//! Die Suche läuft auf dem fertigen Scan-Baum, ohne zweiten Scan. Nur für `CACHEDIR.TAG` wird eine
//! winzige Datei gelesen, um die Kennung zu prüfen. Es wird nichts gelöscht: Das Ergebnis sind
//! Vorschläge, die der Nutzer prüft und selbst vormerkt.

use crate::mc_tools::wildcard_match;
use crate::{NodeId, TreeStore};
use std::collections::{HashMap, HashSet};

pub mod history;
mod installers;
pub mod safety;
pub mod scope;
pub use installers::{superseded,DownloadCandidates, InstallerReason};
pub use safety::Risk;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Kennung am Anfang jeder `CACHEDIR.TAG` (<https://bford.info/cachedir/>).
pub const CACHEDIR_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

const DAY: i64 = 86_400;

/// Grobe Einordnung, nach der die Funde gruppiert werden.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    /// Build-Ausgaben (Rust `target/`, Gradle `build/` …)
    Build,
    /// Installierte Abhängigkeiten (`node_modules`, Python-venv)
    Dependencies,
    /// Caches von Programmen und Paketmanagern
    Cache,
    /// Papierkorb, alte Installer, Logs
    Leftovers,
    /// Eigene Regel des Nutzers
    Custom,
}

impl Category {
    pub fn label(self, de: bool) -> &'static str {
        match (self, de) {
            (Self::Build, true) => "Build-Ordner",
            (Self::Build, false) => "Build output",
            (Self::Dependencies, true) => "Abhängigkeiten",
            (Self::Dependencies, false) => "Dependencies",
            (Self::Cache, true) => "Caches",
            (Self::Cache, false) => "Caches",
            (Self::Leftovers, true) => "Altlasten",
            (Self::Leftovers, false) => "Leftovers",
            (Self::Custom, true) => "Eigene Regeln",
            (Self::Custom, false) => "Your rules",
        }
    }
}

/// Wie eine Regel ihre Kandidaten findet.
#[derive(Clone, Debug)]
pub enum Matcher {
    /// Rust-Build-Ordner: `target/` neben `Cargo.toml`, mit Cargos `CACHEDIR.TAG` oder
    /// `.rustc_info.json` darin.
    RustTarget,
    /// Ordner mit einem dieser Namen, neben dem eine der Dateien liegt.
    DirWithSibling {
        names: &'static [&'static str],
        siblings: &'static [&'static str],
    },
    /// Ordner (beliebiger Name), in dem eine dieser Dateien liegt.
    DirContaining {
        files: &'static [&'static str],
    },
    /// Ordner mit gültiger `CACHEDIR.TAG` (Programme markieren so ihre Caches).
    CacheDirTag,
    /// Fester Ort relativ zum Benutzerordner; mit `each_child` zählt jeder Eintrag darin einzeln.
    HomePath {
        rel: &'static str,
        each_child: bool,
    },
    SystemTrash,
    /// Installationspakete mit nachprüfbarem Ersatz.
    DownloadInstallers,
    /// Eigene Regel: Name passt auf das Muster (`*`, `?`), optional mit Datei daneben.
    Pattern {
        pattern: String,
        sibling: Option<String>,
    },
}

/// Eine Aufräum-Regel.
#[derive(Clone, Debug)]
pub struct Rule {
    /// Stabile Kennung (für Einstellungen), z. B. `rust-target` oder `custom:1`.
    pub id: String,
    pub category: Category,
    pub matcher: Matcher,
    /// Nur Funde, die mindestens so lange unverändert sind.
    pub min_age_days: u32,
    /// Nur Funde ab dieser Größe.
    pub min_bytes: u64,
    label_de: String,
    label_en: String,
    warning_de: String,
    warning_en: String,
}

impl Rule {
    #[allow(clippy::too_many_arguments)]
    fn builtin(
        id: &str,
        category: Category,
        matcher: Matcher,
        min_age_days: u32,
        label_de: &str,
        label_en: &str,
        warning_de: &str,
        warning_en: &str,
    ) -> Self {
        Self {
            id: id.to_string(),
            category,
            matcher,
            min_age_days,
            min_bytes: 0,
            label_de: label_de.to_string(),
            label_en: label_en.to_string(),
            warning_de: warning_de.to_string(),
            warning_en: warning_en.to_string(),
        }
    }

    pub fn label(&self, de: bool) -> &str {
        if de {
            &self.label_de
        } else {
            &self.label_en
        }
    }

    /// Hinweis, der vor dem Löschen angezeigt wird.
    pub fn warning(&self, de: bool) -> &str {
        if de {
            &self.warning_de
        } else {
            &self.warning_en
        }
    }

    pub fn is_custom(&self) -> bool {
        self.category == Category::Custom
    }

    pub fn from_custom(index: usize, custom: &CustomRule) -> Self {
        let sibling = custom
            .sibling
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let shown = match &sibling {
            Some(s) => format!("{} (+ {s})", custom.pattern),
            None => custom.pattern.clone(),
        };
        Self {
            id: format!("custom:{index}"),
            category: Category::Custom,
            matcher: Matcher::Pattern {
                pattern: custom.pattern.trim().to_string(),
                sibling,
            },
            min_age_days: custom.min_age_days,
            min_bytes: custom.min_mb.saturating_mul(1024 * 1024),
            label_de: format!("Eigene Regel: {shown}"),
            label_en: format!("Your rule: {shown}"),
            warning_de: format!(
                "Passt auf deine Regel „{shown}“. Bitte prüfen, ob wirklich alles weg darf."
            ),
            warning_en: format!("Matches your rule “{shown}”. Check that all of it can go."),
        }
    }
}

/// Eingebaute Regeln, in Prüfreihenfolge (spezifische zuerst).
pub fn builtin_rules() -> Vec<Rule> {
    use Category::*;
    use Matcher::*;
    vec![
        Rule::builtin(
            "rust-target",
            Build,
            RustTarget,
            0,
            "Rust · inkrementeller Compiler-Cache",
            "Rust · incremental compiler cache",
            "Nur geprüfte incremental-Ordner. Der nächste Build dauert länger. Programme und Konfigurationen bleiben erhalten.",
            "Only verified incremental directories. The next build may be slower. Programs and settings stay in place.",
        ),
        Rule::builtin(
            "node-modules",
            Dependencies,
            DirWithSibling {
                names: &["node_modules"],
                siblings: &["package.json"],
            },
            0,
            "Node-Pakete (node_modules)",
            "Node packages (node_modules)",
            "Node-Pakete: `npm install` (oder yarn/pnpm) lädt sie wieder herunter.",
            "Node packages: `npm install` (or yarn/pnpm) downloads them again.",
        ),
        Rule::builtin(
            "python-venv",
            Dependencies,
            DirContaining {
                files: &["pyvenv.cfg"],
            },
            0,
            "Python-Umgebung (venv)",
            "Python environment (venv)",
            "Python-Umgebung: muss neu angelegt und die Pakete neu installiert werden.",
            "Python environment: has to be created again and its packages reinstalled.",
        ),
        Rule::builtin(
            "gradle-build",
            Build,
            DirWithSibling {
                names: &["build", ".gradle"],
                siblings: &[
                    "build.gradle",
                    "build.gradle.kts",
                    "settings.gradle",
                    "settings.gradle.kts",
                ],
            },
            0,
            "Gradle-Build (build, .gradle)",
            "Gradle build (build, .gradle)",
            "Gradle-Build-Ordner: wird beim nächsten Build neu erzeugt.",
            "Gradle build folder: the next build creates it again.",
        ),
        Rule::builtin(
            "maven-target",
            Build,
            DirWithSibling {
                names: &["target"],
                siblings: &["pom.xml"],
            },
            0,
            "Maven-Build-Ordner (target)",
            "Maven build folder (target)",
            "Maven-Build-Ordner: wird beim nächsten `mvn package` neu erzeugt.",
            "Maven build folder: the next `mvn package` creates it again.",
        ),
        Rule::builtin(
            "xcode-derived-data",
            Build,
            HomePath {
                rel: "Library/Developer/Xcode/DerivedData",
                each_child: true,
            },
            0,
            "Xcode DerivedData",
            "Xcode DerivedData",
            "Xcode-Zwischenstände: Xcode baut sie beim nächsten Öffnen des Projekts neu.",
            "Xcode intermediate builds: Xcode rebuilds them the next time the project is opened.",
        ),
        Rule::builtin(
            "package-caches",
            Cache,
            HomePath {
                rel: ".cargo/registry/cache",
                each_child: false,
            },
            0,
            "Paket-Caches (Cargo, npm, Gradle, pnpm)",
            "Package caches (Cargo, npm, Gradle, pnpm)",
            "Heruntergeladene Pakete: werden bei Bedarf erneut heruntergeladen.",
            "Downloaded packages: they are downloaded again when needed.",
        ),
        Rule::builtin(
            "package-caches",
            Cache,
            HomePath {
                rel: ".cargo/registry/src",
                each_child: false,
            },
            0,
            "Paket-Caches (Cargo, npm, Gradle, pnpm)",
            "Package caches (Cargo, npm, Gradle, pnpm)",
            "Heruntergeladene Pakete: werden bei Bedarf erneut heruntergeladen.",
            "Downloaded packages: they are downloaded again when needed.",
        ),
        Rule::builtin(
            "package-caches",
            Cache,
            HomePath {
                rel: ".npm/_cacache",
                each_child: false,
            },
            0,
            "Paket-Caches (Cargo, npm, Gradle, pnpm)",
            "Package caches (Cargo, npm, Gradle, pnpm)",
            "Heruntergeladene Pakete: werden bei Bedarf erneut heruntergeladen.",
            "Downloaded packages: they are downloaded again when needed.",
        ),
        Rule::builtin(
            "package-caches",
            Cache,
            HomePath {
                rel: ".gradle/caches",
                each_child: false,
            },
            0,
            "Paket-Caches (Cargo, npm, Gradle, pnpm)",
            "Package caches (Cargo, npm, Gradle, pnpm)",
            "Heruntergeladene Pakete: werden bei Bedarf erneut heruntergeladen.",
            "Downloaded packages: they are downloaded again when needed.",
        ),
        Rule::builtin(
            "package-caches",
            Cache,
            HomePath {
                rel: "Library/pnpm/store",
                each_child: false,
            },
            0,
            "Paket-Caches (Cargo, npm, Gradle, pnpm)",
            "Package caches (Cargo, npm, Gradle, pnpm)",
            "Heruntergeladene Pakete: werden bei Bedarf erneut heruntergeladen.",
            "Downloaded packages: they are downloaded again when needed.",
        ),
        Rule::builtin(
            "package-caches",
            Cache,
            HomePath {
                rel: ".local/share/pnpm/store",
                each_child: false,
            },
            0,
            "Paket-Caches (Cargo, npm, Gradle, pnpm)",
            "Package caches (Cargo, npm, Gradle, pnpm)",
            "Heruntergeladene Pakete: werden bei Bedarf erneut heruntergeladen.",
            "Downloaded packages: they are downloaded again when needed.",
        ),
        Rule::builtin(
            "app-caches",
            Cache,
            HomePath {
                rel: "Library/Caches",
                each_child: true,
            },
            0,
            "Programm-Caches",
            "App caches",
            "Programm-Caches: die Programme legen sie neu an. Betroffene Programme vorher beenden.",
            "App caches: the apps create them again. Quit the affected apps first.",
        ),
        Rule::builtin(
            "app-caches",
            Cache,
            HomePath {
                rel: ".cache",
                each_child: true,
            },
            0,
            "Programm-Caches",
            "App caches",
            "Programm-Caches: die Programme legen sie neu an. Betroffene Programme vorher beenden.",
            "App caches: the apps create them again. Quit the affected apps first.",
        ),
        Rule::builtin(
            "app-caches",
            Cache,
            HomePath {
                rel: "AppData/Local/Temp",
                each_child: true,
            },
            1,
            "Programm-Caches",
            "App caches",
            "Temporäre Dateien: Programme legen sie neu an. Betroffene Programme vorher beenden.",
            "Temporary files: apps create them again. Quit the affected apps first.",
        ),
        Rule::builtin(
            "cachedir-tag",
            Cache,
            CacheDirTag,
            0,
            "Als Cache markierte Ordner (CACHEDIR.TAG)",
            "Folders marked as cache (CACHEDIR.TAG)",
            "Eine Cache-Markierung belegt nicht, dass alle Inhalte ersetzbar sind. Vor dem Löschen prüfen.",
            "A cache tag does not prove that all files can be replaced. Check the contents first.",
        ),
        Rule::builtin(
            "trash", Leftovers, SystemTrash, 0,
            "Papierkorb", "Trash",
            "Im Systempapierkorb prüfen oder wiederherstellen.",
            "Review or restore items in the system trash.",
        ),
        Rule::builtin(
            "old-installers",
            Leftovers,
            DownloadInstallers,
            0,
            "Installer mit Ersatz in Downloads",
            "Installers with a replacement in Downloads",
            "Zum Prüfen vormerken. Für eine spätere Offline-Installation kann das Paket weiterhin nützlich sein.",
            "Review before removal. You may still need the package for an offline installation.",
        ),
        Rule::builtin(
            "app-logs",
            Leftovers,
            HomePath {
                rel: "Library/Logs",
                each_child: true,
            },
            30,
            "Alte Programm-Logs",
            "Old app logs",
            "Protokolle alter Programmläufe: werden nur zur Fehlersuche gebraucht.",
            "Logs of past app runs: only needed for troubleshooting.",
        ),
    ]
}

/// Eingebaute Regel-Gruppen (eindeutige Kennungen) mit Beschriftung, für die Einstellungen.
pub fn builtin_rule_ids(de: bool) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    builtin_rules()
        .into_iter()
        .filter(|r| seen.insert(r.id.clone()))
        .map(|r| (r.id.clone(), r.label(de).to_string()))
        .collect()
}

/// Vom Nutzer angelegte Regel (in `settings.conf` als `cleanup_rule=muster|datei|tage|mb`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomRule {
    /// Name des Ordners oder der Datei, `*` und `?` erlaubt (Groß/klein egal).
    pub pattern: String,
    /// Nur wenn diese Datei im selben Ordner liegt (z. B. `Cargo.toml`).
    pub sibling: Option<String>,
    pub min_age_days: u32,
    pub min_mb: u64,
}

impl CustomRule {
    pub fn to_config_value(&self) -> String {
        let clean = |s: &str| s.replace(['|', '\n', '\r'], "");
        format!(
            "{}|{}|{}|{}",
            clean(&self.pattern),
            clean(self.sibling.as_deref().unwrap_or("")),
            self.min_age_days,
            self.min_mb
        )
    }

    pub fn from_config_value(v: &str) -> Option<Self> {
        let mut parts = v.split('|');
        let pattern = parts.next()?.trim().to_string();
        if !is_safe_pattern(&pattern) {
            return None;
        }
        let sibling = parts
            .next()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let min_age_days = parts
            .next()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        let min_mb = parts
            .next()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        Some(Self {
            pattern,
            sibling,
            min_age_days,
            min_mb,
        })
    }
}

/// Muster, die alles oder fast alles träfen (`*`, `?*`, leer), oder Pfade statt Namen,
/// werden abgelehnt.
pub fn is_safe_pattern(pattern: &str) -> bool {
    let p = pattern.trim();
    if p.is_empty() || p.contains('/') || p.contains('\\') {
        return false;
    }
    p.chars().any(|c| c != '*' && c != '?')
}

/// Default to explicit cache markers, trash and downloads with evidence of a replacement.
pub fn disabled_rules_from_settings(content: &str) -> Vec<String> {
    let optional = builtin_rule_ids(false)
        .into_iter()
        .map(|(id, _)| id)
        .filter(|id| !matches!(id.as_str(), "cachedir-tag" | "trash" | "old-installers"));
    let mut disabled: Vec<String> = optional.collect();
    for line in content.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        let ids = value
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        match key.trim() {
            "cleanup_off" => disabled.extend(ids), // legacy list of explicit exclusions
            "cleanup_disabled" => return ids.collect(), // complete selection, including an empty one
            _ => {}
        }
    }
    disabled.sort();
    disabled.dedup();
    disabled
}

pub fn configured_rules() -> Vec<Rule> {
    let content = crate::settings_conf_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let custom: Vec<_> = content
        .lines()
        .filter_map(|line| line.trim().strip_prefix("cleanup_rule="))
        .filter_map(CustomRule::from_config_value)
        .collect();
    active_rules(&disabled_rules_from_settings(&content), &custom)
}

/// Alle aktiven Regeln: eingebaute (ohne abgeschaltete) plus eigene.
pub fn active_rules(disabled: &[String], custom: &[CustomRule]) -> Vec<Rule> {
    let mut rules: Vec<Rule> = builtin_rules()
        .into_iter()
        .filter(|r| !disabled.iter().any(|d| d == &r.id))
        .collect();
    rules.extend(
        custom
            .iter()
            .enumerate()
            .filter(|(_, c)| is_safe_pattern(&c.pattern))
            .map(|(i, c)| Rule::from_custom(i, c)),
    );
    rules
}

/// Ein Fund.
#[derive(Clone, Debug)]
pub struct Finding {
    pub risk: Risk,
    pub installer_reason: Option<InstallerReason>,
    pub node: NodeId,
    /// Index in die übergebenen Regeln.
    pub rule: usize,
    /// Belegter Platz.
    pub bytes: u64,
    /// Jüngste Änderung im ganzen Unterbaum (Unix-Sekunden).
    pub last_modified: i64,
}

impl Finding {
    pub fn age_days(&self, now_secs: i64) -> i64 {
        ((now_secs - self.last_modified) / DAY).max(0)
    }
}

/// Der echte Benutzerordner. In der Mac-App-Store-Sandbox zeigt `HOME` in den App-Container
/// (`~/Library/Containers/<id>/Data`), die bekannten Orte liegen aber im echten Benutzerordner.
pub fn user_home() -> Option<PathBuf> {
    let home = crate::home_dir()?;
    Some(strip_container(&home))
}

fn strip_container(home: &Path) -> PathBuf {
    let comps: Vec<_> = home.components().collect();
    for i in 0..comps.len().saturating_sub(1) {
        if comps[i].as_os_str() == "Library" && comps[i + 1].as_os_str() == "Containers" {
            return comps[..i].iter().collect();
        }
    }
    home.to_path_buf()
}

/// Sucht alle Funde im Baum. Funde liegen nie ineinander: Unterhalb eines Funds wird nicht
/// weiter gesucht. Die Liste ist nach Größe sortiert (größte zuerst).
fn trash_path(home: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if user_home().as_deref() == Some(home) {
        if let Some(base) = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return base.join("Trash");
        }
    }
    if cfg!(target_os = "macos") {
        home.join(".Trash")
    } else {
        home.join(".local/share/Trash")
    }
}

pub fn find(store: &TreeStore, rules: &[Rule], home: Option<&Path>, now_secs: i64) -> Vec<Finding> {
    let downloads = DownloadCandidates::collect(store, rules, home).inspect();
    let mut findings = find_with_downloads(store, rules, home, now_secs, downloads);
    let exclusions = load_ignored();
    findings.retain(|f| !overlaps_ignored(&store.full_path(f.node), &exclusions));
    findings
}

/// An excluded child must also prevent suggesting its entire parent.
pub fn overlaps_ignored(path: &Path, ignored: &[PathBuf]) -> bool {
    ignored
        .iter()
        .any(|p| path.starts_with(p) || p.starts_with(path))
}
pub fn ignored_from_config(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| {
            let parsed = crate::json::parse(line.trim().strip_prefix("cleanup_ignore=")?).ok()?;
            let path = PathBuf::from(parsed.as_str()?);
            path.is_absolute().then_some(path)
        })
        .collect()
}
pub fn load_ignored() -> Vec<PathBuf> {
    crate::settings_conf_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map_or_else(Vec::new, |s| ignored_from_config(&s))
}

pub fn find_with_downloads(
    store: &TreeStore,
    rules: &[Rule],
    home: Option<&Path>,
    now_secs: i64,
    mut installer_reasons: HashMap<NodeId, InstallerReason>,
) -> Vec<Finding> {
    let mut found: Vec<(NodeId, usize)> = Vec::new();
    let mut taken: HashSet<NodeId> = HashSet::new();

    // 1. Feste Orte im Benutzerordner.
    if let Some(home) = home {
        for (ri, rule) in rules.iter().enumerate() {
            match &rule.matcher {
                Matcher::HomePath { rel, each_child } => {
                    let Some(id) = store.find_node_by_path(&home.join(rel)) else {
                        continue;
                    };
                    if id == NodeId::ROOT || is_symlink(store, id) {
                        continue;
                    }
                    if *each_child {
                        for cid in store.children(id) {
                            if !is_symlink(store, cid) && taken.insert(cid) {
                                found.push((cid, ri));
                            }
                        }
                    } else if taken.insert(id) {
                        found.push((id, ri));
                    }
                }
                Matcher::SystemTrash if !cfg!(windows) => {
                    if let Some(id) = store.find_node_by_path(&trash_path(home)) {
                        if store.get(id).is_some_and(|n| n.is_dir() && !n.is_symlink())
                            && taken.insert(id)
                        {
                            found.push((id, ri));
                        }
                    }
                }
                Matcher::DownloadInstallers => {
                    for &id in installer_reasons.keys() {
                        if taken.insert(id) {
                            found.push((id, ri));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // 2. Den Baum durchgehen; Funde und alles darunter überspringen.
    let mut stack: Vec<NodeId> = store.children(NodeId::ROOT).collect();
    while let Some(id) = stack.pop() {
        if taken.contains(&id) {
            continue;
        }
        let Some(n) = store.get(id) else { continue };
        if n.is_deleted() || is_symlink(store, id) {
            continue;
        }
        // A disabled category is a boundary. Never rediscover its contents via a tag.
        if n.is_dir() {
            if store.name_bytes(id) == b"target" && is_rust_target(store, id) {
                if let Some(ri) = rules
                    .iter()
                    .position(|r| matches!(r.matcher, Matcher::RustTarget))
                {
                    for profile in safety::profiles(store, id) {
                        for cache in store
                            .children(profile)
                            .filter(|c| store.name_bytes(*c) == b"incremental")
                        {
                            if store
                                .get(cache)
                                .is_some_and(|c| c.is_dir() && !c.is_symlink() && c.file_count > 0)
                            {
                                found.push((cache, ri));
                            }
                        }
                    }
                }
                continue;
            }
            if child_file(store, id, "pyvenv.cfg").is_some()
                && !rules.iter().any(|r| r.id == "python-venv")
            {
                continue;
            }
        }
        if let Some(ri) = match_node(store, id, rules) {
            taken.insert(id);
            found.push((id, ri));
            continue;
        }
        if n.is_dir() {
            stack.extend(store.children(id));
        }
    }

    // 3. Funde, die in einem anderen Fund liegen (feste Orte), entfernen.
    let activity = safety::Activity::current();
    let found_set: HashSet<NodeId> = found.iter().map(|(id, _)| *id).collect();
    let mut out: Vec<Finding> = found
        .into_iter()
        .filter(|(id, _)| {
            !store
                .ancestors(*id)
                .iter()
                .any(|a| *a != *id && found_set.contains(a))
        })
        .filter_map(|(id, ri)| {
            let n = store.get(id)?;
            if n.is_deleted() {
                return None;
            }
            let last_modified = newest_mtime(store, id);
            let risk = safety::risk(store, id, &rules[ri], last_modified, now_secs, &activity);
            if risk == Risk::Protected
                || (matches!(rules[ri].matcher, Matcher::RustTarget) && risk == Risk::Review)
            {
                return None;
            }
            let bytes = store.reclaimable_sizes(&[id])[0];
            let f = Finding {
                risk,
                node: id,
                installer_reason: installer_reasons.remove(&id),
                rule: ri,
                bytes,
                last_modified,
            };
            let rule = &rules[ri];
            (f.age_days(now_secs) >= rule.min_age_days as i64 && f.bytes >= rule.min_bytes)
                .then_some(f)
        })
        .collect();
    out.sort_by_key(|f| std::cmp::Reverse(f.bytes));
    out
}

/// Welche Regel (Name, Nachbardateien, Inhalt) passt auf genau diesen Knoten?
/// Feste Orte im Benutzerordner prüft [`classify`].
pub fn match_node(store: &TreeStore, id: NodeId, rules: &[Rule]) -> Option<usize> {
    let n = store.get(id)?;
    if id == NodeId::ROOT || n.is_deleted() || is_symlink(store, id) {
        return None;
    }
    let name = store.name_lossy(id);
    for (ri, rule) in rules.iter().enumerate() {
        let hit = match &rule.matcher {
            Matcher::RustTarget => n.is_dir() && name == "target" && is_rust_target(store, id),
            Matcher::DirWithSibling { names, siblings } => {
                n.is_dir()
                    && names.iter().any(|x| *x == name)
                    && siblings.iter().any(|s| has_sibling_file(store, id, s))
            }
            Matcher::DirContaining { files } => {
                n.is_dir() && files.iter().any(|f| child_file(store, id, f).is_some())
            }
            Matcher::CacheDirTag => {
                n.is_dir()
                    && has_valid_cachedir_tag(store, id)
                    && child_file(store, id, "pyvenv.cfg").is_none()
                    && child_file(store, id, ".rustc_info.json").is_none()
                    && !(name == "node_modules" && has_sibling_file(store, id, "package.json"))
                    && !cargo_cache_tag(&store.full_path(id))
                    && !store
                        .ancestors(id)
                        .iter()
                        .any(|&a| store.name_bytes(a) == b"target" && is_rust_target(store, a))
            }
            Matcher::Pattern { pattern, sibling } => {
                wildcard_match(pattern, &name)
                    && sibling
                        .as_deref()
                        .is_none_or(|s| has_sibling_file(store, id, s))
            }
            Matcher::HomePath { .. } | Matcher::SystemTrash | Matcher::DownloadInstallers => false,
        };
        if hit {
            return Some(ri);
        }
    }
    None
}

/// Ordnet einen einzelnen Knoten einer Regel zu (z. B. für Warnungen vor dem Löschen).
pub fn classify(
    store: &TreeStore,
    id: NodeId,
    rules: &[Rule],
    home: Option<&Path>,
) -> Option<usize> {
    if safety::cache_target(&store.full_path(id)).is_some() {
        return rules
            .iter()
            .position(|r| matches!(r.matcher, Matcher::RustTarget));
    }
    if let Some(ri) = match_node(store, id, rules) {
        return (!matches!(rules[ri].matcher, Matcher::RustTarget)).then_some(ri);
    }
    let home = home?;
    let path = store.full_path(id);
    let parent = path.parent()?;
    for (ri, rule) in rules.iter().enumerate() {
        let hit = match &rule.matcher {
            Matcher::HomePath { rel, each_child } => {
                let base = home.join(rel);
                if *each_child {
                    parent == base
                } else {
                    path == base
                }
            }
            // A download's path alone is never sufficient evidence.
            _ => false,
        };
        if hit {
            return Some(ri);
        }
    }
    None
}

fn is_symlink(store: &TreeStore, id: NodeId) -> bool {
    store
        .get(id)
        .is_some_and(|n| n.flags() & crate::flags::SYMLINK != 0)
}

fn child_file(store: &TreeStore, dir: NodeId, name: &str) -> Option<NodeId> {
    store.children(dir).find(|&c| {
        store.get(c).is_some_and(|n| !n.is_dir() && !n.is_deleted()) && store.name_lossy(c) == name
    })
}

fn has_sibling_file(store: &TreeStore, id: NodeId, name: &str) -> bool {
    let Some(parent) = store.get(id).map(|n| n.parent).filter(|p| p.is_some()) else {
        return false;
    };
    child_file(store, parent, name).is_some()
}

/// Rust: `target/` neben `Cargo.toml`, darin Cargos `CACHEDIR.TAG` oder `.rustc_info.json`.
fn is_rust_target(store: &TreeStore, id: NodeId) -> bool {
    if !has_sibling_file(store, id, "Cargo.toml") {
        return false;
    }
    if child_file(store, id, ".rustc_info.json").is_some() {
        return true;
    }
    child_file(store, id, "CACHEDIR.TAG").is_some() && cargo_cache_tag(&store.full_path(id))
}

/// Validate Cargo's signature and producer text before suggesting a build directory.
pub fn cargo_cache_tag(target: &Path) -> bool {
    read_head(&target.join("CACHEDIR.TAG"))
        .is_some_and(|text| text.starts_with(CACHEDIR_SIGNATURE) && text.contains("cargo"))
}

fn has_valid_cachedir_tag(store: &TreeStore, id: NodeId) -> bool {
    child_file(store, id, "CACHEDIR.TAG")
        .and_then(|tag| read_head(&store.full_path(tag)))
        .is_some_and(|text| text.starts_with(CACHEDIR_SIGNATURE))
}

/// Liest höchstens 512 Bytes (die Kennung steht am Anfang).
fn read_head(path: &Path) -> Option<String> {
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::with_capacity(512);
    std::fs::File::open(path)
        .ok()?
        .take(512)
        .read_to_end(&mut buf)
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Jüngste Änderungszeit im Unterbaum.
fn newest_mtime(store: &TreeStore, id: NodeId) -> i64 {
    let mut newest = store.get(id).map_or(0, |n| n.mtime_secs);
    let mut stack = vec![id];
    while let Some(cur) = stack.pop() {
        for cid in store.children(cur) {
            if let Some(c) = store.get(cid) {
                if c.is_deleted() {
                    continue;
                }
                newest = newest.max(c.mtime_secs);
                if c.is_dir() {
                    stack.push(cid);
                }
            }
        }
    }
    newest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntrySpec;

    const NOW: i64 = 1_800_000_000;

    struct T {
        store: TreeStore,
        root: PathBuf,
        _dir: Option<tempdir::Dir>,
    }

    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    impl T {
        fn new(root: &str) -> Self {
            Self {
                store: TreeStore::new(PathBuf::from(root), 4096, NOW),
                root: PathBuf::from(root),
                _dir: None,
            }
        }

        /// Baum auf echter Platte, damit CACHEDIR.TAG gelesen werden kann.
        fn on_disk(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("k-dirsize-cleanup-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let mut t = Self::new(dir.to_str().unwrap());
            t._dir = Some(tempdir::Dir(dir));
            t
        }

        fn add(
            &mut self,
            parent: NodeId,
            name: &str,
            is_dir: bool,
            bytes: u64,
            mtime: i64,
        ) -> NodeId {
            let e = self.store.add_entry_unpropagated(
                parent,
                EntrySpec {
                    name: name.as_bytes(),
                    is_dir,
                    is_symlink: false,
                    has_error: false,
                    logical_size: bytes,
                    allocated_size: bytes,
                    mtime_secs: mtime,
                    dev: 1,
                    ino: 0,
                    nlink: 1,
                },
            );
            self.store.propagate_delta(
                parent,
                e.counted_logical as i64,
                e.counted_allocated as i64,
                e.counted_files as i64,
                e.counted_dirs as i64,
            );
            e.id
        }

        /// Datei auch auf der Platte anlegen (nur bei `on_disk`).
        fn write(&mut self, parent: NodeId, name: &str, content: &str) -> NodeId {
            let path = self.store.full_path(parent).join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            self.add(parent, name, false, content.len() as u64, NOW)
        }

        fn mkdir(&mut self, parent: NodeId, name: &str) -> NodeId {
            let id = self.add(parent, name, true, 0, NOW);
            let _ = std::fs::create_dir_all(self.store.full_path(id));
            id
        }

        fn ids(&self, rules: &[Rule], home: Option<&Path>) -> Vec<(String, String)> {
            let mut v: Vec<(String, String)> = find(&self.store, rules, home, NOW)
                .into_iter()
                .map(|f| {
                    let p = self.store.full_path(f.node);
                    let rel = p
                        .strip_prefix(&self.root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    (rel.replace('\\', "/"), rules[f.rule].id.clone())
                })
                .collect();
            v.sort();
            v
        }
    }

    fn cargo_tag() -> String {
        format!("{CACHEDIR_SIGNATURE}\n# This file is a cache directory tag created by cargo.\n")
    }

    #[test]
    fn rust_target_needs_cargo_toml_and_cargo_tag() {
        let mut t = T::on_disk("rust");
        let rules = builtin_rules();

        // Echtes Rust-Projekt
        let p = t.mkdir(NodeId::ROOT, "proj");
        t.write(p, "Cargo.toml", "[package]");
        let tg = t.mkdir(p, "target");
        t.write(tg, "CACHEDIR.TAG", &cargo_tag());
        t.add(tg, "big.bin", false, 5_000_000, NOW);

        // target ohne Cargo.toml daneben
        let q = t.mkdir(NodeId::ROOT, "notes");
        let tq = t.mkdir(q, "target");
        t.add(tq, "important.txt", false, 100, NOW);

        // Cargo.toml daneben, aber kein Kennzeichen von Cargo im target
        let r = t.mkdir(NodeId::ROOT, "odd");
        t.write(r, "Cargo.toml", "[package]");
        let tr = t.mkdir(r, "target");
        t.add(tr, "data.txt", false, 100, NOW);

        // Fremde CACHEDIR.TAG (gültige Kennung, nicht von Cargo) neben Cargo.toml
        let s = t.mkdir(NodeId::ROOT, "other");
        t.write(s, "Cargo.toml", "[package]");
        let ts = t.mkdir(s, "target");
        t.write(
            ts,
            "CACHEDIR.TAG",
            &format!("{CACHEDIR_SIGNATURE}\n# created by sometool\n"),
        );

        let got = t.ids(&rules, None);
        assert!(is_rust_target(&t.store, tg));
        assert!(
            !got.iter().any(|(path, _)| path == "proj/target"),
            "A marker cannot authorize arbitrary contents"
        );
        assert!(!got.iter().any(|(p, _)| p == "notes/target"), "{got:?}");
        assert!(!got.iter().any(|(p, _)| p == "odd/target"), "{got:?}");
        // Nur als allgemeiner Cache erkannt, nicht als Rust:
        assert!(
            got.contains(&("other/target".into(), "cachedir-tag".into())),
            "{got:?}"
        );
    }

    #[test]
    fn rust_target_via_rustc_info() {
        let mut t = T::on_disk("rustc-info");
        let p = t.mkdir(NodeId::ROOT, "proj");
        t.write(p, "Cargo.toml", "[package]");
        let tg = t.mkdir(p, "target");
        t.write(tg, ".rustc_info.json", "{}");
        let got = t.ids(&builtin_rules(), None);
        assert!(is_rust_target(&t.store, tg));
        assert!(got.is_empty(), "An empty target has no compiler cache");
    }

    #[test]
    fn maven_target_is_not_rust() {
        let mut t = T::new("/r");
        let p = t.add(NodeId::ROOT, "java", true, 0, NOW);
        t.add(p, "pom.xml", false, 10, NOW);
        t.add(p, "target", true, 0, NOW);
        let got = t.ids(&builtin_rules(), None);
        assert_eq!(got, vec![("java/target".into(), "maven-target".into())]);
    }

    #[test]
    fn node_modules_needs_package_json_and_no_nesting() {
        let mut t = T::new("/r");
        let p = t.add(NodeId::ROOT, "web", true, 0, NOW);
        t.add(p, "package.json", false, 10, NOW);
        let nm = t.add(p, "node_modules", true, 0, NOW);
        let inner = t.add(nm, "left-pad", true, 0, NOW);
        t.add(inner, "package.json", false, 10, NOW);
        t.add(inner, "node_modules", true, 0, NOW);
        // node_modules ohne package.json daneben
        let q = t.add(NodeId::ROOT, "misc", true, 0, NOW);
        t.add(q, "node_modules", true, 0, NOW);
        let got = t.ids(&builtin_rules(), None);
        assert_eq!(
            got,
            vec![("web/node_modules".into(), "node-modules".into())]
        );
    }

    #[test]
    fn venv_found_by_pyvenv_cfg() {
        let mut t = T::new("/r");
        let p = t.add(NodeId::ROOT, "py", true, 0, NOW);
        let v = t.add(p, ".venv", true, 0, NOW);
        t.add(v, "pyvenv.cfg", false, 10, NOW);
        t.add(p, "env", true, 0, NOW);
        let got = t.ids(&builtin_rules(), None);
        assert_eq!(got, vec![("py/.venv".into(), "python-venv".into())]);
    }

    #[test]
    fn defaults_and_saved_choices_agree() {
        let defaults = disabled_rules_from_settings("");
        let active: HashSet<_> = active_rules(&defaults, &[])
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            active,
            ["trash", "old-installers", "cachedir-tag"]
                .map(str::to_string)
                .into()
        );
        assert!(disabled_rules_from_settings("cleanup_off=trash").contains(&"rust-target".into()));
        assert!(disabled_rules_from_settings("cleanup_off=trash").contains(&"trash".into()));
        assert!(disabled_rules_from_settings("cleanup_disabled=").is_empty());
    }

    #[test]
    fn downloads_require_evidence_for_the_same_edition() {
        let mut t = T::new("/home/u");
        let dl = t.add(NodeId::ROOT, "Downloads", true, 0, NOW);
        let old = t.add(dl, "Editor-Setup-2.9-x64.exe", false, 100, NOW);
        for name in [
            "Editor-Setup-2.10-x64.exe",
            "Editor-Setup-1.0-arm64.exe",
            "Editor-Setup-1.0-beta-x64.exe",
            "Editor-Setup-2.1-portable.exe",
            "Editor-Setup-2.2-portable.exe",
            "holiday-1.0.iso",
            "holiday-2.0.iso",
            "setup.exe",
            "Setup-1.0.exe",
            "Setup-2.0.exe",
            "notes.txt",
        ] {
            t.add(dl, name, false, 100, NOW - 90 * DAY);
        }
        let rules = active_rules(&disabled_rules_from_settings(""), &[]);
        let found = find(&t.store, &rules, Some(&t.root), NOW);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].node, old);
        assert!(
            matches!(&found[0].installer_reason,Some(InstallerReason::NewerDownload(n)) if n=="Editor-Setup-2.10-x64.exe")
        );
        assert!(classify(&t.store, old, &rules, Some(&t.root)).is_none());
    }

    #[test]
    fn home_paths_children_and_downloads() {
        let mut t = T::new("/home/u");
        let home = PathBuf::from("/home/u");
        let lib = t.add(NodeId::ROOT, "Library", true, 0, NOW);
        let caches = t.add(lib, "Caches", true, 0, NOW);
        t.add(caches, "com.example.app", true, 0, NOW);
        t.add(caches, "Homebrew", true, 0, NOW);
        let dl = t.add(NodeId::ROOT, "Downloads", true, 0, NOW);
        t.add(dl, "old.dmg", false, 1000, NOW - 60 * DAY);
        t.add(dl, "new.dmg", false, 1000, NOW - 2 * DAY);
        t.add(dl, "photo.jpg", false, 1000, NOW - 90 * DAY);
        t.add(dl, "dmg", false, 1000, NOW - 90 * DAY);
        let got = t.ids(&builtin_rules(), Some(&home));
        assert_eq!(
            got,
            vec![
                ("Library/Caches/Homebrew".into(), "app-caches".into()),
                ("Library/Caches/com.example.app".into(), "app-caches".into()),
            ]
        );
    }

    #[test]
    fn findings_do_not_nest() {
        // Ein Cache unter ~/.cache, der selbst eine Regel trifft, wird nur einmal gefunden.
        let mut t = T::new("/home/u");
        let home = PathBuf::from("/home/u");
        let c = t.add(NodeId::ROOT, ".cache", true, 0, NOW);
        let app = t.add(c, "tool", true, 0, NOW);
        t.add(app, "package.json", false, 1, NOW);
        t.add(app, "node_modules", true, 0, NOW);
        let got = t.ids(&builtin_rules(), Some(&home));
        assert_eq!(got, vec![(".cache/tool".into(), "app-caches".into())]);
    }

    #[test]
    fn min_age_uses_newest_file_inside() {
        let mut t = T::new("/r");
        let p = t.add(NodeId::ROOT, "w", true, 0, NOW - 400 * DAY);
        t.add(p, "package.json", false, 1, NOW - 400 * DAY);
        let nm = t.add(p, "node_modules", true, 0, NOW - 400 * DAY);
        t.add(nm, "fresh.js", false, 1, NOW - 3 * DAY);
        let f = find(&t.store, &builtin_rules(), None, NOW);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].age_days(NOW), 3);
    }

    #[test]
    fn custom_rules_and_disabling() {
        let mut t = T::new("/r");
        let p = t.add(NodeId::ROOT, "proj", true, 0, NOW);
        t.add(p, "Makefile", false, 1, NOW);
        t.add(p, "out", true, 0, NOW);
        t.add(p, "package.json", false, 1, NOW);
        t.add(p, "node_modules", true, 0, NOW);
        let custom = vec![CustomRule {
            pattern: "out".into(),
            sibling: Some("Makefile".into()),
            min_age_days: 0,
            min_mb: 0,
        }];
        let rules = active_rules(&["node-modules".to_string()], &custom);
        let got = t.ids(&rules, None);
        assert_eq!(got, vec![("proj/out".into(), "custom:0".into())]);
    }

    #[test]
    fn custom_rule_config_roundtrip_and_safety() {
        let r = CustomRule {
            pattern: "*.log".into(),
            sibling: None,
            min_age_days: 30,
            min_mb: 5,
        };
        assert_eq!(CustomRule::from_config_value(&r.to_config_value()), Some(r));
        assert!(CustomRule::from_config_value("*|||").is_none());
        assert!(CustomRule::from_config_value("??*|x|1|1").is_none());
        assert!(CustomRule::from_config_value("/etc|x|1|1").is_none());
        assert!(!is_safe_pattern(""));
        assert!(is_safe_pattern("build*"));
    }

    #[test]
    fn container_home_is_stripped() {
        assert_eq!(
            strip_container(Path::new(
                "/Users/u/Library/Containers/com.k-lani.directorysize/Data"
            )),
            PathBuf::from("/Users/u")
        );
        assert_eq!(
            strip_container(Path::new("/home/u")),
            PathBuf::from("/home/u")
        );
    }

    #[test]
    fn classify_matches_home_children() {
        let mut t = T::new("/home/u");
        let home = PathBuf::from("/home/u");
        let lib = t.add(NodeId::ROOT, "Library", true, 0, NOW);
        let caches = t.add(lib, "Caches", true, 0, NOW);
        let app = t.add(caches, "x", true, 0, NOW);
        let rules = builtin_rules();
        let ri = classify(&t.store, app, &rules, Some(&home)).unwrap();
        assert_eq!(rules[ri].id, "app-caches");
        assert!(classify(&t.store, caches, &rules, Some(&home)).is_none());
    }
}
#[cfg(test)]
mod exceptions {
    use super::*;
    #[test]
    fn exception_is_path_bound_and_protects_parents_and_children() {
        let base = std::env::temp_dir().join("test ä");
        let p = base.join("archive");
        let config = format!(
            "cleanup_ignore={}",
            crate::json::Json::str(p.to_str().unwrap()).to_string_compact()
        );
        assert!(ignored_from_config("cleanup_disabled=trash").is_empty());
        let list = ignored_from_config(&config);
        assert!(overlaps_ignored(&base, &list));
        assert!(overlaps_ignored(&p.join("nested"), &list));
        assert!(!overlaps_ignored(&base.join("renamed"), &list));
    }
}
