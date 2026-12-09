use dirsize_analysis::{duplicates, history};
use dirsize_core::exclude::{load_from_settings, ExcludeSet};
use dirsize_core::NodeId;
use dirsize_scanner::{scan_path, BackendKind, ScanOptions};
use std::path::{Path, PathBuf};

pub fn run(cmd: &str, args: &[String]) -> Result<(), String> {
    match cmd {
        "compare" => {
            let [old, new] = args else {
                return Err("compare BEFORE.json AFTER.json".into());
            };
            let before = history::Snapshot::open(Path::new(old)).map_err(|e| e.to_string())?;
            let after = history::Snapshot::open(Path::new(new)).map_err(|e| e.to_string())?;
            print!(
                "{}",
                history::comparison_text(&before, &after).map_err(|e| e.to_string())?
            );
            return Ok(());
        }
        "dedupe" => {
            let [original, copy, flags @ ..] = args else {
                return Err("dedupe ORIGINAL COPY [--hardlink] [--apply]".into());
            };
            let (mut apply, mut action) = (false, duplicates::Action::Trash);
            for flag in flags {
                match flag.as_str() {
                    "--apply" => apply = true,
                    "--hardlink" => action = duplicates::Action::Hardlink,
                    _ => return Err(format!("Unknown option: {flag}")),
                }
            }
            if apply {
                dirsize_core::ActionLog::set_persistent(
                    dirsize_core::audit_log_enabled_from_config(),
                );
            }
            duplicates::dedupe(Path::new(original), Path::new(copy), action, apply)
                .map_err(|e| e.to_string())?;
            let action = if action == duplicates::Action::Trash {
                "trash"
            } else {
                "hardlink"
            };
            println!(
                "{}: {action} {copy} (original: {original})",
                if apply { "OK" } else { "Preview" }
            );
            return Ok(());
        }
        _ => {}
    }
    let (path, options) = args.split_first().ok_or_else(|| format!("{cmd} PATH"))?;
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    let mut output = None;
    let mut backend = BackendKind::Auto;
    let mut it = options.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .filter(|s| !s.starts_with("--"))
            .ok_or_else(|| format!("{flag}: missing value"))?;
        match flag.as_str() {
            "--backend" => {
                backend =
                    BackendKind::parse(value).ok_or_else(|| format!("Unknown backend: {value}"))?
            }
            "--output" if cmd == "snapshot" => output = Some(PathBuf::from(value)),
            _ => return Err(format!("Unknown option: {flag}")),
        }
    }
    if cmd == "snapshot" && output.is_none() {
        return Err("snapshot PATH --output FILE.json".into());
    }
    let excludes = load_from_settings();
    let options = ScanOptions {
        backend,
        exclude: std::sync::Arc::new(ExcludeSet::new(&excludes)),
        ..Default::default()
    };
    let scan = scan_path(&path, &options)?;
    if let Some(output) = output {
        let scope = history::scan_scope(&options, &excludes);
        let snapshot = history::capture(&scan.store, scan.backend_name, scan.errors, scope)
            .map_err(|e| e.to_string())?;
        let output = super::report::dated_path(&output)?;
        snapshot
            .save(&output)
            .map_err(|e| format!("{}: {e}", output.display()))?;
        println!("{}", output.display());
    } else {
        let candidates = duplicates::candidates(&scan.store, NodeId::ROOT);
        let found = duplicates::find(candidates, &Default::default()).map_err(|e| e.to_string())?;
        for group in &found.groups {
            println!("{} × {} B", group.paths.len(), group.bytes_per_file);
            for file in &group.paths {
                println!("  {}", file.display())
            }
        }
        println!(
            "Groups: {}  skipped: {}  scan errors: {}",
            found.groups.len(),
            found.skipped,
            scan.errors
        );
    }
    Ok(())
}
