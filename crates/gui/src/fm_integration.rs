//! "Open with k-dirsize" in the system file manager's right-click menu.
//!
//! The state lives in the system (registry entries / menu files), not in settings.conf, so the
//! settings checkbox always shows what is really installed.
//!
//! - Windows: `HKCU\Software\Classes\{Directory, Directory\Background, Drive}\shell\k-dirsize`
//!   (per user, no admin rights; on Windows 11 under "Show more options").
//! - Linux: Dolphin service menu (Plasma 6 and 5), Nautilus script, Nemo action. Deliberately
//!   **no** `MimeType=inode/directory` application entry: that could make k-dirsize the default
//!   handler for folders and hijack double-clicks in the file manager.
//! - macOS: not supported yet (needs a Finder Quick Action bundle).

use std::path::PathBuf;

/// Marker written into every file we create, so we only ever remove our own files.
#[cfg(any(target_os = "linux", test))]
const MARKER: &str = "k-dirsize-integration";

#[derive(Clone, Debug, Default)]
pub struct FmStatus {
    pub supported: bool,
    pub installed: bool,
    /// Program path the installed entries launch (to detect a moved/updated binary).
    pub registered_exe: Option<PathBuf>,
}

pub fn current_gui_exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

pub fn status() -> FmStatus {
    imp::status()
}

/// Installs (or refreshes, e.g. after the program moved) or removes the menu entries.
/// `label` is the menu text where the platform has no per-language entries (Windows).
pub fn set_enabled(enable: bool, label: &str) -> Result<(), String> {
    if enable {
        let exe = current_gui_exe().ok_or("cannot determine the program path")?;
        imp::install(&exe, label)
    } else {
        imp::uninstall()
    }
}

// ------------------------------------------------------------------ Linux

#[cfg(target_os = "linux")]
mod imp {
    use super::{FmStatus, MARKER};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn data_home() -> Option<PathBuf> {
        if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(x));
        }
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join(".local/share"))
    }

    pub(super) fn targets(base: &Path) -> [PathBuf; 4] {
        [
            base.join("kio/servicemenus/k-dirsize.desktop"),
            base.join("kservices5/ServiceMenus/k-dirsize.desktop"),
            base.join("nautilus/scripts/Open with k-dirsize"),
            base.join("nemo/actions/k-dirsize.nemo_action"),
        ]
    }

    /// Quote a path for a desktop-entry `Exec=` line (spec: double quotes, escape `"` `` ` `` `$` `\`).
    /// Control chars (`\n`, `\r`, `\0`) are stripped so they can never inject extra desktop keys.
    pub(super) fn exec_quote(p: &Path) -> String {
        let s = p.to_string_lossy();
        let mut out = String::from("\"");
        for ch in s.chars() {
            if matches!(ch, '\n' | '\r' | '\0') {
                continue;
            }
            if matches!(ch, '"' | '`' | '$' | '\\') {
                out.push('\\');
            }
            out.push(ch);
        }
        out.push('"');
        out
    }

    fn reject_control_chars(p: &Path) -> Result<(), String> {
        if p.to_string_lossy()
            .chars()
            .any(|c| matches!(c, '\n' | '\r' | '\0'))
        {
            return Err("Programmpfad enthält unzulässige Steuerzeichen.".into());
        }
        Ok(())
    }

    /// Single-quote for POSIX sh.
    pub(super) fn sh_quote(p: &Path) -> String {
        format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
    }

    fn icon_value() -> String {
        let icon = data_home().map(|d| d.join("icons/hicolor/scalable/apps/k-dirsize.svg"));
        match icon {
            Some(p) if p.is_file() => p.to_string_lossy().into_owned(),
            _ => "folder".into(),
        }
    }

    pub(super) fn dolphin_entry(exe: &Path, icon: &str) -> String {
        format!(
            "# {MARKER}: created by k-dirsize (Settings → file manager integration)\n\
             [Desktop Entry]\n\
             Type=Service\n\
             ServiceTypes=KonqPopupMenu/Plugin\n\
             MimeType=inode/directory;\n\
             Actions=openWithKDirsize;\n\
             X-KDE-Priority=TopLevel\n\
             \n\
             [Desktop Action openWithKDirsize]\n\
             Name=Open with k-dirsize\n\
             Name[de]=Mit k-dirsize öffnen\n\
             Icon={icon}\n\
             Exec={} %f\n",
            exec_quote(exe)
        )
    }

    pub(super) fn nautilus_script(exe: &Path) -> String {
        format!(
            "#!/bin/sh\n\
             # {MARKER}: created by k-dirsize (Settings → file manager integration)\n\
             # Nautilus passes the selection as arguments and runs in the current folder.\n\
             target=\"${{1:-.}}\"\n\
             exec {} \"$(realpath -- \"$target\")\"\n",
            sh_quote(exe)
        )
    }

    pub(super) fn nemo_action(exe: &Path, icon: &str) -> String {
        format!(
            "# {MARKER}: created by k-dirsize (Settings → file manager integration)\n\
             [Nemo Action]\n\
             Name=Open with k-dirsize\n\
             Comment=Show what takes the space in this folder\n\
             Exec={} %F\n\
             Icon-Name={icon}\n\
             Selection=s\n\
             Extensions=dir;\n",
            exec_quote(exe)
        )
    }

    fn write(path: &Path, content: &str, executable: bool) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        // Never overwrite a file that someone else put there.
        if let Ok(old) = fs::read_to_string(path) {
            if !old.contains(MARKER) {
                return Err(format!(
                    "{} exists and was not created by k-dirsize",
                    path.display()
                ));
            }
        }
        fs::write(path, content).map_err(|e| format!("{}: {e}", path.display()))?;
        if executable {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    }

    pub(super) fn install_at(base: &Path, exe: &Path) -> Result<(), String> {
        reject_control_chars(exe)?;
        let icon = icon_value().replace(['\n', '\r', '\0'], "");
        let [dolphin6, dolphin5, nautilus, nemo] = targets(base);
        let entry = dolphin_entry(exe, &icon);
        // Plasma 6 only runs service menus that are executable.
        write(&dolphin6, &entry, true)?;
        write(&dolphin5, &entry, true)?;
        write(&nautilus, &nautilus_script(exe), true)?;
        write(&nemo, &nemo_action(exe, &icon), false)?;
        Ok(())
    }

    pub(super) fn uninstall_at(base: &Path) -> Result<(), String> {
        for p in targets(base) {
            if let Ok(content) = fs::read_to_string(&p) {
                if content.contains(MARKER) {
                    fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn status_at(base: &Path) -> FmStatus {
        let [dolphin6, ..] = targets(base);
        let mut st = FmStatus {
            supported: true,
            ..FmStatus::default()
        };
        for p in targets(base) {
            if fs::read_to_string(&p).is_ok_and(|c| c.contains(MARKER)) {
                st.installed = true;
            }
        }
        if let Ok(c) = fs::read_to_string(dolphin6) {
            st.registered_exe = c
                .lines()
                .find_map(|l| l.strip_prefix("Exec="))
                .and_then(|rest| rest.strip_suffix(" %f"))
                .map(|q| {
                    let inner = q.trim_matches('"');
                    let mut out = String::new();
                    let mut esc = false;
                    for ch in inner.chars() {
                        if esc || ch != '\\' {
                            out.push(ch);
                            esc = false;
                        } else {
                            esc = true;
                        }
                    }
                    PathBuf::from(out)
                });
        }
        st
    }

    pub fn status() -> FmStatus {
        match data_home() {
            Some(base) => status_at(&base),
            None => FmStatus::default(),
        }
    }

    pub fn install(exe: &Path, _label: &str) -> Result<(), String> {
        let base = data_home().ok_or("HOME is not set")?;
        install_at(&base, exe)
    }

    pub fn uninstall() -> Result<(), String> {
        let base = data_home().ok_or("HOME is not set")?;
        uninstall_at(&base)
    }
}

// ------------------------------------------------------------------ Windows

#[cfg(windows)]
mod imp {
    use super::FmStatus;
    use std::path::{Path, PathBuf};

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const KEY_READ: u32 = 0x20019;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hkey: isize,
            sub_key: *const u16,
            reserved: u32,
            class: *const u16,
            options: u32,
            sam: u32,
            security: *const core::ffi::c_void,
            result: *mut isize,
            disposition: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(
            hkey: isize,
            sub_key: *const u16,
            options: u32,
            sam: u32,
            result: *mut isize,
        ) -> i32;
        fn RegSetValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: u32,
            kind: u32,
            data: *const u8,
            len: u32,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            len: *mut u32,
        ) -> i32;
        fn RegDeleteTreeW(hkey: isize, sub_key: *const u16) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    #[cfg(test)]
    pub(super) fn delete_tree(path: &str) {
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(path).as_ptr()) };
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// (sub key below the classes root, placeholder for the clicked item)
    const ENTRIES: [(&str, &str); 3] = [
        (r"Directory\shell\k-dirsize", "%1"),
        (r"Directory\Background\shell\k-dirsize", "%V"),
        (r"Drive\shell\k-dirsize", "%1"),
    ];

    fn set_default(path: &str, value: &str, extra: &[(&str, &str)]) -> Result<(), String> {
        let mut key: isize = 0;
        let mut disp = 0u32;
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null(),
                &mut key,
                &mut disp,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("registry {path}: error {rc}"));
        }
        let mut result = Ok(());
        for (name, val) in std::iter::once(&("", value)).chain(extra.iter()) {
            let data = wide(val);
            let rc = unsafe {
                RegSetValueExW(
                    key,
                    if name.is_empty() {
                        std::ptr::null()
                    } else {
                        wide(name).as_ptr()
                    },
                    0,
                    REG_SZ,
                    data.as_ptr() as *const u8,
                    (data.len() * 2) as u32,
                )
            };
            if rc != ERROR_SUCCESS {
                result = Err(format!("registry {path}\\{name}: error {rc}"));
            }
        }
        unsafe { RegCloseKey(key) };
        result
    }

    pub(super) fn get_default(path: &str) -> Option<String> {
        let mut key: isize = 0;
        if unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                KEY_READ,
                &mut key,
            )
        } != ERROR_SUCCESS
        {
            return None;
        }
        let mut buf = vec![0u16; 2048];
        let mut len = (buf.len() * 2) as u32;
        let mut kind = 0u32;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                std::ptr::null(),
                std::ptr::null_mut(),
                &mut kind,
                buf.as_mut_ptr() as *mut u8,
                &mut len,
            )
        };
        unsafe { RegCloseKey(key) };
        if rc != ERROR_SUCCESS || kind != REG_SZ {
            return None;
        }
        let n = (len as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        Some(s.trim_end_matches('\0').to_string())
    }

    pub(super) fn install_at(classes: &str, exe: &Path, label: &str) -> Result<(), String> {
        let exe_s = exe.to_string_lossy();
        for (sub, placeholder) in ENTRIES {
            let base = format!(r"{classes}\{sub}");
            set_default(&base, label, &[("Icon", &format!("\"{exe_s}\",0"))])?;
            set_default(
                &format!(r"{base}\command"),
                &format!("\"{exe_s}\" \"{placeholder}\""),
                &[],
            )?;
        }
        Ok(())
    }

    pub(super) fn uninstall_at(classes: &str) -> Result<(), String> {
        for (sub, _) in ENTRIES {
            let path = format!(r"{classes}\{sub}");
            let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&path).as_ptr()) };
            if rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND {
                return Err(format!("registry {path}: error {rc}"));
            }
        }
        Ok(())
    }

    pub(super) fn status_at(classes: &str) -> FmStatus {
        let cmd = get_default(&format!(r"{classes}\{}\command", ENTRIES[0].0));
        FmStatus {
            supported: true,
            installed: cmd.is_some(),
            registered_exe: cmd.and_then(|c| {
                let rest = c.strip_prefix('"')?;
                rest.split_once('"').map(|(exe, _)| PathBuf::from(exe))
            }),
        }
    }

    const CLASSES: &str = r"Software\Classes";

    pub fn status() -> FmStatus {
        status_at(CLASSES)
    }

    pub fn install(exe: &Path, label: &str) -> Result<(), String> {
        install_at(CLASSES, exe, label)
    }

    pub fn uninstall() -> Result<(), String> {
        uninstall_at(CLASSES)
    }
}

// ------------------------------------------------------------------ other (macOS, …)

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use super::FmStatus;
    use std::path::Path;

    pub fn status() -> FmStatus {
        FmStatus::default()
    }

    pub fn install(_exe: &Path, _label: &str) -> Result<(), String> {
        Err("not available on this system yet".into())
    }

    pub fn uninstall() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_install_status_uninstall_in_temp_dir() {
        use super::imp::*;
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        let base = std::env::temp_dir().join(format!("k-dirsize-fm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let exe = Path::new("/opt/My Apps/k-dirsize \"beta\"/k-dirsize-gui");

        assert!(!status_at(&base).installed);
        install_at(&base, exe).unwrap();
        let st = status_at(&base);
        assert!(st.installed);
        assert_eq!(
            st.registered_exe.as_deref(),
            Some(exe),
            "Exec quoting round-trips"
        );
        for p in targets(&base) {
            assert!(p.is_file(), "{}", p.display());
        }
        let [d6, _, naut, _] = targets(&base);
        assert_eq!(
            std::fs::metadata(&d6).unwrap().permissions().mode() & 0o111,
            0o111
        );
        assert_eq!(
            std::fs::metadata(&naut).unwrap().permissions().mode() & 0o111,
            0o111
        );
        let script = std::fs::read_to_string(&naut).unwrap();
        assert!(script.contains("exec '/opt/My Apps/k-dirsize \"beta\"/k-dirsize-gui'"));
        let entry = std::fs::read_to_string(&d6).unwrap();
        assert!(entry.contains(r#"Exec="/opt/My Apps/k-dirsize \"beta\"/k-dirsize-gui" %f"#));
        assert!(
            !entry.contains("[Desktop Entry]\nType=Application"),
            "never an app handler"
        );

        // Refuses to overwrite foreign files, and uninstall leaves them alone.
        std::fs::write(&naut, "#!/bin/sh\necho mine\n").unwrap();
        assert!(install_at(&base, exe).is_err());
        uninstall_at(&base).unwrap();
        assert!(naut.is_file(), "foreign file kept");
        assert!(!d6.exists());
        assert!(!status_at(&base).installed);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn windows_registry_round_trip_in_test_key() {
        use super::imp::*;
        use std::path::Path;
        let classes = r"Software\k-dirsize-test\Classes";
        let exe = Path::new(r"C:\Program Files\k dirsize\k-dirsize-gui.exe");
        let _ = uninstall_at(classes);
        assert!(!status_at(classes).installed);
        install_at(classes, exe, "Open with k-dirsize").unwrap();
        let st = status_at(classes);
        assert!(st.installed);
        assert_eq!(st.registered_exe.as_deref(), Some(exe));
        let q = |sub: &str| get_default(&format!(r"{classes}\{sub}"));
        let exe_q = r#""C:\Program Files\k dirsize\k-dirsize-gui.exe""#;
        assert_eq!(
            q(r"Directory\shell\k-dirsize").as_deref(),
            Some("Open with k-dirsize")
        );
        assert_eq!(
            q(r"Directory\shell\k-dirsize\command"),
            Some(format!(r#"{exe_q} "%1""#))
        );
        assert_eq!(
            q(r"Directory\Background\shell\k-dirsize\command"),
            Some(format!(r#"{exe_q} "%V""#))
        );
        assert_eq!(
            q(r"Drive\shell\k-dirsize\command"),
            Some(format!(r#"{exe_q} "%1""#))
        );
        uninstall_at(classes).unwrap();
        assert!(!status_at(classes).installed);
        uninstall_at(classes).unwrap(); // idempotent
        delete_tree(r"Software\k-dirsize-test");
    }

    #[test]
    fn marker_is_stable() {
        assert_eq!(super::MARKER, "k-dirsize-integration");
    }
}
