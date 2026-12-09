//! `k-dirsize schedule`: daily reports via Task Scheduler (Windows), a systemd user timer
//! (Linux) or a LaunchAgent (macOS).

use dirsize_analysis::schedule;
use std::path::{Path, PathBuf};

pub fn run(args: &[String], de: bool) -> Result<(), String> {
    let t = |d: &'static str, e: &'static str| if de { d } else { e };
    match args.first().map(String::as_str) {
        Some("add") => add(&args[1..], de),
        Some("list") => {
            let names = schedule::list().map_err(|e| e.to_string())?;
            if names.is_empty() {
                println!("{}", t("Keine geplanten Berichte.", "No scheduled reports."));
            }
            for n in names {
                println!("{n}");
            }
            Ok(())
        }
        Some("remove") => {
            let name = args
                .get(1)
                .ok_or(t("Name fehlt: schedule remove NAME", "Missing name: schedule remove NAME"))?;
            schedule::remove(name).map_err(|e| e.to_string())?;
            println!("{} {}", t("Entfernt:", "Removed:"), schedule::slug(name));
            Ok(())
        }
        _ => Err(t(
            "Erwartet: schedule add PFAD --output DATEI [--time HH:MM] [--name NAME] [--print] | list | remove NAME",
            "Expected: schedule add PATH --output FILE [--time HH:MM] [--name NAME] [--print] | list | remove NAME",
        )
        .into()),
    }
}

fn add(args: &[String], de: bool) -> Result<(), String> {
    let mut root: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut time = "18:00".to_string();
    let mut name: Option<String> = None;
    let mut print = false;
    let mut i = 0;
    let value = |i: usize, flag: &str| -> Result<String, String> {
        args.get(i + 1)
            .cloned()
            .ok_or_else(|| format!("{flag}: value missing"))
    };
    while i < args.len() {
        match args[i].as_str() {
            "--output" | "-o" => {
                output = Some(PathBuf::from(value(i, "--output")?));
                i += 1;
            }
            "--time" => {
                time = value(i, "--time")?;
                i += 1;
            }
            "--name" => {
                name = Some(value(i, "--name")?);
                i += 1;
            }
            "--print" => print = true,
            flag if flag.starts_with('-') => return Err(format!("unknown option: {flag}")),
            p => root = Some(PathBuf::from(p)),
        }
        i += 1;
    }
    let root = absolute(&root.ok_or("PATH missing")?)?;
    let output = absolute(&output.ok_or("--output missing")?)?;
    let name = name.unwrap_or_else(|| {
        root.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "root".into())
    });
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    schedule::validate(&root, &output, &name, &time).map_err(|e| e.to_string())?;
    if print {
        return print_files(&exe, &root, &output, &name, &time);
    }
    #[cfg(windows)]
    {
        schedule::register(&exe, &root, &output, &name, &time).map_err(|e| e.to_string())?;
        println!(
            "{} „{name}“ {time}",
            if de {
                "Aufgabe angelegt:"
            } else {
                "Task created:"
            }
        );
    }
    #[cfg(unix)]
    {
        let file =
            schedule::register(&exe, &root, &output, &name, &time).map_err(|e| e.to_string())?;
        println!(
            "{} {} ({time})",
            if de { "Angelegt:" } else { "Created:" },
            file.display()
        );
        #[cfg(target_os = "linux")]
        println!(
            "{}",
            if de {
                "Hinweis: Benutzer-Timer laufen nur, solange du angemeldet bist; `loginctl enable-linger` lässt sie auch ohne Anmeldung laufen. Verpasste Läufe werden nachgeholt."
            } else {
                "Note: user timers run only while you are logged in; `loginctl enable-linger` lets them run without a login. Missed runs are caught up."
            }
        );
    }
    Ok(())
}

fn absolute(p: &Path) -> Result<PathBuf, String> {
    let p = dirsize_core::expand_tilde_path(&p.to_string_lossy());
    if p.is_absolute() {
        Ok(p)
    } else {
        std::env::current_dir()
            .map(|d| d.join(p))
            .map_err(|e| e.to_string())
    }
}

/// `--print`: show what would be installed, without touching the scheduler.
fn print_files(
    exe: &Path,
    root: &Path,
    output: &Path,
    name: &str,
    time: &str,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let label = format!("{}{}", schedule::LAUNCHD_PREFIX, schedule::slug(name));
        println!("# ~/Library/LaunchAgents/{label}.plist");
        print!(
            "{}",
            schedule::launchd_plist(&label, exe, root, output, time).map_err(|e| e.to_string())?
        );
    }
    #[cfg(windows)]
    {
        let args = schedule::arguments(root, output).map_err(|e| e.to_string())?;
        println!("{} {args}", exe.display());
        println!("Daily at {time}, task name: {name}");
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let unit = format!("{}{}", schedule::UNIT_PREFIX, schedule::slug(name));
        let (service, timer) =
            schedule::systemd_units(exe, root, output, name, time).map_err(|e| e.to_string())?;
        println!("# ~/.config/systemd/user/{unit}.service\n{service}");
        println!("# ~/.config/systemd/user/{unit}.timer\n{timer}");
    }
    Ok(())
}
