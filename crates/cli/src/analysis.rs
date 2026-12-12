use dirsize_analysis::{duplicates, duplicates::hardlinks, history};
use dirsize_core::exclude::{load_from_settings, ExcludeSet};
use dirsize_core::NodeId;
use dirsize_scanner::{scan_path, BackendKind, ScanOptions};
use std::path::{Path, PathBuf};

pub fn run(cmd: &str, args: &[String]) -> Result<(), String> {
    match cmd {
        "verify-link" | "remember-link" => {
            use duplicates::integrity::{History, Status};
            let (path, options) = args.split_first().ok_or("Missing path")?;
            let remember = cmd == "remember-link";
            if remember && options != ["--apply"] {
                return Err("remember-link FILE --apply".into());
            }
            if !remember && !options.is_empty() {
                return Err("verify-link FILE".into());
            }
            dirsize_core::ActionLog::set_persistent(dirsize_core::audit_log_enabled_from_config());
            if !dirsize_core::ActionLog::is_persistent() {
                return Err(
                    "Session-only history: use the desktop app for checks within the same session"
                        .into(),
                );
            }
            let mut history = History::load();
            let path = Path::new(path);
            let info = dirsize_core::snapshot::file_info(path).map_err(|e| e.to_string())?;
            let progress = duplicates::Progress::default();
            let check = if remember {
                history.remember(path, &info, &progress)
            } else {
                history.check(path, &info, &progress)
            }
            .map_err(|e| e.to_string())?;
            println!(
                "{} · {} · {} links",
                if remember {
                    "Reference saved"
                } else {
                    check.label(false)
                },
                path.display(),
                info.links
            );
            if let Some(reference) = &check.reference {
                println!("Reference: {reference}");
            }
            if let Some(date) = &check.first_difference {
                println!("First observed mismatch: {date}");
            }
            if check.modified_time_differs {
                println!("Modification time differs");
            }
            if let Some(e) = &check.warning {
                eprintln!("{e}");
            }
            if !remember && check.status != Status::Equal {
                return Err(check.label(false).into());
            }
            return Ok(());
        }
        "detach" | "backup-links" | "verify-backup" => {
            let (path, options) = args.split_first().ok_or("Missing source path")?;
            let path = Path::new(path);
            let progress = duplicates::Progress::default();
            if cmd == "verify-backup" {
                if !options.is_empty() {
                    return Err("verify-backup FILE".into());
                }
                hardlinks::verify_backup(path, &progress).map_err(|e| e.to_string())?;
                println!("OK · SHA-512 · {}", path.display());
                return Ok(());
            }
            let info = dirsize_core::snapshot::file_info(path).map_err(|e| e.to_string())?;
            if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) || info.stamp.link {
                return Err("Expected a regular file".into());
            }
            let mut options = options.iter();
            let mut destinations = Vec::new();
            let mut apply = false;
            while let Some(flag) = options.next() {
                match flag.as_str() {
                    "--apply" => apply = true,
                    "--to" if cmd == "backup-links" => {
                        let dir = options.next().ok_or("Missing --to directory")?;
                        let d = hardlinks::Destination::new(Path::new(dir))
                            .map_err(|e| e.to_string())?;
                        if destinations
                            .iter()
                            .any(|o: &hardlinks::Destination| o.folder == d.folder)
                        {
                            return Err("Repeated destination".into());
                        }
                        destinations.push(d);
                    }
                    _ => return Err(format!("Invalid option: {flag}")),
                }
            }
            if cmd == "detach" {
                let plan = hardlinks::Detach::prepare(path, &info).map_err(|e| e.to_string())?;
                println!(
                    "{} links · independent copy of {} B · {}",
                    plan.links(),
                    plan.copy_size(),
                    plan.path().display()
                );
                if apply {
                    dirsize_core::ActionLog::set_persistent(
                        dirsize_core::audit_log_enabled_from_config(),
                    );
                    plan.apply(|| Ok(())).map_err(|e| e.to_string())?;
                    plan.log();
                }
            } else {
                if destinations.is_empty() {
                    return Err("backup-links FILE --to DIR [--to DIR ...] [--apply]".into());
                }
                let mut volumes = std::collections::HashSet::from([info.stamp.volume]);
                for dest in &destinations {
                    if !volumes.insert(dest.volume()) {
                        eprintln!("Warning: same volume. No independent protection against drive failure.");
                    }
                    println!("{} B → {}", info.stamp.len, dest.folder.display());
                }
                if apply {
                    for dest in destinations {
                        let saved = hardlinks::backup(path, &info, &dest, &progress)
                            .map_err(|e| e.to_string())?;
                        println!("SHA-512 OK · {}", saved.display());
                    }
                }
            }
            println!(
                "{}",
                if apply {
                    "OK"
                } else {
                    "Preview only. Use --apply to confirm."
                }
            );
            return Ok(());
        }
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
    if cmd == "hardlinks" {
        let records = hardlinks::inspect(
            hardlinks::candidates(&scan.store),
            &duplicates::Progress::default(),
        )
        .map_err(|e| e.to_string())?;
        println!(
            "{} groups · {} B estimated savings in scan · {} skipped · {} scan errors",
            records.groups.len(),
            records.saved(),
            records.skipped,
            scan.errors
        );
        for g in records.groups {
            println!(
                "{}/{} names · {} B estimated savings · {} B to detach",
                g.paths.len(),
                g.info.links,
                g.saved(),
                g.info.stamp.len
            );
            for p in g.paths {
                println!("  {}", p.display());
            }
        }
        return Ok(());
    }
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
