use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// `true`: Aktionen landen in `actions.log` (Standard). `false`: nur im Speicher dieses
/// Prozesses ("nur diese Sitzung") – Log-Ansicht und Rückgängig funktionieren trotzdem.
static PERSIST: AtomicBool = AtomicBool::new(true);
/// Sitzungs-Protokoll (älteste zuerst), nur aktiv wenn `PERSIST == false`.
static SESSION_LOG: Mutex<Vec<ActionLogEntry>> = Mutex::new(Vec::new());
const SESSION_LOG_CAP: usize = 1000;
static APP_STORAGE_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

/// Sets the application-container directory before reading settings or writing the action log.
pub fn set_app_storage_directory(directory: PathBuf) {
    let _ = APP_STORAGE_DIRECTORY.set(directory);
}

pub(crate) fn app_storage_directory() -> Option<&'static Path> {
    APP_STORAGE_DIRECTORY.get().map(PathBuf::as_path)
}

/// Recoverable trash inside the application container, when one is configured.
pub fn app_trash_directory() -> Option<PathBuf> {
    app_storage_directory().map(|directory| directory.join("Trash"))
}

/// Art der protokollierten Dateisystem-Aktion.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ActionKind {
    Hardlink,
    LinkReference,
    LinkChanged,
    LinkProtect,
    LinkUnprotect,
    Detach,
    Trash,
    Permanent,
    PartialPermanent,
    Move,
    Copy,
    Restore,
    /// Umbenennen: `source` = alter Pfad, `destination` = neuer Pfad.
    Rename,
    /// Neuer Ordner: `source` = angelegter Ordner, kein Ziel.
    Mkdir,
    /// Ordner-Abgleich: `source` → `destination` (Zusammenfassung; Papierkorb-Einträge einzeln).
    Sync,
}

impl ActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hardlink => "HARDLINK",
            Self::LinkReference => "LINK_REFERENCE",
            Self::LinkProtect => "LINK_PROTECT",
            Self::LinkUnprotect => "LINK_UNPROTECT",
            Self::LinkChanged => "LINK_CHANGED",
            Self::Detach => "DETACH",
            Self::Trash => "TRASH",
            Self::Permanent => "PERMANENT",
            Self::PartialPermanent => "PARTIAL_PERMANENT",
            Self::Move => "MOVE",
            Self::Copy => "COPY",
            Self::Restore => "RESTORE",
            Self::Rename => "RENAME",
            Self::Mkdir => "MKDIR",
            Self::Sync => "SYNC",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "HARDLINK" => Some(Self::Hardlink),
            "LINK_REFERENCE" => Some(Self::LinkReference),
            "LINK_PROTECT" => Some(Self::LinkProtect),
            "LINK_UNPROTECT" => Some(Self::LinkUnprotect),
            "LINK_CHANGED" => Some(Self::LinkChanged),
            "DETACH" => Some(Self::Detach),
            "TRASH" => Some(Self::Trash),
            "PERMANENT" => Some(Self::Permanent),
            "PARTIAL_PERMANENT" => Some(Self::PartialPermanent),
            "MOVE" => Some(Self::Move),
            "COPY" => Some(Self::Copy),
            "RESTORE" => Some(Self::Restore),
            "RENAME" => Some(Self::Rename),
            "MKDIR" => Some(Self::Mkdir),
            "SYNC" => Some(Self::Sync),
            _ => None,
        }
    }

    /// True für Aktionen, die direkt über „Rückgängig“ wiederhergestellt werden können.
    pub fn is_reversible(self) -> bool {
        matches!(
            self,
            Self::Move | Self::Trash | Self::Copy | Self::Rename | Self::Mkdir
        )
    }
}

/// Ermittelt das Home-Verzeichnis plattformübergreifend (`HOME` oder Windows `USERPROFILE`).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|s| !s.is_empty()))
        .map(PathBuf::from)
}

/// Erweitert ein führendes `~` / `~/` / `~\` zum Home-Verzeichnis.
pub fn expand_tilde_path(raw: &str) -> PathBuf {
    if raw == "~" {
        if let Some(h) = home_dir() {
            return h;
        }
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(h) = home_dir() {
            return h.join(rest);
        }
    }
    PathBuf::from(raw)
}

/// Liest `audit_log_enabled` aus `settings.conf` (Standard: `true`).
pub fn audit_log_enabled_from_config() -> bool {
    let Some(content) = settings_conf_path().and_then(|p| fs::read_to_string(p).ok()) else {
        return true;
    };
    for line in content.lines() {
        if let Some((k, v)) = line.trim().split_once('=') {
            if k.trim() == "audit_log_enabled" {
                return !matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "false" | "0" | "no" | "off"
                );
            }
        }
    }
    true
}

/// Liefert den gemeinsamen Konfigurationspfad (`~/.config/k-dirsize/settings.conf`).
pub fn settings_conf_path() -> Option<PathBuf> {
    if let Some(directory) = APP_STORAGE_DIRECTORY.get() {
        return Some(directory.join("settings.conf"));
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("k-dirsize/settings.conf"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return Some(PathBuf::from(home).join(".config/k-dirsize/settings.conf"));
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            return Some(PathBuf::from(appdata).join("k-dirsize/settings.conf"));
        }
    }
    None
}

/// Modular abschaltbare MC-/Commander-Zusatzfunktionen (persistiert in `settings.conf`).
/// Jedes Modul lässt sich einzeln in TUI- und GUI-Einstellungen an- oder abschalten,
/// damit die Oberfläche jederzeit so schlank oder so mächtig bleibt wie gewünscht.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct McFeatures {
    /// Umbenennen (`Shift+F6`/`R`) & Neue Datei im Editor (`Shift+F4`/`n`)
    pub file_ops: bool,
    /// Live-Filter (`/`), RAM-Baumsuche (`f`) & Versteckte Dateien (`.`)
    pub search_filter: bool,
    /// Wildcard-Muster-Auswahl (`+`/`-`/`*`) & Verzeichnisvergleich im Split (`=`)
    pub batch_select: bool,
    /// Shell-Befehl (`!`) & Subshell (`Strg+O`)
    pub shell_tools: bool,
    /// Attribute/`chmod` (`a`), Symlink (`L`), Archive (`A`) & Ordner-Lesezeichen (`b`)
    pub pro_extras: bool,
}

impl Default for McFeatures {
    fn default() -> Self {
        Self::all()
    }
}

impl McFeatures {
    pub const fn all() -> Self {
        Self {
            file_ops: true,
            search_filter: true,
            batch_select: true,
            shell_tools: true,
            pro_extras: true,
        }
    }

    pub const fn minimal() -> Self {
        Self {
            file_ops: false,
            search_filter: false,
            batch_select: false,
            shell_tools: false,
            pro_extras: false,
        }
    }

    pub fn any_enabled(self) -> bool {
        self.file_ops
            || self.search_filter
            || self.batch_select
            || self.shell_tools
            || self.pro_extras
    }

    pub fn enabled_count(self) -> usize {
        usize::from(self.file_ops)
            + usize::from(self.search_filter)
            + usize::from(self.batch_select)
            + usize::from(self.shell_tools)
            + usize::from(self.pro_extras)
    }
}

/// Partielle Konfigurations-Aktualisierung für `~/.config/k-dirsize/settings.conf`
/// (behält alle anderen GUI-Einstellungen unberührt).
#[derive(Default)]
pub struct SharedSettingsPatch<'a> {
    pub default_mode: Option<&'a str>,
    pub lang: Option<&'a str>,
    pub heatmap_preset: Option<&'a str>,
    pub ctrl_c_copy: Option<bool>,
    pub editor_line_numbers: Option<bool>,
    pub editor_word_wrap: Option<bool>,
    pub audit_log_enabled: Option<bool>,
    pub default_sort: Option<&'a str>,
    pub start_split: Option<bool>,
    pub mc_features: Option<McFeatures>,
    pub move_targets: Option<&'a [MoveTarget]>,
    pub active_move_target: Option<usize>,
    pub bookmarks: Option<&'a [MoveTarget]>,
}

/// Aktualisiert gezielt ausgewählte Felder in `~/.config/k-dirsize/settings.conf`,
/// ohne übrige GUI-Einstellungen zu verlieren!
pub fn save_shared_settings_patch(patch: &SharedSettingsPatch<'_>) -> Result<(), String> {
    let Some(path) = settings_conf_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let mut kept_lines: Vec<String> = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if let Some((k, _)) = trimmed.split_once('=') {
            let key = k.trim();
            let replace = (key == "default_mode" && patch.default_mode.is_some())
                || (key == "lang" && patch.lang.is_some())
                || (key == "heatmap_preset" && patch.heatmap_preset.is_some())
                || (key == "ctrl_c_copy" && patch.ctrl_c_copy.is_some())
                || (key == "editor_line_numbers" && patch.editor_line_numbers.is_some())
                || (key == "editor_word_wrap" && patch.editor_word_wrap.is_some())
                || (key == "audit_log_enabled" && patch.audit_log_enabled.is_some())
                || (key == "default_sort" && patch.default_sort.is_some())
                || (key == "start_split" && patch.start_split.is_some())
                || (patch.mc_features.is_some()
                    && matches!(
                        key,
                        "feat_file_ops"
                            | "feat_search_filter"
                            | "feat_batch_select"
                            | "feat_shell_tools"
                            | "feat_pro_extras"
                    ))
                || (key == "move_target" && patch.move_targets.is_some())
                || (key == "active_move_target" && patch.active_move_target.is_some())
                || (key == "bookmark" && patch.bookmarks.is_some());
            if replace {
                continue;
            }
        }
        kept_lines.push(line.to_string());
    }

    if kept_lines.is_empty() {
        kept_lines.push("# K-LANI DirectorySize (k-dirsize) Einstellungen".to_string());
    }
    if let Some(m) = patch.default_mode {
        kept_lines.push(format!("default_mode={m}"));
    }
    if let Some(l) = patch.lang {
        kept_lines.push(format!("lang={l}"));
    }
    if let Some(hm) = patch.heatmap_preset {
        kept_lines.push(format!("heatmap_preset={hm}"));
    }
    if let Some(c) = patch.ctrl_c_copy {
        kept_lines.push(format!("ctrl_c_copy={c}"));
    }
    if let Some(ln) = patch.editor_line_numbers {
        kept_lines.push(format!("editor_line_numbers={ln}"));
    }
    if let Some(ww) = patch.editor_word_wrap {
        kept_lines.push(format!("editor_word_wrap={ww}"));
    }
    if let Some(log_on) = patch.audit_log_enabled {
        kept_lines.push(format!("audit_log_enabled={log_on}"));
    }
    if let Some(ds) = patch.default_sort {
        kept_lines.push(format!("default_sort={ds}"));
    }
    if let Some(ss) = patch.start_split {
        kept_lines.push(format!("start_split={ss}"));
    }
    if let Some(f) = patch.mc_features {
        kept_lines.push(format!("feat_file_ops={}", f.file_ops));
        kept_lines.push(format!("feat_search_filter={}", f.search_filter));
        kept_lines.push(format!("feat_batch_select={}", f.batch_select));
        kept_lines.push(format!("feat_shell_tools={}", f.shell_tools));
        kept_lines.push(format!("feat_pro_extras={}", f.pro_extras));
    }
    if let Some(idx) = patch.active_move_target {
        kept_lines.push(format!("active_move_target={idx}"));
    }
    if let Some(targets) = patch.move_targets {
        for mt in targets {
            kept_lines.push(format!("move_target={}", mt.to_config_value()));
        }
    }
    if let Some(bms) = patch.bookmarks {
        for bm in bms {
            kept_lines.push(format!("bookmark={}", bm.to_config_value()));
        }
    }

    let mut out = kept_lines.join("\n");
    out.push('\n');
    fs::write(path, out).map_err(|e| e.to_string())
}

/// Ein gespeichertes Schnell-Verschiebeziel (`~/.config/k-dirsize/settings.conf`).
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct MoveTarget {
    pub label: String,
    pub path: PathBuf,
}

impl MoveTarget {
    pub fn new(label: impl Into<String>, path: PathBuf) -> Self {
        let raw_label = label.into();
        let trimmed = raw_label.trim();
        let label = if trimmed.is_empty() {
            Self::default_label_for(&path)
        } else {
            trimmed.replace(['|', '\n', '\r'], " ")
        };
        Self { label, path }
    }

    pub fn default_label_for(path: &Path) -> String {
        path.file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| path.to_string_lossy().into_owned())
    }

    pub fn to_config_value(&self) -> String {
        let lbl = self.label.replace(['|', '\n', '\r'], " ");
        let p = self.path.to_string_lossy().replace(['\n', '\r'], "");
        format!("{lbl}|{p}")
    }

    pub fn from_config_value(v: &str) -> Option<Self> {
        let v = v.trim();
        if v.is_empty() {
            return None;
        }
        if let Some((lbl, p)) = v.split_once('|') {
            let p = p.trim();
            if p.is_empty() {
                return None;
            }
            Some(Self::new(lbl, PathBuf::from(p)))
        } else {
            let pb = PathBuf::from(v);
            Some(Self::new(Self::default_label_for(&pb), pb))
        }
    }
}

/// Ein Eintrag im persistenten Lösch-/Aktions-Protokoll (`~/.local/share/k-dirsize/actions.log`).
#[derive(Clone, Debug)]
pub struct ActionLogEntry {
    pub timestamp: String,
    pub kind: ActionKind,
    pub bytes: u64,
    pub items: u32,
    pub source: PathBuf,
    pub destination: Option<PathBuf>,
    // Stored locally, never returned as an MCP identifier.
    undo_stamp: Option<String>,
    /// Optional local hard-link evidence. Never exported by MCP.
    pub link_proof: Option<String>,
}

fn undo_stamp(path: &Path) -> Option<String> {
    let s = crate::snapshot::stamp(path).ok()?;
    Some(s.undo_key())
}

impl ActionLogEntry {
    /// Lässt sich dieser Eintrag jetzt noch rückgängig machen (Dateien noch dort, wo das Log sie erwartet)?
    pub fn can_undo(&self) -> bool {
        let target = if self.kind == ActionKind::Mkdir {
            Some(&self.source)
        } else {
            self.destination.as_ref()
        };
        if let Some(expected) = &self.undo_stamp {
            if target.and_then(|p| undo_stamp(p)).as_ref() != Some(expected) {
                return false;
            }
        } else if matches!(self.kind, ActionKind::Copy | ActionKind::Mkdir) {
            // Legacy rows cannot prove which object now occupies this name.
            return false;
        }
        let dest_there = self
            .destination
            .as_ref()
            .is_some_and(|d| fs::symlink_metadata(d).is_ok());
        let src_there = fs::symlink_metadata(&self.source).is_ok();
        match self.kind {
            ActionKind::Move | ActionKind::Trash | ActionKind::Rename => dest_there && !src_there,
            // Kopie wird in den Papierkorb gelegt; das Original bleibt unberührt.
            ActionKind::Copy => dest_there,
            ActionKind::Mkdir => self.source.is_dir(),
            ActionKind::Permanent
            | ActionKind::PartialPermanent
            | ActionKind::Restore
            | ActionKind::Sync
            | ActionKind::Detach
            | ActionKind::LinkReference
            | ActionKind::LinkProtect
            | ActionKind::LinkUnprotect
            | ActionKind::LinkChanged
            | ActionKind::Hardlink => false,
        }
    }

    pub fn now(
        kind: ActionKind,
        bytes: u64,
        items: u32,
        source: PathBuf,
        destination: Option<PathBuf>,
    ) -> Self {
        let undo_stamp = if kind == ActionKind::Mkdir {
            undo_stamp(&source)
        } else if kind.is_reversible() {
            destination.as_deref().and_then(undo_stamp)
        } else {
            None
        };
        Self {
            undo_stamp,
            link_proof: None,
            timestamp: format_utc_timestamp_now(),
            kind,
            bytes,
            items,
            source,
            destination,
        }
    }
}

/// Zero-Dependency Append-Only Audit-Log (Tab-separiert, sicher bei Leerzeichen in Pfaden).
pub struct ActionLog;

impl ActionLog {
    pub fn default_path() -> Option<PathBuf> {
        if let Some(directory) = APP_STORAGE_DIRECTORY.get() {
            return Some(directory.join("actions.log"));
        }
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return Some(PathBuf::from(xdg).join("k-dirsize/actions.log"));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return Some(PathBuf::from(home).join(".local/share/k-dirsize/actions.log"));
            }
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.is_empty() {
                return Some(PathBuf::from(appdata).join("k-dirsize/actions.log"));
            }
        }
        None
    }

    /// Schaltet zwischen Datei-Protokoll und "nur diese Sitzung" (im Speicher) um.
    pub fn set_persistent(persist: bool) {
        PERSIST.store(persist, Ordering::Relaxed);
    }

    /// `true`, wenn Aktionen in `actions.log` gespeichert werden.
    pub fn is_persistent() -> bool {
        PERSIST.load(Ordering::Relaxed)
    }

    pub fn append(entry: &ActionLogEntry) -> Result<(), String> {
        if !Self::is_persistent() {
            let mut log = SESSION_LOG.lock().unwrap_or_else(|e| e.into_inner());
            log.push(entry.clone());
            if log.len() > SESSION_LOG_CAP {
                let excess = log.len() - SESSION_LOG_CAP;
                log.drain(..excess);
            }
            return Ok(());
        }
        let Some(path) = Self::default_path() else {
            return Ok(());
        };
        Self::append_to_path(&path, entry)
    }

    /// Löscht das Protokoll vollständig (Sitzungs-Protokoll und `actions.log`).
    pub fn clear() -> Result<(), String> {
        crate::cleanup::history::clear()?;
        SESSION_LOG
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let Some(path) = Self::default_path() else {
            return Ok(());
        };
        Self::clear_at_path(&path)
    }

    pub fn clear_at_path(path: &std::path::Path) -> Result<(), String> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Protokoll konnte nicht gelöscht werden: {e}")),
        }
    }

    pub fn append_to_path(path: &std::path::Path, entry: &ActionLogEntry) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| e.to_string())?;

        // A lossy path is unsafe for undo. Version only rows needing escapes,
        // keeping ordinary TSV records readable by older versions.
        let path_text = |p: &Path| {
            p.to_str()
                .map(str::to_owned)
                .ok_or("Cannot log a non-UTF-8 path losslessly")
        };
        let mut src = path_text(&entry.source)?;
        let mut dst = entry
            .destination
            .as_deref()
            .map(path_text)
            .transpose()?
            .unwrap_or_default();
        let mut kind = entry.kind.as_str().to_owned();
        if src.contains(['\t', '\n', '\r']) || dst.contains(['\t', '\n', '\r']) {
            kind.insert_str(0, "ESC:");
            src = crate::json::Json::str(src).to_string_compact();
            dst = crate::json::Json::str(dst).to_string_compact();
        }

        let proof = entry.link_proof.as_deref().unwrap_or("");
        if proof.contains(['\t', '\r', '\n']) {
            return Err("Invalid hard-link record".into());
        }
        let row = format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            entry.timestamp,
            kind,
            entry.bytes,
            entry.items,
            src,
            dst,
            entry.undo_stamp.as_deref().unwrap_or(""),
            proof
        );
        f.write_all(row.as_bytes()).map_err(|e| e.to_string())
    }

    /// Liest die letzten `limit` Einträge (neueste zuerst!).
    pub fn read_recent(limit: usize) -> Vec<ActionLogEntry> {
        Self::read_recent_matching(limit, |_| true)
    }

    pub fn read_recent_matching(
        limit: usize,
        visible: impl Fn(&ActionLogEntry) -> bool,
    ) -> Vec<ActionLogEntry> {
        if !Self::is_persistent() {
            let log = SESSION_LOG.lock().unwrap_or_else(|e| e.into_inner());
            return log
                .iter()
                .rev()
                .filter(|e| visible(e))
                .take(limit)
                .cloned()
                .collect();
        }
        let Some(path) = Self::default_path() else {
            return Vec::new();
        };
        Self::read_recent_matching_from_path(&path, limit, visible)
    }

    pub fn read_recent_from_path(path: &std::path::Path, limit: usize) -> Vec<ActionLogEntry> {
        Self::read_recent_matching_from_path(path, limit, |_| true)
    }

    fn read_recent_matching_from_path(
        path: &Path,
        limit: usize,
        visible: impl Fn(&ActionLogEntry) -> bool,
    ) -> Vec<ActionLogEntry> {
        let Ok(content) = fs::read_to_string(path) else {
            return Vec::new();
        };

        content
            .lines()
            .rev()
            .filter_map(|line| {
                let mut cols = line.split('\t');
                let timestamp = cols.next()?.to_string();
                let tag = cols.next()?;
                let kind = ActionKind::parse(tag.strip_prefix("ESC:").unwrap_or(tag))?;
                let decode = |s: &str| {
                    if tag.starts_with("ESC:") {
                        crate::json::parse(s).ok()?.as_str().map(PathBuf::from)
                    } else {
                        Some(PathBuf::from(s))
                    }
                };
                let bytes: u64 = cols.next()?.parse().ok()?;
                let items: u32 = cols.next()?.parse().ok()?;
                let source = decode(cols.next()?)?;
                let dst = decode(cols.next().unwrap_or(""))?;
                let destination = (!dst.as_os_str().is_empty()).then_some(dst);
                Some(ActionLogEntry {
                    undo_stamp: cols.next().filter(|v| !v.is_empty()).map(str::to_owned),
                    link_proof: cols.next().filter(|v| !v.is_empty()).map(str::to_owned),
                    timestamp,
                    kind,
                    bytes,
                    items,
                    source,
                    destination,
                })
            })
            .filter(visible)
            .take(limit)
            .collect()
    }
}

fn format_utc_timestamp_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{} UTC", crate::format::format_utc_datetime(secs, ' '))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_does_not_target_a_replacement_at_the_same_path() {
        let d = crate::temp_dir::TempDir::new().unwrap();
        let copy = d.path().join("copy");
        fs::write(&copy, "old").unwrap();
        let entry = ActionLogEntry::now(
            ActionKind::Copy,
            3,
            1,
            d.path().join("src"),
            Some(copy.clone()),
        );
        let log = d.path().join("actions.log");
        ActionLog::append_to_path(&log, &entry).unwrap();
        let entry = ActionLog::read_recent_from_path(&log, 1).pop().unwrap();
        assert!(entry.can_undo());
        fs::rename(&copy, d.path().join("moved")).unwrap();
        fs::write(&copy, "new").unwrap();
        assert!(!entry.can_undo());
    }

    #[test]
    fn audit_log_roundtrip_and_newest_first() {
        let dir = std::env::temp_dir().join(format!("k-dirsize-audit-test-{}", std::process::id()));
        let log_path = dir.join("actions.log");
        let _ = fs::remove_file(&log_path);

        let e1 = ActionLogEntry::now(
            ActionKind::Trash,
            4096,
            1,
            PathBuf::from("/d/Meine Modelle/llama 3.gguf"),
            Some(PathBuf::from("/d/.Trash-1000/files/llama 3.gguf")),
        );
        let e2 = ActionLogEntry::now(
            ActionKind::Permanent,
            1024 * 1024,
            42,
            PathBuf::from("/d/tmp/old\tbuild"),
            None,
        );
        ActionLog::append_to_path(&log_path, &e1).unwrap();
        ActionLog::append_to_path(&log_path, &e2).unwrap();

        let recent = ActionLog::read_recent_from_path(&log_path, 10);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].kind, ActionKind::Permanent);
        assert_eq!(recent[0].bytes, 1024 * 1024);
        assert_eq!(recent[0].items, 42);
        assert_eq!(recent[0].source, PathBuf::from("/d/tmp/old\tbuild"));
        assert!(recent[0].destination.is_none());

        assert_eq!(recent[1].kind, ActionKind::Trash);
        assert_eq!(
            recent[1].source,
            PathBuf::from("/d/Meine Modelle/llama 3.gguf")
        );
        assert_eq!(
            recent[1].destination,
            Some(PathBuf::from("/d/.Trash-1000/files/llama 3.gguf"))
        );

        ActionLog::clear_at_path(&log_path).unwrap();
        assert!(!log_path.exists());
        assert!(ActionLog::read_recent_from_path(&log_path, 10).is_empty());
        // Zweites Löschen auf bereits gelöschtem Log darf keinen Fehler werfen
        ActionLog::clear_at_path(&log_path).unwrap();

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_only_log_stays_in_memory() {
        // Einziger Test, der den globalen Schalter umlegt; nutzt eine eigene XDG-Umgebung
        // nicht, weil im Sitzungsmodus gar keine Datei angefasst wird.
        ActionLog::set_persistent(false);
        let before = ActionLog::read_recent(usize::MAX).len();
        for i in 0..3u64 {
            let e = ActionLogEntry::now(
                ActionKind::Trash,
                i,
                1,
                PathBuf::from(format!("/tmp/session-test-{i}")),
                None,
            );
            ActionLog::append(&e).unwrap();
        }
        let recent = ActionLog::read_recent(2);
        assert_eq!(recent.len(), 2);
        assert_eq!(
            recent[0].source,
            PathBuf::from("/tmp/session-test-2"),
            "newest first"
        );
        assert_eq!(ActionLog::read_recent(usize::MAX).len(), before + 3);
        // Kappung
        for i in 0..(SESSION_LOG_CAP as u64 + 5) {
            let e = ActionLogEntry::now(ActionKind::Copy, i, 1, PathBuf::from("/x"), None);
            ActionLog::append(&e).unwrap();
        }
        assert_eq!(ActionLog::read_recent(usize::MAX).len(), SESSION_LOG_CAP);
        SESSION_LOG.lock().unwrap().clear();
        ActionLog::set_persistent(true);
    }
}
