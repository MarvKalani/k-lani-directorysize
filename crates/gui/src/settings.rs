use crate::i18n::Lang;
use dirsize_core::cleanup::CustomRule;
use dirsize_core::exclude::ExcludeEntry;
use dirsize_core::{McFeatures, MoveTarget};
use dirsize_scanner::BackendKind;
use dirsize_viewmodel::{DefaultSort, SizeMode};
use std::fs;
use std::path::PathBuf;

/// Einheitensystem für die Größenanzeige.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SizeUnitStyle {
    /// 1024er-Basis als KB / MB / GB / TB (binäre Kurzform)
    BinaryShort,
    /// 1024er-Basis als KiB / MiB / GiB / TiB (IEC)
    BinaryIec,
    /// 1000er-Basis als kB / MB / GB / TB (SI-Dezimal wie Linux/macOS/SSD-Hersteller)
    DecimalSi,
}

impl SizeUnitStyle {
    fn as_str(self) -> &'static str {
        match self {
            Self::BinaryShort => "binary_short",
            Self::BinaryIec => "binary_iec",
            Self::DecimalSi => "decimal_si",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "binary_short" => Some(Self::BinaryShort),
            "binary_iec" => Some(Self::BinaryIec),
            "decimal_si" => Some(Self::DecimalSi),
            _ => None,
        }
    }
}

/// Ansicht, mit der die Desktop-App startet.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum StartView {
    /// Ordner-Ansicht (Details)
    Folders,
    Ring,
    /// Top-100 größte Dateien
    TopFiles,
    /// Dateitypen
    FileTypes,
    /// Aufräumen (Funde)
    Cleanup,
}

impl StartView {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Folders => "folders",
            Self::Ring => "ring",
            Self::TopFiles => "top-files",
            Self::FileTypes => "file-types",
            Self::Cleanup => "cleanup",
        }
    }

    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "folders" | "details" => Some(Self::Folders),
            "top-files" | "top_files" | "top" => Some(Self::TopFiles),
            "file-types" | "file_types" | "extensions" => Some(Self::FileTypes),
            "cleanup" => Some(Self::Cleanup),
            "ring" => Some(Self::Ring),
            _ => None,
        }
    }
}

/// Standard-Startmodus für das universelle Kommando `k-dirsize`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum LaunchMode {
    /// Auf dem Desktop GUI, über SSH/Headless automatisch Terminal-TUI
    Auto,
    /// Immer Desktop-GUI starten
    Gui,
    /// Immer Terminal-TUI starten (öffnet bei Klick aufs Desktop-Icon automatisch ein Terminal)
    Tui,
}

impl LaunchMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gui => "gui",
            Self::Tui => "tui",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "gui" => Some(Self::Gui),
            "tui" => Some(Self::Tui),
            _ => None,
        }
    }
}

/// Konfigurierbare Heatmap-Farbpalette.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum HeatmapPreset {
    Accent,
    /// Warmes Gelb (groß) → Ruhiges Grün (klein)
    YellowGreen,
    /// Modern kühl: Cyan (groß) → Slate-Blau (klein)
    CyanBlue,
    /// Modern violett: Violett (groß) → Indigo (klein)
    VioletIndigo,
    /// Klassisch Ampel: Rot (groß) → Gelb → Grün (klein)
    RedGreen,
    /// Benutzerdefinierte Start-/Endfarbe per Color-Picker
    Custom,
}

impl HeatmapPreset {
    fn as_str(self) -> &'static str {
        match self {
            Self::Accent => "accent",
            Self::YellowGreen => "yellow_green",
            Self::CyanBlue => "cyan_blue",
            Self::VioletIndigo => "violet_indigo",
            Self::RedGreen => "red_green",
            Self::Custom => "custom",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "accent" => Some(Self::Accent),
            "yellow_green" => Some(Self::YellowGreen),
            "cyan_blue" => Some(Self::CyanBlue),
            "violet_indigo" => Some(Self::VioletIndigo),
            "red_green" => Some(Self::RedGreen),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

/// Persistente Anwendungseinstellungen (Zero-Dependency `key=value` unter `~/.config/k-dirsize/settings.conf`).
#[derive(Clone, Debug)]
pub struct AppSettings {
    pub default_mode: LaunchMode,
    pub lang: Lang,
    pub dark_mode: bool,
    pub size_unit_style: SizeUnitStyle,
    pub percent_mode: SizeMode,
    pub heatmap_preset: HeatmapPreset,
    pub heatmap_high: [u8; 3],
    pub heatmap_low: [u8; 3],
    pub backend: BackendKind,
    pub threads: usize, // 0 = Auto
    pub one_file_system: bool,
    pub skip_pseudo_fs: bool,
    pub size_tree: bool,
    /// Folder tree and list show only entries of at least `min_size_mib`.
    pub min_size_on: bool,
    pub min_size_mib: u32,
    pub show_col_logical: bool,
    pub show_col_allocated: bool,
    pub show_col_files: bool,
    pub show_col_dirs: bool,
    pub show_col_percent: bool,
    pub show_col_mtime: bool,
    pub show_name_inline_bar: bool,
    pub ctrl_c_copy: bool,
    pub editor_line_numbers: bool,
    pub editor_word_wrap: bool,
    /// Zoom der ganzen Oberfläche in Prozent (siehe `zoom::STEPS`).
    pub ui_zoom: u16,
    pub reduce_motion: bool,
    pub name_col_width: Option<f32>,
    pub audit_log_enabled: bool,
    /// Start-Sortierung beider Panels.
    pub default_sort: DefaultSort,
    /// Beim Start direkt die Split-Ansicht (F9) öffnen.
    pub ignored_profiles: Vec<dirsize_analysis::profiles::Profile>,
    pub usage_baselines: Vec<String>,
    pub expert_start: bool,
    pub start_split: bool,
    pub start_view: StartView,
    /// Abgeschaltete eingebaute Aufräum-Regeln (Kennungen).
    pub hide_managed_cleanup: bool,
    pub photo_sessions: Vec<String>,
    pub hardlink_ignored: Vec<PathBuf>,
    pub cleanup_ignored: Vec<PathBuf>,
    pub cleanup_profiles: Vec<CleanupProfile>,
    pub cleanup_disabled: Vec<String>,
    /// Eigene Aufräum-Regeln.
    pub cleanup_rules: Vec<CustomRule>,
    /// Ordner, die beim Scannen ausgelassen werden.
    pub scan_excludes: Vec<ExcludeEntry>,
    /// Schnellzugriff (angeheftete Ordner = `bookmarks`) in der Seitenleiste zeigen.
    pub show_quick_access: bool,
    /// Geöffneten Ordner auf Änderungen von außen beobachten und automatisch aktualisieren.
    pub live_refresh: bool,
    /// Einmal am Tag bei npm nach einer neuen Version fragen.
    pub update_check: bool,
    /// Zeitpunkt der letzten Update-Prüfung (Unix-Sekunden).
    pub update_last_check: u64,
    pub mc_features: McFeatures,
    pub move_targets: Vec<MoveTarget>,
    pub active_move_target: usize,
    pub bookmarks: Vec<MoveTarget>,
}

/// Erkennt beim Erststart automatisch die System-Sprache (`de_*` → DE, sonst internationaler Standard EN).
pub fn detect_system_lang() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim().to_ascii_lowercase();
            if !trimmed.is_empty() && trimmed != "c" && trimmed != "posix" {
                return if trimmed.starts_with("de") {
                    Lang::De
                } else {
                    Lang::En
                };
            }
        }
    }
    Lang::En
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            default_mode: LaunchMode::Auto,
            lang: detect_system_lang(),
            dark_mode: true,
            size_unit_style: SizeUnitStyle::BinaryShort,
            percent_mode: SizeMode::Allocated,
            heatmap_preset: HeatmapPreset::Accent,
            heatmap_high: [250, 204, 21], // #FACC15 warmes Gelb
            heatmap_low: [34, 197, 94],   // #22C55E ruhiges Grün
            backend: BackendKind::Auto,
            threads: 0,
            one_file_system: true,
            skip_pseudo_fs: true,
            size_tree: true,
            min_size_on: false,
            min_size_mib: crate::ui_min_size::DEFAULT_MIB,
            show_col_logical: false,
            show_col_allocated: true,
            show_col_files: true,
            show_col_dirs: false,
            show_col_percent: true,
            show_col_mtime: false,
            show_name_inline_bar: false,
            ctrl_c_copy: true,
            editor_line_numbers: true,
            editor_word_wrap: false,
            ui_zoom: 100,
            reduce_motion: false,
            name_col_width: None,
            audit_log_enabled: true,
            default_sort: DefaultSort::Size,
            ignored_profiles: vec![],
            usage_baselines: vec![],
            expert_start: false,
            start_split: false,
            start_view: StartView::Folders,
            hide_managed_cleanup: true,
            cleanup_disabled: dirsize_core::cleanup::disabled_rules_from_settings(""),
            cleanup_rules: Vec::new(),
            photo_sessions: Vec::new(),
            hardlink_ignored: Vec::new(),
            cleanup_ignored: Vec::new(),
            cleanup_profiles: Vec::new(),
            scan_excludes: Vec::new(),
            show_quick_access: true,
            live_refresh: true,
            update_check: true,
            update_last_check: 0,
            mc_features: McFeatures::all(),
            move_targets: Vec::new(),
            active_move_target: 0,
            bookmarks: Vec::new(),
        }
    }
}

impl AppSettings {
    pub fn config_path() -> Option<PathBuf> {
        dirsize_core::settings_conf_path()
    }

    pub fn load() -> Self {
        let mut s = Self::default();
        let Some(path) = Self::config_path() else {
            return s;
        };
        let Ok(content) = fs::read_to_string(path) else {
            return s;
        };
        // Previously saved GUI configurations already describe the classic layout.
        s.size_tree = !content
            .lines()
            .any(|line| line.trim_start().starts_with("show_col_logical="));
        s.ignored_profiles = dirsize_analysis::profiles::ignored(&content);
        s.hardlink_ignored =
            dirsize_analysis::duplicates::protection::exclusions(&content).unwrap_or_default();
        s.cleanup_ignored = dirsize_core::cleanup::ignored_from_config(&content);
        s.cleanup_disabled = dirsize_core::cleanup::disabled_rules_from_settings(&content);
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            let v = v.trim();
            match k {
                "default_mode" => {
                    if let Some(m) = LaunchMode::parse(v) {
                        s.default_mode = m;
                    }
                }
                "lang" => {
                    s.lang = if v.eq_ignore_ascii_case("en") {
                        Lang::En
                    } else {
                        Lang::De
                    };
                }
                "dark_mode" => s.dark_mode = parse_bool(v, s.dark_mode),
                "size_unit_style" => {
                    if let Some(u) = SizeUnitStyle::parse(v) {
                        s.size_unit_style = u;
                    }
                }
                "percent_mode" => {
                    s.percent_mode = if v == "logical" {
                        SizeMode::Logical
                    } else {
                        SizeMode::Allocated
                    };
                }
                "heatmap_preset" => {
                    if let Some(p) = HeatmapPreset::parse(v) {
                        s.heatmap_preset = p;
                    }
                }
                "heatmap_high" => {
                    if let Some(rgb) = parse_hex_rgb(v) {
                        s.heatmap_high = rgb;
                    }
                }
                "heatmap_low" => {
                    if let Some(rgb) = parse_hex_rgb(v) {
                        s.heatmap_low = rgb;
                    }
                }
                "backend" => {
                    if let Some(b) = BackendKind::parse(v) {
                        s.backend = b;
                    }
                }
                "threads" => {
                    if let Ok(n) = v.parse::<usize>() {
                        s.threads = n.min(128);
                    }
                }
                "one_file_system" => s.one_file_system = parse_bool(v, s.one_file_system),
                "skip_pseudo_fs" => s.skip_pseudo_fs = parse_bool(v, s.skip_pseudo_fs),
                "hide_managed_cleanup" => {
                    s.hide_managed_cleanup = parse_bool(v, s.hide_managed_cleanup)
                }
                "result_layout" => s.size_tree = v == "tree",
                "min_size_on" => s.min_size_on = parse_bool(v, false),
                "min_size_mib" => {
                    if let Ok(mib) = v.parse::<u32>() {
                        s.min_size_mib = mib.clamp(1, crate::ui_min_size::MAX_MIB);
                    }
                }
                "show_col_logical" => s.show_col_logical = parse_bool(v, s.show_col_logical),
                "show_col_allocated" => s.show_col_allocated = parse_bool(v, s.show_col_allocated),
                "show_col_files" => s.show_col_files = parse_bool(v, s.show_col_files),
                "show_col_dirs" => s.show_col_dirs = parse_bool(v, s.show_col_dirs),
                "show_col_percent" => s.show_col_percent = parse_bool(v, s.show_col_percent),
                "show_col_mtime" => s.show_col_mtime = parse_bool(v, s.show_col_mtime),
                "show_name_inline_bar" => {
                    s.show_name_inline_bar = parse_bool(v, s.show_name_inline_bar)
                }
                "ctrl_c_copy" => s.ctrl_c_copy = parse_bool(v, s.ctrl_c_copy),
                "editor_line_numbers" => {
                    s.editor_line_numbers = parse_bool(v, s.editor_line_numbers)
                }
                "editor_word_wrap" => s.editor_word_wrap = parse_bool(v, s.editor_word_wrap),
                "reduce_motion" => s.reduce_motion = parse_bool(v, s.reduce_motion),
                "ui_zoom" => {
                    if let Ok(z) = v.parse::<u16>() {
                        s.ui_zoom = crate::zoom::clamp(z);
                    }
                }
                "name_col_width" => {
                    if let Ok(w) = v.parse::<f32>() {
                        if (120.0..=1600.0).contains(&w) {
                            s.name_col_width = Some(w);
                        }
                    }
                }
                "audit_log_enabled" => s.audit_log_enabled = parse_bool(v, s.audit_log_enabled),
                "default_sort" => {
                    if let Some(d) = DefaultSort::parse(v) {
                        s.default_sort = d;
                    }
                }
                "usage_baseline" if s.usage_baselines.len() < 100 && v.len() <= 256 => {
                    s.usage_baselines.push(v.to_string())
                }
                "expert_start" => s.expert_start = parse_bool(v, false),
                "start_split" => s.start_split = parse_bool(v, s.start_split),
                dirsize_core::exclude::SETTINGS_KEY => {
                    if let Some(e) = ExcludeEntry::from_config_value(v) {
                        if !s.scan_excludes.iter().any(|o| o.value == e.value) {
                            s.scan_excludes.push(e);
                        }
                    }
                }
                "photo_review" => s.photo_sessions.push(v.to_owned()),
                "cleanup_profile" => {
                    if let Some(profile) = CleanupProfile::decode(v) {
                        s.cleanup_profiles.push(profile);
                    }
                }
                "cleanup_rule" => {
                    if let Some(r) = CustomRule::from_config_value(v) {
                        s.cleanup_rules.push(r);
                    }
                }
                "start_view" => {
                    if let Some(sv) = StartView::parse(v) {
                        s.start_view = sv;
                    }
                }
                "quick_access" => s.show_quick_access = parse_bool(v, s.show_quick_access),
                "live_refresh" => s.live_refresh = parse_bool(v, s.live_refresh),
                "update_check" => s.update_check = parse_bool(v, s.update_check),
                "update_last_check" => {
                    s.update_last_check = v.trim().parse().unwrap_or(s.update_last_check)
                }
                "feat_file_ops" => s.mc_features.file_ops = parse_bool(v, s.mc_features.file_ops),
                "feat_search_filter" => {
                    s.mc_features.search_filter = parse_bool(v, s.mc_features.search_filter)
                }
                "feat_batch_select" => {
                    s.mc_features.batch_select = parse_bool(v, s.mc_features.batch_select)
                }
                "feat_shell_tools" => {
                    s.mc_features.shell_tools = parse_bool(v, s.mc_features.shell_tools)
                }
                "feat_pro_extras" => {
                    s.mc_features.pro_extras = parse_bool(v, s.mc_features.pro_extras)
                }
                "active_move_target" => {
                    if let Ok(idx) = v.parse::<usize>() {
                        s.active_move_target = idx;
                    }
                }
                "move_target" => {
                    if let Some(t) = MoveTarget::from_config_value(v) {
                        s.move_targets.push(t);
                    }
                }
                "bookmark" => {
                    if let Some(bm) = MoveTarget::from_config_value(v) {
                        s.bookmarks.push(bm);
                    }
                }
                _ => {}
            }
        }
        if !s.move_targets.is_empty() && s.active_move_target >= s.move_targets.len() {
            s.active_move_target = 0;
        }
        s
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let backend_str = match self.backend {
            BackendKind::Auto => "auto",
            BackendKind::LinuxPosix => "posix",
            BackendKind::LinuxIoUring => "io-uring",
            #[cfg(windows)]
            BackendKind::WindowsDirectory => "windows-directory",
            #[cfg(windows)]
            BackendKind::WindowsFind => "windows-find",
            #[cfg(windows)]
            BackendKind::WindowsMft => "windows-mft",
            BackendKind::Portable => "portable",
        };
        let percent_str = match self.percent_mode {
            SizeMode::Allocated => "allocated",
            SizeMode::Logical => "logical",
        };
        let mut body = format!(
            "# K-LANI DirectorySize (k-dirsize) Einstellungen\n\
             default_mode={}\n\
             lang={}\n\
             dark_mode={}\n\
             size_unit_style={}\n\
             percent_mode={percent_str}\n\
             heatmap_preset={}\n\
             heatmap_high=#{:02X}{:02X}{:02X}\n\
             heatmap_low=#{:02X}{:02X}{:02X}\n\
             backend={backend_str}\n\
             threads={}\n\
             one_file_system={}\n\
             skip_pseudo_fs={}\n\
             show_col_logical={}\n\
             show_col_allocated={}\n\
             show_col_files={}\n\
             show_col_dirs={}\n\
             show_col_percent={}\n\
             show_col_mtime={}\n\
             show_name_inline_bar={}\n\
             ctrl_c_copy={}\n\
             editor_line_numbers={}\n\
             editor_word_wrap={}\n\
             reduce_motion={}\n\
             ui_zoom={}\n\
             audit_log_enabled={}\n\
             default_sort={}\n\
             start_split={}\n\
             quick_access={}\n\
             feat_file_ops={}\n\
             feat_search_filter={}\n\
             feat_batch_select={}\n\
             feat_shell_tools={}\n\
             feat_pro_extras={}\n\
             active_move_target={}\n",
            self.default_mode.as_str(),
            self.lang.code().to_ascii_lowercase(),
            self.dark_mode,
            self.size_unit_style.as_str(),
            self.heatmap_preset.as_str(),
            self.heatmap_high[0],
            self.heatmap_high[1],
            self.heatmap_high[2],
            self.heatmap_low[0],
            self.heatmap_low[1],
            self.heatmap_low[2],
            self.threads,
            self.one_file_system,
            self.skip_pseudo_fs,
            self.show_col_logical,
            self.show_col_allocated,
            self.show_col_files,
            self.show_col_dirs,
            self.show_col_percent,
            self.show_col_mtime,
            self.show_name_inline_bar,
            self.ctrl_c_copy,
            self.editor_line_numbers,
            self.editor_word_wrap,
            self.reduce_motion,
            self.ui_zoom,
            self.audit_log_enabled,
            self.default_sort.as_str(),
            self.start_split,
            self.show_quick_access,
            self.mc_features.file_ops,
            self.mc_features.search_filter,
            self.mc_features.batch_select,
            self.mc_features.shell_tools,
            self.mc_features.pro_extras,
            self.active_move_target,
        );
        body.push_str(&format!("live_refresh={}\n", self.live_refresh));
        body.push_str(&format!("update_check={}\n", self.update_check));
        body.push_str(&format!("update_last_check={}\n", self.update_last_check));
        body.push_str(&format!(
            "result_layout={}\n",
            if self.size_tree { "tree" } else { "classic" }
        ));
        body.push_str(&format!("min_size_on={}\n", self.min_size_on));
        body.push_str(&format!("min_size_mib={}\n", self.min_size_mib));
        body.push_str(&format!(
            "profile_ignore={}\n",
            self.ignored_profiles
                .iter()
                .map(|p| p.id())
                .collect::<Vec<_>>()
                .join(",")
        ));
        for data in &self.usage_baselines {
            body.push_str(&format!("usage_baseline={data}\n"));
        }
        body.push_str(&format!("expert_start={}\n", self.expert_start));
        body.push_str(&format!("start_view={}\n", self.start_view.as_str()));
        body.push_str(&format!(
            "hide_managed_cleanup={}\n",
            self.hide_managed_cleanup
        ));
        body.push_str(&format!(
            "cleanup_disabled={}\n",
            self.cleanup_disabled.join(",")
        ));
        for state in &self.photo_sessions {
            body.push_str(&format!("photo_review={}\n", state));
        }
        for path in &self.hardlink_ignored {
            let path = path.to_str().ok_or("Unsupported exclusion path")?;
            body.push_str(&format!(
                "hardlink_ignore={}\n",
                dirsize_core::json::Json::str(path).to_string_compact()
            ));
        }
        for path in &self.cleanup_ignored {
            if let Some(s) = path.to_str() {
                body.push_str(&format!(
                    "cleanup_ignore={}\n",
                    dirsize_core::json::Json::str(s).to_string_compact()
                ));
            }
        }
        for profile in &self.cleanup_profiles {
            body.push_str(&format!("cleanup_profile={}\n", profile.encode()));
        }
        for r in &self.cleanup_rules {
            body.push_str(&format!("cleanup_rule={}\n", r.to_config_value()));
        }
        for e in &self.scan_excludes {
            body.push_str(&format!(
                "{}={}\n",
                dirsize_core::exclude::SETTINGS_KEY,
                e.to_config_value()
            ));
        }
        if let Some(w) = self.name_col_width {
            body.push_str(&format!("name_col_width={:.0}\n", w));
        }
        for target in &self.move_targets {
            body.push_str(&format!("move_target={}\n", target.to_config_value()));
        }
        for bm in &self.bookmarks {
            body.push_str(&format!("bookmark={}\n", bm.to_config_value()));
        }
        fs::write(path, body).map_err(|e| e.to_string())
    }
}

fn parse_bool(v: &str, fallback: bool) -> bool {
    match v.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => true,
        "false" | "0" | "no" => false,
        _ => fallback,
    }
}

fn parse_hex_rgb(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

/// Lokalisierte Größenformatierung (z. B. DE: `23,3 GB`, `645 Bytes` | EN: `23.3 GB`, `645 Bytes`).
pub fn format_size_locale(bytes: u64, style: SizeUnitStyle, lang: Lang) -> String {
    let (base, units): (f64, &[&str]) = match style {
        SizeUnitStyle::BinaryShort => (1024.0, &["B", "KB", "MB", "GB", "TB", "PB"]),
        SizeUnitStyle::BinaryIec => (1024.0, &["B", "KiB", "MiB", "GiB", "TiB", "PiB"]),
        SizeUnitStyle::DecimalSi => (1000.0, &["B", "kB", "MB", "GB", "TB", "PB"]),
    };
    if (bytes as f64) < base {
        return format!("{bytes} B");
    }
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= base && idx + 1 < units.len() {
        val /= base;
        idx += 1;
    }
    let formatted = format!("{val:.1} {}", units[idx]);
    match lang {
        Lang::De => formatted.replace('.', ","),
        Lang::En => formatted,
    }
}

/// Lokalisierte Prozentzahl (`64,9 %` auf DE, `64.9 %` auf EN).
pub fn format_percent_locale(ratio: f32, lang: Lang) -> String {
    let s = format!("{:.1} %", ratio * 100.0);
    match lang {
        Lang::De => s.replace('.', ","),
        Lang::En => s,
    }
}

/// Lokalisierte Ganzzahl mit Tausendertrennzeichen (`83.682` auf DE, `83,682` auf EN).
pub fn format_int_locale(n: u64, lang: Lang) -> String {
    let sep = match lang {
        Lang::De => '.',
        Lang::En => ',',
    };
    let digits = n.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

/// Zero-Dep Datumsformatierung aus Unix-Sekunden (DE: `01.10.2024`, EN: `2024-10-01`).
pub fn format_date_locale(unix_secs: i64, lang: Lang) -> String {
    if unix_secs <= 0 {
        return "-".to_string();
    }
    let days = unix_secs.div_euclid(86_400);
    // Howard Hinnant civil-from-days Algorithmus
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    match lang {
        Lang::De => format!("{d:02}.{m:02}.{year:04}"),
        Lang::En => format!("{year:04}-{m:02}-{d:02}"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CleanupProfile {
    pub name: String,
    pub days: u32,
    pub disabled: Vec<String>,
    pub hide_managed: bool,
    pub custom: Vec<String>,
}
impl CleanupProfile {
    fn encode(&self) -> String {
        use dirsize_core::json::Json;
        Json::obj(vec![
            (
                "custom",
                Json::Arr(self.custom.iter().map(Json::str).collect()),
            ),
            ("name", Json::str(&self.name)),
            ("days", Json::UInt(self.days.into())),
            ("hide", Json::Bool(self.hide_managed)),
            (
                "disabled",
                Json::Arr(self.disabled.iter().map(Json::str).collect()),
            ),
        ])
        .to_string_compact()
    }
    fn decode(text: &str) -> Option<Self> {
        let v = dirsize_core::json::parse(text).ok()?;
        Some(Self {
            custom: v
                .get("custom")?
                .as_array()?
                .iter()
                .map(|x| Some(x.as_str()?.to_owned()))
                .collect::<Option<_>>()?,
            name: v.get("name")?.as_str()?.to_owned(),
            days: v.get("days")?.as_u64()?.try_into().ok()?,
            disabled: v
                .get("disabled")?
                .as_array()?
                .iter()
                .map(|x| Some(x.as_str()?.to_owned()))
                .collect::<Option<_>>()?,
            hide_managed: v.get("hide")?.as_bool()?,
        })
    }
}

#[cfg(test)]
mod profiles_test {
    use super::*;
    #[test]
    fn profile_roundtrip_has_no_selected_paths() {
        let p = CleanupProfile {
            name: "Dev \"A\"".into(),
            days: 30,
            disabled: vec!["trash".into()],
            hide_managed: true,
            custom: vec![],
        };
        assert_eq!(CleanupProfile::decode(&p.encode()), Some(p));
        assert_eq!(StartView::parse("ring"), Some(StartView::Ring));
        assert_eq!(StartView::parse("folders"), Some(StartView::Folders));
    }
}
