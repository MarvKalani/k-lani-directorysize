//! Ordner, die beim Scannen ausgelassen werden: feste Pfade oder Muster.
//!
//! Gespeichert in `settings.conf` als `scan_exclude=<art>|<pfad oder muster>`, eine Zeile je
//! Eintrag. Ausgelassene Ordner werden nicht geöffnet; der Baum zeigt sie als „ausgelassen“.

use crate::mc_tools::wildcard_match;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Woher ein Eintrag stammt.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExcludeKind {
    /// Vom Benutzer eingetragen.
    Manual,
    /// Aus dem letzten Scan übernommen: Ordner, die das System nicht lesen ließ.
    Denied,
}

impl ExcludeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Denied => "denied",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "manual" => Some(Self::Manual),
            "denied" => Some(Self::Denied),
            _ => None,
        }
    }
}

/// Ein Eintrag der Ausschlussliste.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExcludeEntry {
    pub kind: ExcludeKind,
    /// Absoluter Pfad oder Muster mit `*`/`?`. Muster ohne `/` gelten für den Ordnernamen
    /// (`node_modules`, `*.photoslibrary`), Muster mit `/` für den ganzen Pfad
    /// (`/Volumes/*/Backups`).
    pub value: String,
}

impl ExcludeEntry {
    pub fn new(kind: ExcludeKind, value: &str) -> Option<Self> {
        let value = normalize(value)?;
        Some(Self { kind, value })
    }

    pub fn is_pattern(&self) -> bool {
        is_pattern(&self.value)
    }

    pub fn to_config_value(&self) -> String {
        format!("{}|{}", self.kind.as_str(), self.value)
    }

    pub fn from_config_value(s: &str) -> Option<Self> {
        let (kind, value) = s.split_once('|')?;
        Self::new(ExcludeKind::parse(kind.trim())?, value)
    }
}

fn is_pattern(s: &str) -> bool {
    s.contains('*') || s.contains('?')
}

/// Prüft und vereinheitlicht einen Eintrag. Abgelehnt werden leere Einträge, relative Pfade
/// und Muster, die (fast) alles träfen.
fn normalize(raw: &str) -> Option<String> {
    let mut v = raw.trim().to_string();
    while v.len() > 1 && (v.ends_with('/') || v.ends_with('\\')) {
        v.pop();
    }
    if v.is_empty() {
        return None;
    }
    if is_pattern(&v) {
        // Muss mindestens ein echtes Zeichen außer Platzhaltern und Trennern enthalten.
        let meaningful = v.chars().any(|c| !matches!(c, '*' | '?' | '/' | '\\'));
        return meaningful.then_some(v);
    }
    let p = Path::new(&v);
    if p.is_absolute() && p.parent().is_some() {
        Some(v)
    } else {
        // Ein Name ohne Platzhalter gilt als Ordnername, kein Pfad: nur ohne Trenner erlaubt.
        (!v.contains('/') && !v.contains('\\')).then_some(v)
    }
}

/// Fertig aufbereitete Ausschlussliste für den Scanner.
#[derive(Clone, Debug, Default)]
pub struct ExcludeSet {
    paths: HashSet<PathBuf>,
    names: HashSet<String>,
    name_patterns: Vec<String>,
    path_patterns: Vec<String>,
}

impl ExcludeSet {
    pub fn new<'a>(entries: impl IntoIterator<Item = &'a ExcludeEntry>) -> Self {
        let mut set = Self::default();
        for e in entries {
            let v = &e.value;
            let has_sep = v.contains('/') || v.contains('\\');
            match (is_pattern(v), has_sep) {
                (false, true) => {
                    set.paths.insert(PathBuf::from(v));
                }
                (false, false) => {
                    set.names.insert(v.to_lowercase());
                }
                (true, false) => set.name_patterns.push(v.clone()),
                (true, true) => set.path_patterns.push(v.clone()),
            }
        }
        set
    }

    /// Number of entries (paths, names and patterns).
    pub fn len(&self) -> usize {
        self.paths.len() + self.names.len() + self.name_patterns.len() + self.path_patterns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
            && self.names.is_empty()
            && self.name_patterns.is_empty()
            && self.path_patterns.is_empty()
    }

    /// Soll dieser Ordner ausgelassen werden?
    pub fn matches(&self, path: &Path) -> bool {
        if self.is_empty() {
            return false;
        }
        if self.paths.contains(path) {
            return true;
        }
        if !self.names.is_empty() || !self.name_patterns.is_empty() {
            if let Some(name) = path.file_name().map(|n| n.to_string_lossy()) {
                if self.names.contains(&name.to_lowercase()) {
                    return true;
                }
                if self.name_patterns.iter().any(|p| wildcard_match(p, &name)) {
                    return true;
                }
            }
        }
        if !self.path_patterns.is_empty() {
            let full = path.to_string_lossy();
            if self.path_patterns.iter().any(|p| wildcard_match(p, &full)) {
                return true;
            }
        }
        false
    }
}

/// Einstellungsschlüssel in `settings.conf` (eine Zeile je Eintrag).
pub const SETTINGS_KEY: &str = "scan_exclude";

/// Liest die Ausschlussliste aus `settings.conf` (geteilt von GUI und TUI).
pub fn load_from_settings() -> Vec<ExcludeEntry> {
    crate::settings_conf_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|text| parse_settings(&text))
        .unwrap_or_default()
}

/// Alle `scan_exclude=`-Zeilen eines Einstellungstexts, ohne Doppelte.
pub fn parse_settings(text: &str) -> Vec<ExcludeEntry> {
    let mut out: Vec<ExcludeEntry> = Vec::new();
    for line in text.lines() {
        if let Some((k, v)) = line.trim().split_once('=') {
            if k.trim() == SETTINGS_KEY {
                if let Some(e) = ExcludeEntry::from_config_value(v) {
                    if !out.iter().any(|o| o.value == e.value) {
                        out.push(e);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Absoluter Pfad auf dem laufenden System: `/a/b` bleibt unter Unix, wird unter Windows
    /// zu `C:\a\b` (`/a/b` hat dort kein Laufwerk und gilt nicht als absolut).
    fn abs(p: &str) -> String {
        if cfg!(windows) {
            format!("C:{}", p.replace('/', "\\"))
        } else {
            p.to_string()
        }
    }

    fn set(values: &[String]) -> ExcludeSet {
        let entries: Vec<ExcludeEntry> = values
            .iter()
            .map(|v| ExcludeEntry::new(ExcludeKind::Manual, v).unwrap())
            .collect();
        ExcludeSet::new(&entries)
    }

    #[test]
    fn rejects_empty_relative_and_catch_all_entries() {
        for bad in ["", "  ", "*", "**", "/*", "?/*", "a/b", "../x"] {
            assert!(
                ExcludeEntry::new(ExcludeKind::Manual, bad).is_none(),
                "{bad}"
            );
        }
        for good in [
            abs("/Users/me/Library/Mail"),
            "node_modules".into(),
            "*.photoslibrary".into(),
            "/Volumes/*/Backups".into(),
        ] {
            assert!(
                ExcludeEntry::new(ExcludeKind::Manual, &good).is_some(),
                "{good}"
            );
        }
        assert_eq!(
            ExcludeEntry::new(ExcludeKind::Manual, &abs("/tmp/x/"))
                .unwrap()
                .value,
            abs("/tmp/x")
        );
    }

    #[test]
    fn config_value_round_trips() {
        let e = ExcludeEntry::new(ExcludeKind::Denied, &abs("/a|b/c")).unwrap();
        assert_eq!(e.to_config_value(), format!("denied|{}", abs("/a|b/c")));
        assert_eq!(
            ExcludeEntry::from_config_value(&e.to_config_value()),
            Some(e)
        );
        assert_eq!(ExcludeEntry::from_config_value("other|/x"), None);
    }

    #[test]
    fn parses_settings_lines_without_duplicates() {
        let (a, b) = (abs("/a"), abs("/b"));
        let text = format!(
            "lang=de\nscan_exclude=manual|{a}\nscan_exclude=denied|{b}\nscan_exclude=denied|{a}\nscan_exclude=bogus\n"
        );
        let v = parse_settings(&text);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].kind, ExcludeKind::Manual);
        assert_eq!(v[1].value, b);
    }

    #[test]
    fn matches_paths_names_and_patterns() {
        let s = set(&[
            abs("/data/skip"),
            "node_modules".into(),
            "*.photoslibrary".into(),
            "/Volumes/*/Backups".into(),
        ]);
        assert!(s.matches(Path::new(&abs("/data/skip"))));
        assert!(!s.matches(Path::new(&abs("/data/skip2"))));
        assert!(!s.matches(Path::new(&abs("/data"))));
        assert!(s.matches(Path::new("/x/y/node_modules")));
        assert!(s.matches(Path::new("/x/Node_Modules")));
        assert!(s.matches(Path::new("/Users/me/Pictures/Fotos.photoslibrary")));
        assert!(s.matches(Path::new("/Volumes/Disk A/Backups")));
        assert!(!s.matches(Path::new("/Volumes/Disk A/Other")));
        assert!(!ExcludeSet::default().matches(Path::new("/anything")));
    }
}
