//! "Open with…": choose the program for a file instead of only the default app.
//!
//! - Windows: the system's own chooser (`OpenAs_RunDLL`).
//! - Linux: programs whose `.desktop` entry handles the file's MIME type (default app first).
//! - macOS: not offered (Finder's "Open With" has no command-line equivalent).

use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub name: String,
    pub is_default: bool,
    exec: String,
}

/// Windows has a system dialog; elsewhere the menu lists the apps itself.
pub const HAS_SYSTEM_DIALOG: bool = cfg!(windows);

pub fn supported() -> bool {
    cfg!(any(windows, target_os = "linux"))
}

#[cfg(windows)]
pub fn system_dialog(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    // rundll32 takes the rest of the line verbatim; quoting the path would break it.
    Command::new("rundll32.exe")
        .arg("shell32.dll,OpenAs_RunDLL")
        .raw_arg(path.as_os_str())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(not(windows))]
pub fn system_dialog(_path: &Path) -> Result<(), String> {
    Err("not available".into())
}

/// Programs that can open `path` (cached per file, so menus can call this every frame).
pub fn apps_for(path: &Path) -> Vec<App> {
    #[cfg(target_os = "linux")]
    {
        use std::sync::Mutex;
        static CACHE: Mutex<Option<(PathBuf, Vec<App>)>> = Mutex::new(None);
        let mut g = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((p, apps)) = g.as_ref() {
            if p == path {
                return apps.clone();
            }
        }
        let apps = linux::apps_for(path);
        *g = Some((path.to_path_buf(), apps.clone()));
        apps
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        Vec::new()
    }
}

pub fn launch(app: &App, path: &Path) -> Result<(), String> {
    let argv = exec_argv(&app.exec, path);
    let (prog, args) = argv.split_first().ok_or("empty Exec line")?;
    Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", app.name))
}

/// Splits a desktop-entry `Exec=` value and fills in the file (spec: field codes, quoting).
fn exec_argv(exec: &str, path: &Path) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            '\\' if in_quotes => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token || !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            c => cur.push(c),
        }
    }
    if has_token || !cur.is_empty() {
        tokens.push(cur);
    }
    let file = path.to_string_lossy().into_owned();
    let mut out = Vec::new();
    let mut used = false;
    for t in tokens {
        match t.as_str() {
            "%f" | "%F" | "%u" | "%U" => {
                out.push(file.clone());
                used = true;
            }
            "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            _ => out.push(t.replace("%%", "%")),
        }
    }
    if !used {
        out.push(file);
    }
    out
}

#[cfg(target_os = "linux")]
mod linux {
    use super::App;
    use std::collections::HashMap;
    use std::path::Path;
    #[cfg(target_os = "linux")]
    use std::path::PathBuf;
    use std::process::Command;

    fn query(args: &[&str]) -> Option<String> {
        let out = Command::new("xdg-mime").args(args).output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn app_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            Some(d) => dirs.push(PathBuf::from(d)),
            None => dirs.extend(home.map(|h| h.join(".local/share"))),
        }
        let sys = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        dirs.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
        dirs.into_iter().map(|d| d.join("applications")).collect()
    }

    pub(super) struct Entry {
        pub name: String,
        pub exec: String,
        pub mimes: Vec<String>,
    }

    pub(super) fn parse_desktop(text: &str) -> Option<Entry> {
        let mut in_main = false;
        let mut kv: HashMap<&str, &str> = HashMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_main = line == "[Desktop Entry]";
                continue;
            }
            if !in_main || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                kv.entry(k.trim()).or_insert(v.trim());
            }
        }
        let is = |k: &str| kv.get(k).is_some_and(|v| v.eq_ignore_ascii_case("true"));
        if kv.get("Type").copied().unwrap_or("Application") != "Application"
            || is("NoDisplay")
            || is("Hidden")
            || is("Terminal")
        {
            return None;
        }
        Some(Entry {
            name: kv.get("Name")?.to_string(),
            exec: kv.get("Exec")?.to_string(),
            mimes: kv
                .get("MimeType")?
                .split(';')
                .filter(|m| !m.is_empty())
                .map(str::to_string)
                .collect(),
        })
    }

    pub fn apps_for(path: &Path) -> Vec<App> {
        let safe_path = if path.is_relative() && path.to_string_lossy().starts_with('-') {
            Path::new(".").join(path)
        } else {
            path.to_path_buf()
        };
        let Some(mime) = query(&["query", "filetype", &safe_path.to_string_lossy()]) else {
            return Vec::new();
        };
        let default_id = query(&["query", "default", &mime]);
        // Earlier directories win (user entries override system ones with the same id).
        let mut seen: HashMap<String, ()> = HashMap::new();
        let mut apps: Vec<App> = Vec::new();
        for dir in app_dirs() {
            let mut files: Vec<(String, PathBuf)> = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        // one level of vendor subfolders (e.g. kde4/), id = "kde4-name.desktop"
                        if let Ok(sub) = std::fs::read_dir(&p) {
                            for s in sub.flatten() {
                                let id = format!(
                                    "{}-{}",
                                    e.file_name().to_string_lossy(),
                                    s.file_name().to_string_lossy()
                                );
                                files.push((id, s.path()));
                            }
                        }
                    } else {
                        files.push((e.file_name().to_string_lossy().into_owned(), p));
                    }
                }
            }
            for (id, p) in files {
                if !id.ends_with(".desktop") || seen.insert(id.clone(), ()).is_some() {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else {
                    continue;
                };
                if let Some(entry) = parse_desktop(&text) {
                    if entry.mimes.iter().any(|m| m == &mime) {
                        apps.push(App {
                            is_default: default_id.as_deref() == Some(id.as_str()),
                            name: entry.name,
                            exec: entry.exec,
                        });
                    }
                }
            }
        }
        apps.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        apps.dedup_by(|a, b| a.name == b.name && a.exec == b.exec);
        apps.truncate(20);
        apps
    }
}

#[cfg(test)]
mod tests {
    use super::exec_argv;
    use std::path::Path;

    #[test]
    fn exec_field_codes_and_quotes() {
        let p = Path::new("/tmp/my file.png");
        assert_eq!(
            exec_argv("gimp-2.10 %U", p),
            vec!["gimp-2.10", "/tmp/my file.png"]
        );
        assert_eq!(
            exec_argv(r#""/opt/My App/bin" --new %f %i"#, p),
            vec!["/opt/My App/bin", "--new", "/tmp/my file.png"]
        );
        assert_eq!(
            exec_argv("viewer", p),
            vec!["viewer", "/tmp/my file.png"],
            "file appended"
        );
        assert_eq!(
            exec_argv("x --rate=50%% %F", p),
            vec!["x", "--rate=50%", "/tmp/my file.png"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_parsing_skips_hidden_and_terminal_apps() {
        use super::linux::parse_desktop;
        let ok = "[Desktop Entry]\nType=Application\nName=Viewer\nExec=viewer %f\nMimeType=image/png;image/jpeg;\n[Desktop Action x]\nName=Other\n";
        let e = parse_desktop(ok).unwrap();
        assert_eq!(e.name, "Viewer");
        assert_eq!(e.mimes, vec!["image/png", "image/jpeg"]);
        assert!(
            parse_desktop(&ok.replace("Type=Application", "Type=Application\nNoDisplay=true"))
                .is_none()
        );
        assert!(
            parse_desktop(&ok.replace("Type=Application", "Type=Application\nTerminal=true"))
                .is_none()
        );
    }
}
