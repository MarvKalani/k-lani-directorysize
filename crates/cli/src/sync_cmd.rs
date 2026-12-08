//! `k-dirsize sync SOURCE TARGET [--mirror] [--dry-run] [--yes]`

use dirsize_core::format_bytes_iec;
use dirsize_core::sync::{self, SyncAction, SyncMode, SyncProgress};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const DISCLAIMER_DE: &str = "Ohne Gewähr: k-dirsize kopiert sorgfältig (temporäre Datei, dann Umbenennen), kann aber \
defekte Datenträger, Kabel oder Speicherfehler nicht erkennen. Wichtige Sicherungen bitte unabhängig prüfen.";
pub const DISCLAIMER_EN: &str =
    "No warranty: k-dirsize copies carefully (temporary file, then rename) but cannot detect \
failing drives, cables or memory errors. Please verify important backups independently.";

pub fn cmd_sync(args: &[String], de: bool) -> Result<(), String> {
    let mut paths = Vec::new();
    let (mut mirror, mut dry, mut yes) = (false, false, false);
    for a in args {
        match a.as_str() {
            "--mirror" => mirror = true,
            "--dry-run" | "-n" => dry = true,
            "--yes" | "-y" => yes = true,
            s if s.starts_with('-') => return Err(format!("unknown option: {s}")),
            s => paths.push(PathBuf::from(s)),
        }
    }
    let [src, dst] = <[PathBuf; 2]>::try_from(paths).map_err(|_| {
        if de {
            "Verwendung: k-dirsize sync QUELLE ZIEL [--mirror] [--dry-run] [--yes]".to_string()
        } else {
            "usage: k-dirsize sync SOURCE TARGET [--mirror] [--dry-run] [--yes]".to_string()
        }
    })?;
    let mode = if mirror {
        SyncMode::Mirror
    } else {
        SyncMode::Update
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let plan = sync::plan(&src, &dst, mode, &cancel)?;
    let c = plan.counts();
    let t = |de_s: &'static str, en_s: &'static str| if de { de_s } else { en_s };

    println!(
        "k-dirsize sync: {} -> {}  ({})",
        src.display(),
        dst.display(),
        match mode {
            SyncMode::Update => t(
                "aktualisieren: nur Neues und Neueres",
                "update: new and newer only"
            ),
            SyncMode::Mirror => t(
                "spiegeln: Ziel wird exakte Kopie",
                "mirror: target becomes an exact copy"
            ),
        }
    );
    println!(
        "  {:<22}{:>8}  {}",
        t("Neue Dateien", "new files"),
        c.new_files,
        format_bytes_iec(
            plan.items
                .iter()
                .filter(|i| i.action == SyncAction::CopyNew)
                .map(|i| i.bytes)
                .sum()
        )
    );
    println!("  {:<22}{:>8}", t("Neue Ordner", "new folders"), c.new_dirs);
    println!(
        "  {:<22}{:>8}  {}",
        t("Überschreiben", "overwrite"),
        c.overwrite_files,
        format_bytes_iec(
            plan.items
                .iter()
                .filter(|i| i.action == SyncAction::Overwrite)
                .map(|i| i.bytes)
                .sum()
        )
    );
    if mode == SyncMode::Mirror {
        println!(
            "  {:<22}{:>8}  {}",
            t("In den Papierkorb", "to trash"),
            c.trash_items,
            format_bytes_iec(c.trash_bytes)
        );
    }
    if c.skipped > 0 {
        println!(
            "  {:<22}{:>8}  {}",
            t("Übersprungen", "skipped"),
            c.skipped,
            t("(Ziel neuer o. Konflikt)", "(target newer or conflict)")
        );
    }
    for (p, e) in plan.read_errors.iter().take(5) {
        println!("  ! {}: {e}", p.display());
    }
    let shown = plan.items.iter().take(25);
    for it in shown {
        let mark = match it.action {
            SyncAction::CreateDir | SyncAction::CopyNew => "+",
            SyncAction::Overwrite => "~",
            SyncAction::TrashExtra => "-",
            _ => "!",
        };
        println!(
            "    {mark} {}{}",
            it.rel.display(),
            if it.is_dir { "/" } else { "" }
        );
    }
    if plan.items.len() > 25 {
        println!("    … +{}", plan.items.len() - 25);
    }
    if plan.is_in_sync() {
        println!(
            "{}",
            t(
                "Alles aktuell, nichts zu tun.",
                "Already in sync, nothing to do."
            )
        );
        return Ok(());
    }
    if let Some(space) = free_space_at(&dst) {
        if c.copy_bytes > space {
            return Err(format!(
                "{} {} / {}",
                t(
                    "Nicht genug freier Platz im Ziel:",
                    "Not enough free space on the target:"
                ),
                format_bytes_iec(c.copy_bytes),
                format_bytes_iec(space)
            ));
        }
    }
    println!("{}", if de { DISCLAIMER_DE } else { DISCLAIMER_EN });
    if dry {
        println!(
            "{}",
            t(
                "Probelauf (--dry-run): nichts geändert.",
                "Dry run (--dry-run): nothing changed."
            )
        );
        return Ok(());
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err(t(
                "Ohne Terminal nur mit --yes ausführbar (oder --dry-run).",
                "Without a terminal, run with --yes (or --dry-run).",
            )
            .into());
        }
        print!("{} ", t("Ausführen? [j/N]", "Run it? [y/N]"));
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        let _ = std::io::stdin().read_line(&mut answer);
        if !matches!(
            answer.trim().to_lowercase().as_str(),
            "y" | "yes" | "j" | "ja"
        ) {
            println!("{}", t("Abgebrochen.", "Cancelled."));
            return Ok(());
        }
    }

    dirsize_core::ActionLog::set_persistent(dirsize_core::audit_log_enabled_from_config());
    let progress = Arc::new(SyncProgress::default());
    let done = Arc::new(AtomicBool::new(false));
    let total = c.copy_bytes.max(1);
    let show = std::io::stderr().is_terminal();
    let ticker = {
        let (progress, done) = (progress.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                if show {
                    let b = progress.bytes_done.load(Ordering::Relaxed);
                    eprint!(
                        "\r  {:>3}%  {} / {}   ",
                        (b * 100 / total).min(100),
                        format_bytes_iec(b),
                        format_bytes_iec(total)
                    );
                }
            }
            if show {
                eprintln!();
            }
        })
    };
    let report = sync::execute(&plan, &progress, &cancel, &sync::system_trash);
    done.store(true, Ordering::Relaxed);
    let _ = ticker.join();
    sync::log_report(&plan, &report);

    println!(
        "{}: {} {}, {} {}, {} {}, {} {}  ({})",
        t("Fertig", "Done"),
        report.copied_files,
        t("neu", "new"),
        report.overwritten_files,
        t("überschrieben", "overwritten"),
        report.created_dirs,
        t("Ordner", "folders"),
        report.trashed.len(),
        t("im Papierkorb", "trashed"),
        format_bytes_iec(report.copied_bytes)
    );
    for (p, e) in report.errors.iter().take(20) {
        eprintln!("  ! {}: {e}", p.display());
    }
    if !report.errors.is_empty() {
        return Err(format!("{} {}", report.errors.len(), t("Fehler", "errors")));
    }
    Ok(())
}

/// Free space on the drive that holds `p` (or its nearest existing parent).
pub fn free_space_at(p: &std::path::Path) -> Option<u64> {
    let mut cur = Some(p);
    while let Some(c) = cur {
        if c.exists() {
            return dirsize_scanner::filesystem_space(c).map(|s| s.free_bytes);
        }
        cur = c.parent();
    }
    None
}
