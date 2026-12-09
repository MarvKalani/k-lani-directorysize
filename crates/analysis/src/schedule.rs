//! Windows Task Scheduler integration. Registration uses the current user's interactive token.
use std::io;
use std::path::Path;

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
    validate_time(time)?;
    if name.trim().is_empty() || name.contains(['\\', '/', '\0']) {
        return Err(io::Error::other("Invalid task name"));
    }
    if !exe.is_file() || !root.is_dir() || !output.parent().is_some_and(Path::is_dir) {
        return Err(io::Error::other("Executable or directory unavailable"));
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
