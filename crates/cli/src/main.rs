mod bench;
#[cfg(feature = "mcp")]
use dirsize_core::json;
#[cfg(feature = "mcp")]
mod mcp;
mod report;
#[cfg(feature = "sync")]
mod sync_cmd;
mod tui;

use dirsize_core::{format_bar, format_bytes_iec, format_bytes_short, ActionLog};
use dirsize_scanner::{BackendKind, ScanOptions};
use dirsize_viewmodel::{Command, CommandOutcome, SizeMode, ViewModel};
use std::path::PathBuf;
use std::process::{Command as ProcCommand, ExitCode};

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum DefaultLaunchMode {
    Auto,
    Gui,
    Tui,
}

fn print_help() {
    use std::io::Write;
    let backends = if cfg!(windows) {
        "auto|windows-directory|windows-find|windows-mft|portable"
    } else {
        "auto|posix|io-uring|portable"
    };
    let _ = writeln!(
        std::io::stdout(),
        "K-LANI DirectorySize (k-dirsize) v{} – Modulare Rust Engine, GUI & Interaktive TUI\n\
         \n\
         VERWENDUNG:\n\
           k-dirsize [PFAD]                   Startet nach Einstellung (Auto: GUI am Desktop, TUI über SSH)\n\
           k-dirsize -t | --tui [PFAD]        Erzwingt die interaktive Terminal-UI (TUI)\n\
           k-dirsize -g | --gui [PFAD]        Erzwingt die Desktop-GUI (k-dirsize-gui)\n\
           k-dirsize scan <PFAD> [OPTIONEN]   Statische Ausgabe (skript-/pipe-fähig)\n\
           k-dirsize report <PFAD> --output <DATEI.csv|DATEI.html>\n\
                       [--extension zip] [--min-mib N] [--min-age-days N] [--limit N]\n\
                       [--logical] [--backend NAME]   Gefilterte Top-Dateien (Standard: 100)\n\
           k-dirsize log [--limit N]          Lösch- & Aktionsprotokoll anzeigen\n\
           k-dirsize sync QUELLE ZIEL [--mirror] [--dry-run] [--yes]\n\
                                              Ordner abgleichen (Vorschau, dann Rückfrage; ohne Gewähr)\n\
           k-dirsize bench [PFAD] [OPTIONEN]  Reproduzierbare Scanner-Benchmarks\n\
           k-dirsize verify                   Vollständige KPI-1..5 Abnahmeprüfung (PASS/FAIL)\n\
           k-dirsize mcp [--allow-trash] [--root <DIR>]\n\
                                              MCP-Server (stdio) für KI-Agenten; nur lesend, außer --allow-trash\n\
         \n\
         OPTIONEN FÜR -t / scan:\n\
           --backend <{backends}>  Scanner-Backend wählen (Standard: auto)\n\
           --threads <N>                             Worker-Threads (Standard: auto)\n\
           --depth <N>                               Aufklapptiefe für scan (Standard: 2)\n\
           --top <N>                                 Max. angezeigte Zeilen für scan (Standard: 30)\n\
           --logical                                 Nach logischer statt belegter Größe sortieren\n\
           --cross-fs                                Mountpoint-Grenzen überschreiten\n\
           --ext-top <N>                             Top-N Dateiendungen anzeigen (Standard: 8)\n\
           --show-errors                             Übersprungene Pfade / Zugriffsfehler ausgeben\n\
         \n\
         OPTIONEN FÜR bench:\n\
           --backend <{backends}>  Ein einzelnes Scanner-Backend messen\n\
           --synthetic-files <N>                     Dateianzahl ohne PFAD (Standard: 50000)\n\
           --runs <N>                                Wiederholungen (Standard: 3)\n\
           --threads <N>                             Worker-Threads (Standard: auto)\n\
           --compare-du                              Gegen System-`du` vergleichen\n\
         \n\
         Unterstützen / Support: {}\n\
         Projekt / Project:      {}",
        env!("CARGO_PKG_VERSION"),
        dirsize_core::KO_FI_URL,
        dirsize_core::REPO_URL
    );
}

/// Sprache der statischen CLI-Ausgabe: `lang=` aus settings.conf, sonst Locale (`LC_ALL`/`LC_MESSAGES`/`LANG`).
fn cli_is_de() -> bool {
    if let Some(content) =
        dirsize_core::settings_conf_path().and_then(|p| std::fs::read_to_string(p).ok())
    {
        for line in content.lines() {
            if let Some((k, v)) = line.trim().split_once('=') {
                if k.trim() == "lang" {
                    return v.trim().eq_ignore_ascii_case("de");
                }
            }
        }
    }
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.trim().to_ascii_lowercase();
            if !v.is_empty() && v != "c" && v != "posix" {
                return v.starts_with("de");
            }
        }
    }
    false
}

fn read_default_mode_from_config() -> DefaultLaunchMode {
    let Some(path) = dirsize_core::settings_conf_path() else {
        return DefaultLaunchMode::Auto;
    };
    let Ok(content) = std::fs::read_to_string(path) else {
        return DefaultLaunchMode::Auto;
    };
    for line in content.lines() {
        let line = line.trim();
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == "default_mode" {
                return match v.trim().to_ascii_lowercase().as_str() {
                    "gui" => DefaultLaunchMode::Gui,
                    "tui" => DefaultLaunchMode::Tui,
                    _ => DefaultLaunchMode::Auto,
                };
            }
        }
    }
    DefaultLaunchMode::Auto
}

fn has_graphical_display() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

#[cfg(target_os = "macos")]
const MACOS_APP: &str = "K-LANI DirectorySize.app";

fn find_gui_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "k-dirsize-gui.exe"
    } else {
        "k-dirsize-gui"
    };
    // 1. Direkt neben diesem Binary (funktioniert auch in target/release/ und ~/.local/bin/)
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
        // Auch das Ziel eines Symlinks prüfen
        if let Ok(canon) = std::fs::canonicalize(&cur) {
            if let Some(dir) = canon.parent() {
                let sibling = dir.join(exe_name);
                if sibling.is_file() {
                    return Some(sibling);
                }
            }
        }
        // macOS-Release: die GUI liegt als signierte App neben dem CLI-Binary
        #[cfg(target_os = "macos")]
        if let Some(dir) = cur.parent() {
            let in_app = dir.join(MACOS_APP).join("Contents/MacOS").join(exe_name);
            if in_app.is_file() {
                return Some(in_app);
            }
        }
    }
    // macOS: in den Programme-Ordner verschobene App
    #[cfg(target_os = "macos")]
    {
        let mut roots = vec![PathBuf::from("/Applications")];
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(PathBuf::from(home).join("Applications"));
        }
        for root in roots {
            let in_app = root.join(MACOS_APP).join("Contents/MacOS").join(exe_name);
            if in_app.is_file() {
                return Some(in_app);
            }
        }
    }
    // 2. Im PATH suchen
    if let Ok(path_env) = std::env::var("PATH") {
        let sep = if cfg!(windows) { ';' } else { ':' };
        for dir in path_env.split(sep) {
            let cand = PathBuf::from(dir).join(exe_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn launch_gui(args: &[String]) -> Result<(), String> {
    let gui_bin = find_gui_binary().ok_or_else(|| {
        "Desktop-GUI (`k-dirsize-gui`) wurde nicht gefunden. Starte im Terminal mit `k-dirsize -t`.".to_string()
    })?;
    let status = ProcCommand::new(&gui_bin)
        .args(args)
        .status()
        .map_err(|e| format!("Konnte {} nicht starten: {e}", gui_bin.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("k-dirsize-gui beendet mit Status {status}"))
    }
}

fn is_stdin_tty() -> bool {
    #[cfg(unix)]
    unsafe {
        libc::isatty(libc::STDIN_FILENO) != 0 && libc::isatty(libc::STDOUT_FILENO) != 0
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(n_std_handle: u32) -> *mut core::ffi::c_void;
            fn GetConsoleMode(h_console_handle: *mut core::ffi::c_void, lp_mode: *mut u32) -> i32;
        }
        const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
        const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
        unsafe {
            let mut m1 = 0u32;
            let mut m2 = 0u32;
            GetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), &mut m1) != 0
                && GetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), &mut m2) != 0
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        true
    }
}

/// Wenn `k-dirsize` im TUI-Modus ohne TTY gestartet wurde (z. B. per Desktop-Icon),
/// öffnet es automatisch ein System-Terminal mit `k-dirsize --tui [PFAD]`.
fn spawn_in_terminal(tui_args: &[String]) -> Result<(), String> {
    let self_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("k-dirsize"));
    let self_str = self_bin.to_string_lossy().into_owned();

    #[cfg(target_os = "linux")]
    {
        let mut cmd_args = vec![self_str, "--tui".to_string()];
        cmd_args.extend(tui_args.iter().cloned());

        // Gängige Linux-Terminals in sauberer Reihenfolge probieren
        let candidates: &[(&str, &[&str])] = &[
            ("x-terminal-emulator", &["-e"]),
            ("gnome-terminal", &["--"]),
            ("konsole", &["-e"]),
            ("xfce4-terminal", &["-x"]),
            ("alacritty", &["-e"]),
            ("kitty", &[]),
            ("xterm", &["-e"]),
        ];

        for &(term, prefix) in candidates {
            let mut c = ProcCommand::new(term);
            c.args(prefix);
            c.args(&cmd_args);
            if c.spawn().is_ok() {
                return Ok(());
            }
        }
        Err("Kein Terminal-Emulator gefunden (x-terminal-emulator, gnome-terminal, konsole, xterm).".into())
    }
    #[cfg(target_os = "macos")]
    {
        // Sicherheit: Argumente per `on run argv` + AppleScript `quoted form of` übergeben
        // (keine String-Interpolation, sicher auch bei Zeilenumbrüchen/Anführungszeichen).
        let script = r#"on run argv
set cmd to ""
repeat with a in argv
    if cmd is not "" then set cmd to cmd & " "
    set cmd to cmd & quoted form of (a as text)
end repeat
tell application "Terminal"
    activate
    do script cmd
end tell
end run"#;
        ProcCommand::new("osascript")
            .args(["-e", script, "--", &self_str, "--tui"])
            .args(tui_args)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("macOS Terminal konnte nicht gestartet werden: {e}"))
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        let mut wt = ProcCommand::new("wt");
        wt.arg(&self_str).arg("--tui").args(tui_args);
        if wt.spawn().is_ok() {
            return Ok(());
        }
        // Sicherheit: Direktes CreateProcess mit CREATE_NEW_CONSOLE statt `cmd /C start`
        // (keine cmd.exe-Metazeichen-Auswertung wie `&`, `|`, `^`, `%`!).
        let mut direct = ProcCommand::new(&self_str);
        direct
            .arg("--tui")
            .args(tui_args)
            .creation_flags(CREATE_NEW_CONSOLE);
        direct
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Windows Terminal konnte nicht gestartet werden: {e}"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (self_str, tui_args);
        Err(
            "Automatisches Öffnen eines Terminals wird auf dieser Plattform nicht unterstützt."
                .into(),
        )
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if let Some(first) = args.first() {
        match first.as_str() {
            "-h" | "--help" | "help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "-t" | "--tui" | "tui" => {
                return run_or_fail(cmd_tui(&args[1..]));
            }
            "-g" | "--gui" | "gui" => {
                return run_or_fail(launch_gui(&args[1..]));
            }
            "scan" => {
                return run_or_fail(cmd_scan(&args[1..]));
            }
            "report" => return run_or_fail(report::run(&args[1..], cli_is_de())),
            #[cfg(feature = "mcp")]
            "mcp" => {
                if is_stdin_tty() {
                    eprintln!(
                        "k-dirsize MCP server (stdio). Waiting for an MCP client; Ctrl+D quits.\n\
                         Register it in your client, e.g.: claude mcp add k-dirsize -- k-dirsize mcp"
                    );
                }
                return run_or_fail(mcp::run(&args[1..]));
            }
            "log" => {
                return run_or_fail(cmd_log(&args[1..]));
            }
            #[cfg(feature = "sync")]
            "sync" => {
                return run_or_fail(sync_cmd::cmd_sync(&args[1..], cli_is_de()));
            }
            "bench" => {
                return run_or_fail(cmd_bench(&args[1..]));
            }
            "verify" => {
                return match bench::run_verify() {
                    Ok(true) => ExitCode::SUCCESS,
                    Ok(false) => ExitCode::FAILURE,
                    Err(e) => {
                        eprintln!("Fehler: {e}");
                        ExitCode::FAILURE
                    }
                };
            }
            flag if flag.starts_with('-') => {
                eprintln!("Unbekannte Option: {flag}\n");
                print_help();
                return ExitCode::FAILURE;
            }
            _ => {}
        }
    }

    // Universeller Start (`k-dirsize` oder `k-dirsize /pfad`): respektiert `default_mode` aus settings.conf!
    let mode = read_default_mode_from_config();
    let use_gui = match mode {
        DefaultLaunchMode::Gui => true,
        DefaultLaunchMode::Tui => false,
        DefaultLaunchMode::Auto => has_graphical_display() && find_gui_binary().is_some(),
    };

    if use_gui {
        return run_or_fail(launch_gui(&args));
    }

    // TUI-Modus: wenn im Terminal -> direkt starten; wenn per Desktop-Icon ohne TTY -> Terminal öffnen!
    if is_stdin_tty() {
        run_or_fail(cmd_tui(&args))
    } else {
        run_or_fail(spawn_in_terminal(&args))
    }
}

fn run_or_fail(res: Result<(), String>) -> ExitCode {
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Fehler: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_tui(args: &[String]) -> Result<(), String> {
    let mut path: Option<PathBuf> = None;
    let mut backend = BackendKind::Auto;
    let mut threads = 0usize;
    let mut one_file_system = true;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--backend" => {
                i += 1;
                let v = args.get(i).ok_or("--backend erwartet einen Wert")?;
                backend =
                    BackendKind::parse(v).ok_or_else(|| format!("unbekanntes Backend: {v}"))?;
            }
            "--threads" => {
                i += 1;
                threads = args
                    .get(i)
                    .ok_or("--threads erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --threads")?;
            }
            "--cross-fs" => one_file_system = false,
            flag if flag.starts_with('-') => {
                return Err(format!("unbekannte Option: {flag}"));
            }
            p => path = Some(PathBuf::from(p)),
        }
        i += 1;
    }

    let target = path.unwrap_or_else(|| PathBuf::from("."));
    tui::run_tui(target, backend, threads, one_file_system)
}

fn cmd_scan(args: &[String]) -> Result<(), String> {
    let mut path: Option<PathBuf> = None;
    let mut backend = BackendKind::Auto;
    let mut threads = 0usize;
    let mut depth = 2u16;
    let mut top = 30usize;
    let mut size_mode = SizeMode::Allocated;
    let mut one_file_system = true;
    let mut ext_top = 8usize;
    let mut show_errors = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--backend" => {
                i += 1;
                let v = args.get(i).ok_or("--backend erwartet einen Wert")?;
                backend =
                    BackendKind::parse(v).ok_or_else(|| format!("unbekanntes Backend: {v}"))?;
            }
            "--threads" => {
                i += 1;
                threads = args
                    .get(i)
                    .ok_or("--threads erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --threads")?;
            }
            "--depth" => {
                i += 1;
                depth = args
                    .get(i)
                    .ok_or("--depth erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --depth")?;
            }
            "--top" => {
                i += 1;
                top = args
                    .get(i)
                    .ok_or("--top erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --top")?;
            }
            "--ext-top" => {
                i += 1;
                ext_top = args
                    .get(i)
                    .ok_or("--ext-top erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --ext-top")?;
            }
            "--logical" => size_mode = SizeMode::Logical,
            "--cross-fs" => one_file_system = false,
            "--show-errors" => show_errors = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unbekannte Option: {flag}"));
            }
            p => path = Some(PathBuf::from(p)),
        }
        i += 1;
    }

    let path = path.unwrap_or_else(|| PathBuf::from("."));
    let mut vm = ViewModel::default();
    let outcome = vm.dispatch(Command::ScanSync {
        path: path.clone(),
        options: ScanOptions {
            one_file_system,
            threads,
            backend,
            ..ScanOptions::default()
        },
    })?;

    vm.dispatch(Command::SetSizeMode(size_mode))?;
    vm.dispatch(Command::ExpandToDepth(depth))?;

    let (backend_name, threads_used, elapsed, nodes, errors, error_samples) = match outcome {
        CommandOutcome::Scanned {
            backend,
            threads,
            elapsed,
            nodes,
            errors,
            error_samples,
            ..
        } => (backend, threads, elapsed, nodes, errors, error_samples),
        _ => unreachable!(),
    };

    let rows: Vec<_> = vm.visible_rows().iter().take(top).copied().collect();
    let proj_us = vm.last_projection_elapsed().as_secs_f64() * 1_000_000.0;
    let store = vm.store().unwrap();
    let mem = store.memory_stats();

    let de = cli_is_de();
    let t = |de_s: &'static str, en_s: &'static str| if de { de_s } else { en_s };
    println!(
        "K-LANI DirectorySize | {} | Backend: {} ({}T) | {:.1} ms ({:.0} E/s) | {:.1} B/Node | {}: {}",
        path.display(),
        backend_name,
        threads_used,
        elapsed.as_secs_f64() * 1000.0,
        nodes as f64 / elapsed.as_secs_f64().max(1e-9),
        mem.bytes_per_node,
        t("Fehler", "Errors"),
        errors,
    );
    println!("{}", "-".repeat(96));
    println!(
        "{:>11} {:>11} {:>6}  {:<12} {:>8}  Name",
        t("Belegt", "Allocated"),
        t("Logisch", "Logical"),
        t("Anteil", "Share"),
        t("Balken", "Bar"),
        t("Dateien", "Files")
    );
    println!("{}", "-".repeat(96));

    for row in &rows {
        let indent = "  ".repeat(row.depth as usize);
        let icon = if row.is_dir {
            if row.is_expanded {
                "▾ "
            } else {
                "▸ "
            }
        } else if row.is_symlink {
            "↪ "
        } else {
            "  "
        };
        let pct = row.percent_of_root * 100.0;
        let bar = format_bar(row.percent_of_parent, 12);
        let hl_tag = if row.is_hardlink_deduped { " [HL]" } else { "" };
        println!(
            "{:>11} {:>11} {:>5.1}%  {} {:>8}  {}{}{}{}",
            format_bytes_iec(row.allocated_size),
            format_bytes_iec(row.logical_size),
            pct,
            bar,
            if row.is_dir { row.file_count } else { 1 },
            indent,
            icon,
            dirsize_core::sanitize_terminal_text(&store.name_lossy(row.id)),
            hl_tag,
        );
    }

    if ext_top > 0 {
        let top_exts = store.extensions().top_by_allocated(ext_top);
        if !top_exts.is_empty() {
            println!(
                "\nTop-{ext_top} {}:",
                t(
                    "Dateitypen (nach belegtem Platz)",
                    "file types (by allocated size)"
                )
            );
            for (ext, st) in top_exts {
                println!(
                    "  {:<15} {:>11} ({:>8} {}, {} {})",
                    dirsize_core::ext_display(ext, de),
                    format_bytes_iec(st.allocated_size),
                    st.file_count,
                    t("Dateien", "files"),
                    t("logisch", "logical"),
                    format_bytes_iec(st.logical_size),
                );
            }
        }
    }

    println!(
        "\nArena: {} ({} {}) | Projection: {:.1} µs",
        format_bytes_iec(mem.total_bytes as u64),
        mem.live_nodes,
        t("Knoten", "nodes"),
        proj_us,
    );

    if show_errors && !error_samples.is_empty() {
        println!(
            "\n{} ({errors} {}):",
            t(
                "Übersprungene Pfade / Zugriffsfehler",
                "Skipped paths / access errors"
            ),
            t("gesamt, max. 200 gezeigt", "total, max. 200 shown")
        );
        for err in &error_samples {
            println!("  {} -> {}", err.path.display(), err.reason);
        }
    }

    Ok(())
}

fn cmd_log(args: &[String]) -> Result<(), String> {
    let mut limit = 50usize;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" | "-n" => {
                i += 1;
                limit = args
                    .get(i)
                    .ok_or("--limit erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --limit")?;
            }
            other => return Err(format!("unbekannte Option für log: {other}")),
        }
        i += 1;
    }

    if let Some(p) = ActionLog::default_path() {
        println!("Protokolldatei: {}", p.display());
    }
    let entries = ActionLog::read_recent(limit);
    if entries.is_empty() {
        println!("Noch keine Lösch- oder Verschiebeaktionen protokolliert.");
        return Ok(());
    }
    println!("{}", "-".repeat(104));
    for e in entries {
        let dst = e
            .destination
            .as_ref()
            .map(|p| format!("  ->  {}", p.display()))
            .unwrap_or_default();
        println!(
            "{} | {:<9} | {:>10} | {:>6} Eintr. | {}{dst}",
            e.timestamp,
            e.kind.as_str(),
            format_bytes_short(e.bytes),
            e.items,
            e.source.display(),
        );
    }
    Ok(())
}

fn cmd_bench(args: &[String]) -> Result<(), String> {
    let mut path: Option<PathBuf> = None;
    let mut backend = None;
    let mut synthetic_files = 50_000usize;
    let mut runs = 3usize;
    let mut threads = 0usize;
    let mut compare_du = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--backend" => {
                i += 1;
                let value = args.get(i).ok_or("--backend erwartet einen Wert")?;
                backend = Some(
                    BackendKind::parse(value)
                        .ok_or_else(|| format!("unbekanntes Backend: {value}"))?,
                );
            }
            "--synthetic-files" => {
                i += 1;
                synthetic_files = args
                    .get(i)
                    .ok_or("--synthetic-files erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --synthetic-files")?;
            }
            "--runs" => {
                i += 1;
                runs = args
                    .get(i)
                    .ok_or("--runs erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --runs")?;
            }
            "--threads" => {
                i += 1;
                threads = args
                    .get(i)
                    .ok_or("--threads erwartet eine Zahl")?
                    .parse()
                    .map_err(|_| "ungültige Zahl für --threads")?;
            }
            "--compare-du" => compare_du = true,
            flag if flag.starts_with('-') => {
                return Err(format!("unbekannte Option: {flag}"));
            }
            p => path = Some(PathBuf::from(p)),
        }
        i += 1;
    }

    bench::run_bench(path, synthetic_files, runs, threads, compare_du, backend)
}
