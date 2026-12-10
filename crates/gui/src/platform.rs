pub use dirsize_scanner::MountInfo as QuickMount;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(target_os = "linux")]
use std::process::Stdio;

pub const MAC_APP_STORE: bool = cfg!(all(target_os = "macos", feature = "mac-app-store"));

pub fn discover_quick_mounts() -> Vec<QuickMount> {
    if MAC_APP_STORE {
        Vec::new()
    } else {
        dirsize_scanner::discover_mounts()
    }
}

/// A disconnected drive can take seconds to answer. Keep the last list visible while
/// a single worker refreshes it. A request during discovery queues one more pass.
pub struct MountRefresh {
    requests: std::sync::mpsc::SyncSender<()>,
    updates: std::sync::mpsc::Receiver<Vec<QuickMount>>,
}

impl MountRefresh {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let (requests, pending) = std::sync::mpsc::sync_channel(1);
        let (results, updates) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            while pending.recv().is_ok() {
                if results.send(discover_quick_mounts()).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self { requests, updates }
    }

    pub fn request(&self) {
        let _ = self.requests.try_send(());
    }

    pub fn poll(&self) -> Option<Vec<QuickMount>> {
        self.updates.try_iter().last()
    }
}

pub fn require_scan_access(_path: &Path) -> Result<(), String> {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    if !super::mac_app_store::can_scan(_path) {
        return Err(
            "Ordner zuerst im Auswahldialog freigeben. Select the folder with the folder picker first."
                .into(),
        );
    }
    Ok(())
}

pub fn require_destination_access(path: &Path) -> Result<(), String> {
    if !MAC_APP_STORE {
        return Ok(());
    }
    if path
        .components()
        .any(|component| component == std::path::Component::ParentDir)
    {
        return Err("Choose a destination without parent directory references.".into());
    }
    let parent = path
        .ancestors()
        .find(|ancestor| ancestor.symlink_metadata().is_ok())
        .ok_or("Destination directory could not be found.")?;
    require_scan_access(parent)
}

/// Verhindert Argument-Injection, falls ein relativer Pfad mit `-` beginnt (z. B. `-h.mp3` -> `./-h.mp3`).
#[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
fn safe_cli_path(path: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if path.is_relative() && path.as_os_str().as_bytes().starts_with(b"-") {
            return Path::new(".").join(path);
        }
    }
    path.to_path_buf()
}

/// Öffnet eine Datei direkt mit der System-Standardanwendung (z. B. `.mp3`, `.pdf`, `.png`)
/// bzw. ein Verzeichnis im System-Dateimanager.
///
/// Sicherheit: Unter Windows wird bewusst **nicht** `cmd /C start` verwendet, da `cmd.exe`
/// Metazeichen (`&`, `|`, `^`, `%`) im Dateinamen interpretieren würde (Command-Injection
/// über präparierte Dateinamen). `explorer.exe <pfad>` öffnet die Datei mit der verknüpften App.
pub fn open_path_externally(path: &Path) -> Result<(), String> {
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    return super::mac_app_store::open_file(path);

    #[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
    open_path_with_system_command(path)
}

#[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
fn open_path_with_system_command(path: &Path) -> Result<(), String> {
    let safe_path = safe_cli_path(path);
    #[cfg(target_os = "linux")]
    let res = Command::new("xdg-open")
        .arg(&safe_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    #[cfg(all(target_os = "macos", not(feature = "mac-app-store")))]
    let res = Command::new("open").arg(&safe_path).spawn();

    #[cfg(target_os = "windows")]
    let res = Command::new("explorer").arg(&safe_path).spawn();

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let res: std::io::Result<std::process::Child> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Plattform nicht unterstützt",
    ));

    res.map(|_| ())
        .map_err(|e| format!("Externes Öffnen fehlgeschlagen: {e}"))
}

pub fn open_system_trash() -> Result<(), String> {
    #[cfg(not(any(windows, target_os = "macos")))]
    let command = ("xdg-open", "trash:///");
    #[cfg(target_os = "macos")]
    let command = ("/usr/bin/open", "trash://");
    #[cfg(windows)]
    let command = ("explorer.exe", "shell:RecycleBinFolder");
    Command::new(command.0)
        .arg(command.1)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Öffnet eine (fest verdrahtete) https-URL im Standardbrowser – ohne `webbrowser`-Crate,
/// da eframe hier mit `default-features = false` (ohne „links“) gebaut wird.
pub fn open_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(format!("Nur https-Links erlaubt: {url}"));
    }
    #[cfg(target_os = "linux")]
    let res = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    #[cfg(target_os = "macos")]
    let res = Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let res = Command::new("explorer").arg(url).spawn();
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let res: std::io::Result<std::process::Child> = Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Plattform nicht unterstützt",
    ));
    res.map(|_| ())
        .map_err(|e| format!("Link öffnen fehlgeschlagen ({url}): {e}"))
}

/// Prozent-kodiert einen absoluten Pfad als `file://`-URI (RFC 8089), wie ihn
/// `org.freedesktop.FileManager1.ShowItems` erwartet. Kommas werden ebenfalls kodiert,
/// da `dbus-send` Array-Elemente an Kommas trennt.
#[cfg(any(target_os = "linux", test))]
fn path_to_file_uri(path: &Path) -> String {
    #[cfg(unix)]
    let bytes: Vec<u8> = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes: Vec<u8> = path.to_string_lossy().as_bytes().to_vec();

    let mut out = String::from("file://");
    for &b in &bytes {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Zeigt eine Datei im System-Dateimanager an und **markiert** sie dort
/// (Verzeichnisse werden direkt geöffnet).
///
/// Linux: zuerst der XDG-Standard `org.freedesktop.FileManager1.ShowItems` via D-Bus
/// (Nautilus, Dolphin, Nemo, Caja, Thunar, PCManFM-Qt …), danach bekannte
/// `--select`-Aufrufe, zuletzt `xdg-open` auf den Elternordner.
/// Die Kandidaten werden in einem Hintergrund-Thread probiert, damit die GUI nie blockiert.
pub fn open_in_file_manager(path: &Path) -> Result<(), String> {
    if !path.exists() && path.symlink_metadata().is_err() {
        return Err(format!("Pfad existiert nicht: {}", path.display()));
    }

    #[cfg(target_os = "linux")]
    {
        if path.is_dir() {
            return Command::new("xdg-open")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Dateimanager konnte nicht gestartet werden: {e}"));
        }
        let path = path.to_path_buf();
        std::thread::Builder::new()
            .name("reveal-in-fm".into())
            .spawn(move || reveal_file_linux(&path))
            .map(|_| ())
            .map_err(|e| format!("Dateimanager konnte nicht gestartet werden: {e}"))
    }

    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    {
        super::mac_app_store::reveal_file(path)
    }

    #[cfg(all(target_os = "macos", not(feature = "mac-app-store")))]
    {
        let res = if path.is_dir() {
            Command::new("open").arg(path).spawn()
        } else {
            Command::new("open").arg("-R").arg(path).spawn()
        };
        res.map(|_| ())
            .map_err(|e| format!("Dateimanager konnte nicht gestartet werden: {e}"))
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let res = if path.is_dir() {
            Command::new("explorer").arg(path).spawn()
        } else {
            // explorer.exe erwartet exakt `/select,"C:\pfad mit leerzeichen\datei.mp3"` –
            // Rusts Standard-Quoting würde das gesamte Argument in Anführungszeichen setzen.
            let p = path.to_string_lossy().replace('"', "");
            Command::new("explorer")
                .raw_arg(format!("/select,\"{p}\""))
                .spawn()
        };
        res.map(|_| ())
            .map_err(|e| format!("Dateimanager konnte nicht gestartet werden: {e}"))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Err("Dateimanager auf dieser Plattform nicht unterstützt.".into())
    }
}

/// Native folder picker for the active desktop platform.
pub fn pick_folder_dialog(initial: Option<&Path>) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        // 1. zenity (GNOME / GTK)
        let mut z = Command::new("zenity");
        z.args([
            "--file-selection",
            "--directory",
            "--title=Ordner zum Scannen wählen",
        ]);
        if let Some(dir) = initial {
            if dir.is_dir() {
                let mut s = dir.to_string_lossy().into_owned();
                if !s.ends_with('/') {
                    s.push('/');
                }
                z.arg(format!("--filename={s}"));
            }
        }
        if let Ok(out) = z.output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
            return None;
        }

        // 2. kdialog (KDE)
        let mut k = Command::new("kdialog");
        k.arg("--getexistingdirectory");
        k.arg(initial.and_then(|p| p.to_str()).unwrap_or("."));
        if let Ok(out) = k.output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
        None
    }

    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    {
        super::mac_app_store::pick_folder(initial)
    }

    #[cfg(all(target_os = "macos", not(feature = "mac-app-store")))]
    {
        // Sicherheit: Pfad als argv-Parameter statt String-Interpolation übergeben (schützt vor
        // Zeilenumbrüchen/Anführungszeichen in APFS-Dateinamen).
        let out = if let Some(dir) = initial.filter(|d| d.is_dir()) {
            Command::new("osascript")
                .args([
                    "-e",
                    "on run argv\nPOSIX path of (choose folder with prompt \"Ordner zum Scannen wählen\" default location (POSIX file (item 1 of argv)))\nend run",
                    "--",
                ])
                .arg(dir)
                .output()
                .ok()?
        } else {
            Command::new("osascript")
                .args([
                    "-e",
                    "POSIX path of (choose folder with prompt \"Ordner zum Scannen wählen\")",
                ])
                .output()
                .ok()?
        };
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // Sicherheit: Startpfad per Umgebungsvariable übergeben statt in PowerShell-Code zu
        // interpolieren (PowerShell wertet u. a. Unicode-Anführungszeichen U+2018/U+2019 als
        // String-Begrenzer aus -> sonst Code-Injection über präparierte Ordnernamen!).
        let ps = "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = 'Ordner zum Scannen waehlen'; \
             if ($env:K_DIRSIZE_INIT_DIR) { $d.SelectedPath = $env:K_DIRSIZE_INIT_DIR }; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { [Console]::Out.Write($d.SelectedPath) }";
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-STA", "-Command", ps])
            .creation_flags(CREATE_NO_WINDOW);
        if let Some(dir) = initial.filter(|d| d.is_dir()) {
            cmd.env("K_DIRSIZE_INIT_DIR", dir);
        } else {
            cmd.env_remove("K_DIRSIZE_INIT_DIR");
        }
        let out = cmd.output().ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = initial;
        None
    }
}

#[cfg(target_os = "linux")]
fn reveal_file_linux(path: &Path) {
    let quiet = |cmd: &mut Command| -> bool {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };

    // 1. XDG-Standard: org.freedesktop.FileManager1.ShowItems (markiert die Datei)
    let uri = path_to_file_uri(path);
    if quiet(
        Command::new("dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--reply-timeout=3000",
                "--dest=org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("array:string:{uri}"))
            .arg("string:"),
    ) {
        return;
    }
    if quiet(
        Command::new("gdbus")
            .args([
                "call",
                "--session",
                "--timeout=3",
                "--dest",
                "org.freedesktop.FileManager1",
                "--object-path",
                "/org/freedesktop/FileManager1",
                "--method",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("['{uri}']"))
            .arg(""),
    ) {
        return;
    }

    // 2. Dateimanager mit eigener Markier-Option (spawn, nicht warten – laufen dauerhaft)
    let spawn_quiet = |prog: &str, args: &[&std::ffi::OsStr]| -> bool {
        Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    };
    let p = path.as_os_str();
    let sel = std::ffi::OsStr::new("--select");
    // (Nemo, Caja, Thunar & Co. implementieren bereits FileManager1 aus Schritt 1.)
    for prog in ["nautilus", "dolphin"] {
        if spawn_quiet(prog, &[sel, p]) {
            return;
        }
    }

    // 3. Fallback: Elternordner öffnen
    let parent = path.parent().unwrap_or(path);
    let _ = spawn_quiet("xdg-open", &[parent.as_os_str()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_is_percent_encoded() {
        let uri = path_to_file_uri(Path::new("/home/a b/Lied, Teil 1 (ä).mp3"));
        assert_eq!(
            uri,
            "file:///home/a%20b/Lied%2C%20Teil%201%20%28%C3%A4%29.mp3"
        );
    }
}

/// Windows exposes the current user's recycle bin through the shell, per volume.
#[cfg(windows)]
pub fn recycle_bin_size(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[repr(C, packed)]
    struct Info {
        size: u32,
        bytes: i64,
        items: i64,
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHQueryRecycleBinW(root: *const u16, info: *mut Info) -> i32;
    }
    let root = path.ancestors().last()?;
    let wide: Vec<_> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut info = Info {
        size: std::mem::size_of::<Info>() as u32,
        bytes: 0,
        items: 0,
    };
    (unsafe { SHQueryRecycleBinW(wide.as_ptr(), &mut info) } == 0).then(|| info.bytes.max(0) as u64)
}
