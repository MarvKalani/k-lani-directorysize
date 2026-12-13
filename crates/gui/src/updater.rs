//! Update check and one-click update from the npm registry.
//!
//! The checks that need no network live in `dirsize_core::update`. Here: asking the registry
//! with the system `curl` (absolute path, HTTPS only, never via `PATH`), downloading and
//! checking the package, swapping the program files and restarting.

use dirsize_core::update::{self, InstallKind, NpmRelease};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// One day between automatic checks.
pub const CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;

/// Where the update stands; owned by the app, advanced by [`UpdateState::poll`].
#[derive(Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking(Receiver<Result<Option<NpmRelease>, String>>),
    Available(NpmRelease),
    Installing(NpmRelease, Receiver<Result<PathBuf, String>>),
    /// Installed; holds the new program to start.
    Installed(PathBuf),
    Failed(NpmRelease, String),
}

impl UpdateState {
    /// Picks up results of the background threads. Returns `true` while work is running.
    pub fn poll(&mut self) -> bool {
        match self {
            UpdateState::Checking(rx) => match rx.try_recv() {
                Ok(Ok(Some(rel))) => *self = UpdateState::Available(rel),
                // No newer version, offline, curl missing: stay quiet.
                Ok(_) | Err(TryRecvError::Disconnected) => *self = UpdateState::Idle,
                Err(TryRecvError::Empty) => return true,
            },
            UpdateState::Installing(rel, rx) => match rx.try_recv() {
                Ok(Ok(exe)) => *self = UpdateState::Installed(exe),
                Ok(Err(e)) => *self = UpdateState::Failed(rel.clone(), e),
                Err(TryRecvError::Disconnected) => {
                    *self = UpdateState::Failed(rel.clone(), "update thread stopped".into())
                }
                Err(TryRecvError::Empty) => return true,
            },
            _ => {}
        }
        false
    }

    pub fn start_check() -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(check());
        });
        UpdateState::Checking(rx)
    }

    pub fn start_install(rel: NpmRelease) -> Self {
        let (tx, rx) = mpsc::channel();
        let job = rel.clone();
        std::thread::spawn(move || {
            let _ = tx.send(install(&job));
        });
        UpdateState::Installing(rel, rx)
    }
}

/// How this copy was installed (decides between one-click update and a hint).
pub fn install_kind() -> InstallKind {
    let is_store = crate::platform::MAC_APP_STORE || crate::fm_integration::is_packaged();
    let Ok(exe) = std::env::current_exe() else {
        return InstallKind::ReadOnly;
    };
    let writable = exe.parent().is_some_and(update::dir_writable);
    let kind = InstallKind::detect(&exe, is_store, writable);
    // A renamed program would be left behind by the swap: update by hand.
    if kind == InstallKind::Portable
        && exe.file_name().and_then(|n| n.to_str()) != Some(gui_file_name())
    {
        return InstallKind::ReadOnly;
    }
    kind
}

fn gui_file_name() -> &'static str {
    if cfg!(windows) {
        "k-dirsize-gui.exe"
    } else {
        "k-dirsize-gui"
    }
}

/// The running version. Debug builds can pretend to be older to test the update for real
/// (`KDIRSIZE_UPDATE_TEST_VERSION=0.0.1`); release builds ignore the variable.
pub fn current_version() -> String {
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var("KDIRSIZE_UPDATE_TEST_VERSION") {
        return v;
    }
    env!("CARGO_PKG_VERSION").to_string()
}

/// Debug builds check at every start while the test variable is set.
pub fn force_check() -> bool {
    cfg!(debug_assertions) && std::env::var_os("KDIRSIZE_UPDATE_TEST_VERSION").is_some()
}

/// Removes `*.old` / `*.new` from a previous update next to the program.
pub fn cleanup_after_update() {
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        update::cleanup_leftovers(&dir);
    }
}

/// Starts the new program (with the folder that was open) and ends this one.
pub fn restart(exe: &Path, open_path: Option<&Path>) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    if let Some(p) = open_path {
        cmd.arg(p);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn().map_err(|e| e.to_string())?;
    std::process::exit(0);
}

fn check() -> Result<Option<NpmRelease>, String> {
    let pkg = update::platform_package().ok_or("no npm package for this platform")?;
    let body = fetch(&update::latest_url(pkg), 20, 1 << 20)?;
    let text = String::from_utf8(body).map_err(|_| "npm: answer is not UTF-8")?;
    let rel = update::parse_npm_latest(&text, pkg)?;
    Ok(update::is_newer(&rel.version, &current_version()).then_some(rel))
}

fn install(rel: &NpmRelease) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("program folder unknown")?.to_path_buf();

    let tgz = fetch(&rel.tarball, 600, 256 << 20)?;
    if update::sha512(&tgz) != rel.sha512 {
        return Err("download does not match the SHA-512 published on npm".into());
    }
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(&tgz[..])
        .take(512 << 20)
        .read_to_end(&mut tar)
        .map_err(|e| format!("unpacking failed: {e}"))?;

    let wanted = update::package_files();
    let names: Vec<&str> = wanted.iter().map(|(src, _)| *src).collect();
    let entries = update::tar_extract(&tar, &names)?;
    let mut files = Vec::new();
    for (src, dest) in &wanted {
        match entries.iter().find(|(n, _)| n == src) {
            Some((_, data)) => files.push((dest.to_string(), data.clone())),
            // The programs must be there; notices are optional.
            None if dest.starts_with("k-dirsize") => {
                return Err(format!("package lacks {src}"));
            }
            None => {}
        }
    }
    for (name, data) in &files {
        if name.starts_with("k-dirsize") && !looks_like_program(data) {
            return Err(format!(
                "{name} in the package is not a program for this system"
            ));
        }
    }
    update::swap_in(&dir, &files).map_err(|e| format!("could not replace the program: {e}"))?;
    Ok(dir.join(gui_file_name()))
}

fn looks_like_program(data: &[u8]) -> bool {
    if cfg!(windows) {
        data.starts_with(b"MZ")
    } else if cfg!(target_os = "macos") {
        data.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) || data.starts_with(&[0xca, 0xfe, 0xba, 0xbe])
    } else {
        data.starts_with(b"\x7fELF")
    }
}

/// The system curl, by absolute path only.
pub(super) fn curl_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot")?;
        let p = PathBuf::from(root).join("System32").join("curl.exe");
        p.is_file().then_some(p)
    }
    #[cfg(not(windows))]
    {
        ["/usr/bin/curl", "/bin/curl"]
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    }
}

/// HTTPS GET with the system curl; no console window on Windows.
fn fetch(url: &str, max_secs: u32, limit: usize) -> Result<Vec<u8>, String> {
    if !url.starts_with(update::REGISTRY) {
        return Err("only registry.npmjs.org is allowed".into());
    }
    let curl = curl_path().ok_or("curl not found")?;
    let mut cmd = Command::new(curl);
    cmd.args([
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--fail",
        "--silent",
        "--show-error",
        "--max-time",
        &max_secs.to_string(),
        "--max-filesize",
        &limit.to_string(),
        "--user-agent",
        concat!("k-dirsize/", env!("CARGO_PKG_VERSION")),
        url,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if msg.is_empty() {
            format!("curl exit {}", out.status)
        } else {
            msg
        });
    }
    if out.stdout.len() > limit {
        return Err("download too large".into());
    }
    Ok(out.stdout)
}
