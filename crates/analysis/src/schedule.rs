//! Daily reports run by the system's scheduler:
//! - Windows: Task Scheduler, in the current user's interactive session.
//! - Linux: a systemd user timer (`~/.config/systemd/user/k-dirsize-report-NAME.timer`).
//! - macOS: a LaunchAgent (`~/Library/LaunchAgents/de.k-lani.k-dirsize.report.NAME.plist`).
//!
//! Each task runs `k-dirsize report ROOT --output FILE`; `{timestamp}` in the file name keeps
//! older reports. The unit and plist texts are built here as plain strings so they can be tested
//! without touching the user's scheduler.
use std::io;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

/// Prefix of systemd units and launchd labels created by k-dirsize.
pub const UNIT_PREFIX: &str = "k-dirsize-report-";
pub const LAUNCHD_PREFIX: &str = "de.k-lani.k-dirsize.report.";

/// Checks a task before it is registered (same rules on every system).
pub fn validate(root: &Path, output: &Path, name: &str, time: &str) -> io::Result<()> {
    validate_time(time)?;
    if name.trim().is_empty() || name.chars().count() > 64 || name.contains(['\\', '/', '\0']) {
        return Err(io::Error::other("Invalid task name"));
    }
    if !root.is_dir() || !output.parent().is_some_and(Path::is_dir) {
        return Err(io::Error::other("Folder or report directory unavailable"));
    }
    if !output
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.contains("{timestamp}"))
        || crate::report::FormatKind::from_path(output).is_none()
    {
        return Err(io::Error::other(
            "Expected report-{timestamp}.csv/.xlsx/.pdf/.html",
        ));
    }
    Ok(())
}

/// File-name safe form of a task name: `Weekly C:` → `weekly-c`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "report".into()
    } else {
        out
    }
}

/// One argument for systemd's `ExecStart=`: quoted, with `\`, `"`, `%` and `$` escaped.
fn systemd_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn path_str(p: &Path) -> io::Result<&str> {
    let s = p.to_str().ok_or_else(|| io::Error::other("Invalid path"))?;
    if s.contains(['\n', '\r', '\0']) {
        return Err(io::Error::other("Invalid path"));
    }
    Ok(s)
}

/// systemd user service and timer for a daily report.
pub fn systemd_units(
    exe: &Path,
    root: &Path,
    output: &Path,
    name: &str,
    time: &str,
) -> io::Result<(String, String)> {
    validate_time(time)?;
    let title = name.replace(['\n', '\r'], " ").replace('%', "%%");
    let service = format!(
        "[Unit]\nDescription=k-dirsize report: {title}\n\n[Service]\nType=oneshot\nExecStart={} report {} --output {}\n",
        systemd_quote(path_str(exe)?),
        systemd_quote(path_str(root)?),
        systemd_quote(path_str(output)?),
    );
    let timer = format!(
        "[Unit]\nDescription=Daily k-dirsize report: {title}\n\n[Timer]\nOnCalendar=*-*-* {time}:00\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n"
    );
    Ok((service, timer))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// launchd LaunchAgent for a daily report.
pub fn launchd_plist(
    label: &str,
    exe: &Path,
    root: &Path,
    output: &Path,
    time: &str,
) -> io::Result<String> {
    validate_time(time)?;
    let (h, m) = time.split_once(':').unwrap_or(("0", "0"));
    let (h, m): (u8, u8) = (h.parse().unwrap_or(0), m.parse().unwrap_or(0));
    let args = [
        path_str(exe)?,
        "report",
        path_str(root)?,
        "--output",
        path_str(output)?,
    ]
    .iter()
    .map(|a| format!("\t\t<string>{}</string>\n", xml_escape(a)))
    .collect::<String>();
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n<dict>\n\
\t<key>Label</key>\n\t<string>{}</string>\n\
\t<key>ProgramArguments</key>\n\t<array>\n{args}\t</array>\n\
\t<key>StartCalendarInterval</key>\n\t<dict>\n\
\t\t<key>Hour</key>\n\t\t<integer>{h}</integer>\n\
\t\t<key>Minute</key>\n\t\t<integer>{m}</integer>\n\
\t</dict>\n\
\t<key>ProcessType</key>\n\t<string>Background</string>\n\
</dict>\n</plist>\n",
        xml_escape(label)
    ))
}

pub fn validate_time(time: &str) -> io::Result<()> {
    let (h, m) = time
        .split_once(':')
        .ok_or_else(|| io::Error::other("HH:MM"))?;
    if h.len() != 2
        || m.len() != 2
        || !time
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 2 || b.is_ascii_digit())
        || !h.parse::<u8>().is_ok_and(|v| v < 24)
        || !m.parse::<u8>().is_ok_and(|v| v < 60)
    {
        return Err(io::Error::other("HH:MM (00:00–23:59)"));
    }
    Ok(())
}

pub fn arguments(root: &Path, output: &Path) -> io::Result<String> {
    fn quote(path: &Path) -> io::Result<String> {
        let value = path
            .to_str()
            .ok_or_else(|| io::Error::other("Invalid path"))?;
        if value.contains(['"', '\r', '\n']) {
            return Err(io::Error::other("Invalid Windows path"));
        }
        let trailing = value.chars().rev().take_while(|c| *c == '\\').count();
        Ok(format!("\"{value}{}\"", "\\".repeat(trailing)))
    }
    Ok(format!(
        "report {} --output {}",
        quote(root)?,
        quote(output)?
    ))
}

#[cfg(windows)]
pub fn register(exe: &Path, root: &Path, output: &Path, name: &str, time: &str) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    validate(root, output, name, time)?;
    if !exe.is_file() {
        return Err(io::Error::other("Executable unavailable"));
    }
    let script = r#"$ErrorActionPreference='Stop'
$action=New-ScheduledTaskAction -Execute $env:KLANI_EXE -Argument $env:KLANI_ARGS
$time=[datetime]::ParseExact($env:KLANI_TIME,'HH:mm',[Globalization.CultureInfo]::InvariantCulture)
$trigger=New-ScheduledTaskTrigger -Daily -At $time
$identity=[Security.Principal.WindowsIdentity]::GetCurrent().Name
$principal=New-ScheduledTaskPrincipal -UserId $identity -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName $env:KLANI_NAME -Action $action -Trigger $trigger -Principal $principal -ErrorAction Stop | Out-Null"#;
    let system =
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot missing"))?;
    let result = std::process::Command::new(
        Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    )
    .creation_flags(0x0800_0000)
    .args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
    ])
    .env("KLANI_EXE", exe)
    .env("KLANI_ARGS", arguments(root, output)?)
    .env("KLANI_TIME", time)
    .env("KLANI_NAME", name)
    .output()?;
    if !result.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&result.stderr).trim().to_owned(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub fn list() -> io::Result<Vec<String>> {
    Err(io::Error::other(
        "Windows: tasks are listed in Task Scheduler (taskschd.msc)",
    ))
}

#[cfg(windows)]
pub fn remove(_name: &str) -> io::Result<()> {
    Err(io::Error::other(
        "Windows: remove the task in Task Scheduler (taskschd.msc)",
    ))
}

/// Runs a system tool by absolute path; its error output becomes the error.
#[cfg(unix)]
fn run_tool(candidates: &[&str], args: &[&str]) -> io::Result<()> {
    let exe = candidates
        .iter()
        .map(Path::new)
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::other(format!("{} not found", candidates[0])))?;
    let out = std::process::Command::new(exe).args(args).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ))
    }
}

#[cfg(unix)]
fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(target_os = "linux")]
fn systemd_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirsize_core::home_dir().map(|h| h.join(".config")))
        .ok_or_else(|| io::Error::other("HOME missing"))?;
    Ok(base.join("systemd").join("user"))
}

#[cfg(target_os = "linux")]
fn systemctl(args: &[&str]) -> io::Result<()> {
    let mut all = vec!["--user"];
    all.extend_from_slice(args);
    run_tool(&["/usr/bin/systemctl", "/bin/systemctl"], &all)
}

/// Writes the service and timer and starts the timer. Returns the timer file.
#[cfg(target_os = "linux")]
pub fn register(
    exe: &Path,
    root: &Path,
    output: &Path,
    name: &str,
    time: &str,
) -> io::Result<PathBuf> {
    validate(root, output, name, time)?;
    if !exe.is_file() {
        return Err(io::Error::other("Executable unavailable"));
    }
    let dir = systemd_dir()?;
    std::fs::create_dir_all(&dir)?;
    let unit = format!("{UNIT_PREFIX}{}", slug(name));
    let (service, timer) = systemd_units(exe, root, output, name, time)?;
    let timer_path = dir.join(format!("{unit}.timer"));
    let service_path = dir.join(format!("{unit}.service"));
    write_new(&service_path, &service)?;
    write_new(&timer_path, &timer)?;
    let started = systemctl(&["daemon-reload"])
        .and_then(|_| systemctl(&["enable", "--now", &format!("{unit}.timer")]));
    if let Err(e) = started {
        // Leave nothing half set up behind.
        let _ = std::fs::remove_file(&timer_path);
        let _ = std::fs::remove_file(&service_path);
        return Err(e);
    }
    Ok(timer_path)
}

/// Names (slugs) of the report tasks k-dirsize created.
#[cfg(target_os = "linux")]
pub fn list() -> io::Result<Vec<String>> {
    list_in(&systemd_dir()?, UNIT_PREFIX, ".timer")
}

#[cfg(target_os = "linux")]
pub fn remove(name: &str) -> io::Result<()> {
    let unit = format!("{UNIT_PREFIX}{}", slug(name));
    let dir = systemd_dir()?;
    let timer = dir.join(format!("{unit}.timer"));
    if !timer.is_file() {
        return Err(io::Error::other(format!("{} not found", timer.display())));
    }
    // Not loaded (e.g. created on another machine) is fine: the files go anyway.
    let _ = systemctl(&["disable", "--now", &format!("{unit}.timer")]);
    std::fs::remove_file(&timer)?;
    let _ = std::fs::remove_file(dir.join(format!("{unit}.service")));
    let _ = systemctl(&["daemon-reload"]);
    Ok(())
}

#[cfg(target_os = "macos")]
fn launch_agents_dir() -> io::Result<PathBuf> {
    dirsize_core::home_dir()
        .map(|h| h.join("Library").join("LaunchAgents"))
        .ok_or_else(|| io::Error::other("HOME missing"))
}

#[cfg(target_os = "macos")]
fn gui_domain() -> String {
    format!("gui/{}", unsafe { libc::getuid() })
}

/// Writes the LaunchAgent and loads it. Returns the plist file.
#[cfg(target_os = "macos")]
pub fn register(
    exe: &Path,
    root: &Path,
    output: &Path,
    name: &str,
    time: &str,
) -> io::Result<PathBuf> {
    validate(root, output, name, time)?;
    if !exe.is_file() {
        return Err(io::Error::other("Executable unavailable"));
    }
    let dir = launch_agents_dir()?;
    std::fs::create_dir_all(&dir)?;
    let label = format!("{LAUNCHD_PREFIX}{}", slug(name));
    let path = dir.join(format!("{label}.plist"));
    write_new(&path, &launchd_plist(&label, exe, root, output, time)?)?;
    let domain = gui_domain();
    // Replace an older version of the same task.
    let _ = run_tool(
        &["/bin/launchctl"],
        &["bootout", &format!("{domain}/{label}")],
    );
    if let Err(e) = run_tool(
        &["/bin/launchctl"],
        &["bootstrap", &domain, path.to_str().unwrap_or_default()],
    ) {
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

#[cfg(target_os = "macos")]
pub fn list() -> io::Result<Vec<String>> {
    list_in(&launch_agents_dir()?, LAUNCHD_PREFIX, ".plist")
}

#[cfg(target_os = "macos")]
pub fn remove(name: &str) -> io::Result<()> {
    let label = format!("{LAUNCHD_PREFIX}{}", slug(name));
    let path = launch_agents_dir()?.join(format!("{label}.plist"));
    if !path.is_file() {
        return Err(io::Error::other(format!("{} not found", path.display())));
    }
    let _ = run_tool(
        &["/bin/launchctl"],
        &["bootout", &format!("{}/{label}", gui_domain())],
    );
    std::fs::remove_file(&path)
}

#[cfg(unix)]
fn list_in(dir: &Path, prefix: &str, suffix: &str) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(rest) = name
            .strip_prefix(prefix)
            .and_then(|r| r.strip_suffix(suffix))
        {
            out.push(rest.to_string());
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn register(_: &Path, _: &Path, _: &Path, _: &str, _: &str) -> io::Result<PathBuf> {
    Err(io::Error::other("No supported scheduler on this system"))
}
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn list() -> io::Result<Vec<String>> {
    Ok(Vec::new())
}
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn remove(_: &str) -> io::Result<()> {
    Err(io::Error::other("No supported scheduler on this system"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_file_name_safe() {
        assert_eq!(slug("Weekly C: report"), "weekly-c-report");
        assert_eq!(slug("  ##  "), "report");
        assert_eq!(slug("Fotos 2026"), "fotos-2026");
    }

    #[test]
    fn systemd_units_quote_and_escape() {
        let (service, timer) = systemd_units(
            Path::new("/opt/k dirsize/k-dirsize"),
            Path::new("/home/a/100% $HOME"),
            Path::new("/home/a/reports/r-{timestamp}.html"),
            "Home 100%",
            "07:05",
        )
        .unwrap();
        assert!(service.contains(
            "ExecStart=\"/opt/k dirsize/k-dirsize\" report \"/home/a/100%% $$HOME\" --output \"/home/a/reports/r-{timestamp}.html\""
        ));
        assert!(service.contains("Description=k-dirsize report: Home 100%%"));
        assert!(timer.contains("OnCalendar=*-*-* 07:05:00"));
        assert!(timer.contains("Persistent=true"));
        assert!(systemd_units(
            Path::new("/x"),
            Path::new("/y"),
            Path::new("/z"),
            "n",
            "25:00"
        )
        .is_err());
        assert!(systemd_units(
            Path::new("/x"),
            Path::new("/a\nb"),
            Path::new("/z"),
            "n",
            "01:00"
        )
        .is_err());
    }

    #[test]
    fn launchd_plist_escapes_and_sets_time() {
        let p = launchd_plist(
            "de.k-lani.k-dirsize.report.home",
            Path::new("/Applications/K-LANI DirectorySize.app/Contents/MacOS/k-dirsize"),
            Path::new("/Users/a/R&D <x>"),
            Path::new("/Users/a/r-{timestamp}.csv"),
            "18:30",
        )
        .unwrap();
        assert!(p.contains("<string>/Users/a/R&amp;D &lt;x&gt;</string>"));
        assert!(p.contains("<key>Hour</key>\n\t\t<integer>18</integer>"));
        assert!(p.contains("<key>Minute</key>\n\t\t<integer>30</integer>"));
        assert!(p.contains("<string>report</string>"));
    }

    #[test]
    fn validation_needs_timestamp_and_known_format() {
        let dir = std::env::temp_dir();
        assert!(validate(&dir, &dir.join("r-{timestamp}.html"), "n", "08:00").is_ok());
        assert!(validate(&dir, &dir.join("r.html"), "n", "08:00").is_err());
        assert!(validate(&dir, &dir.join("r-{timestamp}.txt"), "n", "08:00").is_err());
        assert!(validate(&dir, &dir.join("r-{timestamp}.csv"), "a/b", "08:00").is_err());
    }
}
