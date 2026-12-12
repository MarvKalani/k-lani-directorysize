pub mod arena;
pub mod audit;
pub mod cleanup;
pub mod delete;
pub mod editor;
pub mod exclude;
pub mod explain;
pub mod format;
pub mod hidden_space;
pub mod json;
pub mod mc_tools;
pub mod nav;
pub mod preview;
pub mod report;
pub mod snapshot;
pub mod sync;
pub mod temp_dir;
pub mod update;

pub const CLI_REFERENCE: &str = include_str!("../../../docs/CLI.md");

/// Unterstützungs-Link (fest verdrahtet, wird in CLI-Hilfe, TUI-Hilfe und GUI angezeigt).
/// Internal key under which files without an extension are grouped.
pub const NO_EXTENSION: &str = "(keine)";

/// Display form of an extension key: ".rs", or "(none)"/"(keine)" for files
/// without an extension.
pub fn ext_display(ext: &str, de: bool) -> String {
    if ext == NO_EXTENSION {
        if de { "(keine)" } else { "(none)" }.to_string()
    } else {
        format!(".{ext}")
    }
}

pub const KO_FI_URL: &str = "https://ko-fi.com/mkalani";
/// Projektseite.
pub const REPO_URL: &str = "https://github.com/MarvKalani/k-lani-directorysize";

pub use arena::{
    flags, AddedEntry, ChildrenIter, CoreError, DeleteDelta, EntrySpec, ExtensionStat,
    ExtensionTable, MemoryStats, Node, NodeId, RefreshDelta, StringSlab, TreeStore,
};
pub use audit::{
    app_trash_directory, audit_log_enabled_from_config, expand_tilde_path, home_dir,
    save_shared_settings_patch, set_app_storage_directory, settings_conf_path, ActionKind,
    ActionLog, ActionLogEntry, McFeatures, MoveTarget, SharedSettingsPatch,
};
pub use delete::{
    copy_path_to_dir, move_path_to_dir, undo_action, validate_safe_delete_path, DeleteMode,
    DeleteProgress, DeleteProvider, DeleteReport, SystemDeleteProvider,
};
pub use editor::EditorDoc;
pub use format::{
    civil_from_days, format_bar, format_bytes_iec, format_bytes_short, format_iso_date_utc,
    format_utc_datetime, sanitize_terminal_text,
};
pub use mc_tools::{
    apply_chmod, create_archive, create_symlink_in_dir, extract_archive, format_mode_rwx,
    format_unix_mode, is_supported_archive, rename_entry, search_store, wildcard_match,
};
pub use nav::NavHistory;
pub use preview::{read_file_preview, FilePreview, FilePreviewKind, ZipPreviewEntry};
