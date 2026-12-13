//! "What is this, can it go?" – short explanations for well-known big folders and files
//! (`WinSxS`, `hiberfil.sys`, Docker data, AI model caches …).
//!
//! The table here covers places that are *not* simply safe to delete, or that need the owning
//! tool; everything the cleanup rules recognize ([`crate::cleanup`]) is explained by them as a
//! fallback, so there is one source for "safe to delete".

use crate::cleanup::{self, Rule};
use crate::{NodeId, TreeStore};
use std::path::Path;

/// Can it go?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Review,
    /// Can be deleted; it is created again when needed.
    CanGo,
    /// Do not delete by hand; the owning tool frees the space.
    UseTool,
    /// Needed; leave it.
    Keep,
}

impl Verdict {
    pub fn label(self, de: bool) -> &'static str {
        match (self, de) {
            (Self::Review, true) => "Vor dem Löschen prüfen",
            (Self::Review, false) => "Review before removing",
            (Self::CanGo, true) => "Kann weg",
            (Self::CanGo, false) => "Can go",
            (Self::UseTool, true) => "Nur mit dem passenden Werkzeug",
            (Self::UseTool, false) => "Only with the right tool",
            (Self::Keep, true) => "Behalten",
            (Self::Keep, false) => "Keep",
        }
    }
}

/// Where a known item lives.
#[derive(Clone, Copy, Debug)]
enum At {
    /// The path ends with these components (`/`-separated, case is ignored).
    End(&'static str),
    /// Exactly this absolute path (Unix).
    Abs(&'static str),
}

struct Known {
    at: At,
    verdict: Verdict,
    what_de: &'static str,
    what_en: &'static str,
    how_de: &'static str,
    how_en: &'static str,
}

/// The answer for one folder or file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explanation {
    pub verdict: Verdict,
    /// What it is.
    pub what: String,
    /// What to do about it.
    pub how: String,
}

macro_rules! k {
    ($at:expr, $v:ident, $wd:expr, $we:expr, $hd:expr, $he:expr) => {
        Known {
            at: $at,
            verdict: Verdict::$v,
            what_de: $wd,
            what_en: $we,
            how_de: $hd,
            how_en: $he,
        }
    };
}

use At::{Abs, End};

#[rustfmt::skip]
const KNOWN: &[Known] = &[
    // ---------------------------------------------------------------- Windows
    k!(End("hiberfil.sys"), UseTool,
        "Ruhezustand von Windows: ein Abbild des Arbeitsspeichers.",
        "Windows hibernation: an image of the memory.",
        "Nicht löschen. `powercfg /hibernate off` in einer Administrator-Konsole entfernt sie; danach gibt es keinen Ruhezustand und keinen Schnellstart mehr.",
        "Do not delete. `powercfg /hibernate off` in an administrator console removes it; hibernation and Fast Startup are then gone."),
    k!(End("pagefile.sys"), Keep,
        "Auslagerungsdatei von Windows.",
        "Windows page file.",
        "Nicht löschen. Die Größe lässt sich unter Systemeigenschaften › Erweitert › Leistung › Virtueller Arbeitsspeicher festlegen.",
        "Do not delete. Its size can be set under System Properties › Advanced › Performance › Virtual memory."),
    k!(End("swapfile.sys"), Keep,
        "Auslagerung für Apps aus dem Microsoft Store, von Windows verwaltet.",
        "Swap for Microsoft Store apps, managed by Windows.",
        "Nicht löschen.",
        "Do not delete."),
    k!(End("Windows/WinSxS"), UseTool,
        "Komponentenspeicher: Systemdateien und ältere Versionen nach Updates. Viele Dateien sind Hardlinks und belegen den Platz nur einmal.",
        "Component store: system files and older versions after updates. Many files are hard links and take the space only once.",
        "Nie von Hand löschen. `Dism /Online /Cleanup-Image /StartComponentCleanup` oder Datenträgerbereinigung › Systemdateien bereinigen.",
        "Never delete by hand. `Dism /Online /Cleanup-Image /StartComponentCleanup` or Disk Cleanup › Clean up system files."),
    k!(End("Windows.old"), UseTool,
        "Die vorherige Windows-Installation nach einem großen Update. Windows entfernt sie nach etwa zehn Tagen selbst.",
        "The previous Windows installation after a major update. Windows removes it by itself after about ten days.",
        "Einstellungen › System › Speicher › Temporäre Dateien › Vorherige Windows-Installation(en). Danach ist kein Zurück zur alten Version mehr möglich.",
        "Settings › System › Storage › Temporary files › Previous Windows installation(s). Going back to the old version is then no longer possible."),
    k!(End("Windows/SoftwareDistribution/Download"), UseTool,
        "Heruntergeladene Windows-Updates.",
        "Downloaded Windows updates.",
        "Datenträgerbereinigung › Systemdateien bereinigen › Windows Update-Bereinigung.",
        "Disk Cleanup › Clean up system files › Windows Update Cleanup."),
    k!(End("Windows/Installer"), Keep,
        "Installationsdaten der installierten Programme (MSI), gebraucht für Reparatur, Updates und Deinstallation.",
        "Setup data of installed programs (MSI), needed for repair, updates and uninstalling.",
        "Nicht löschen. Programme, die nicht mehr gebraucht werden, unter Einstellungen › Apps deinstallieren.",
        "Do not delete. Uninstall programs you no longer need under Settings › Apps."),
    k!(End("ProgramData/Package Cache"), Keep,
        "Installationspakete (Visual Studio, Laufzeitbibliotheken) für Reparatur und Deinstallation.",
        "Setup packages (Visual Studio, runtimes) for repair and uninstalling.",
        "Nicht von Hand löschen; nicht mehr gebrauchte Programme deinstallieren.",
        "Do not delete by hand; uninstall programs you no longer need."),
    k!(End("System Volume Information"), UseTool,
        "Wiederherstellungspunkte, Schattenkopien und Indexdaten von Windows.",
        "Windows restore points, shadow copies and index data.",
        "Systemsteuerung › Wiederherstellung › Systemwiederherstellung konfigurieren › Konfigurieren: Belegung begrenzen oder Punkte löschen.",
        "Control Panel › Recovery › Configure System Restore › Configure: limit the usage or delete restore points."),
    k!(End("$Recycle.Bin"), UseTool,
        "Papierkorb aller Benutzer dieses Laufwerks.",
        "Recycle Bin of all users on this drive.",
        "Papierkorb leeren.",
        "Empty the Recycle Bin."),
    k!(End("Windows/MEMORY.DMP"), Review,
        "Speicherabbild nach einem Systemabsturz (Bluescreen).",
        "Memory dump after a system crash (blue screen).",
        "Kann weg, wenn der Absturz nicht mehr untersucht werden soll.",
        "Can go once the crash no longer needs to be looked into."),
    k!(End("AppData/Local/Docker/wsl"), UseTool,
        "Virtuelle Platte von Docker Desktop mit Images, Containern und Volumes.",
        "Docker Desktop's virtual disk with images, containers and volumes.",
        "Ungenutztes mit `docker system prune -a` entfernen. Die Datei schrumpft nicht immer von selbst; Docker Desktop › Troubleshoot › Clean / Purge data setzt sie zurück.",
        "Remove unused data with `docker system prune -a`. The file does not always shrink by itself; Docker Desktop › Troubleshoot › Clean / Purge data resets it."),
    // ---------------------------------------------------------------- Linux
    k!(Abs("/swapfile"), Keep,
        "Auslagerungsdatei.",
        "Swap file.",
        "Nur nach `swapoff /swapfile` und Entfernen des Eintrags in /etc/fstab löschen.",
        "Delete only after `swapoff /swapfile` and removing its line from /etc/fstab."),
    k!(Abs("/var/lib/docker"), UseTool,
        "Docker: Images, Container, Volumes und Build-Cache.",
        "Docker: images, containers, volumes and build cache.",
        "Nie von Hand löschen. `docker system prune` entfernt Ungenutztes, mit `-a` auch alle unbenutzten Images, mit `--volumes` auch Volumes.",
        "Never delete by hand. `docker system prune` removes unused data, `-a` also all unused images, `--volumes` also volumes."),
    k!(End(".local/share/containers"), UseTool,
        "Podman: Images und Container des Benutzers.",
        "Podman: the user's images and containers.",
        "`podman system prune -a` entfernt Ungenutztes.",
        "`podman system prune -a` removes unused data."),
    k!(Abs("/var/log/journal"), UseTool,
        "Systemprotokoll von systemd (journald).",
        "systemd system log (journald).",
        "`sudo journalctl --vacuum-size=200M` verkleinert es; eine Obergrenze setzt `SystemMaxUse=` in journald.conf.",
        "`sudo journalctl --vacuum-size=200M` shrinks it; `SystemMaxUse=` in journald.conf sets a limit."),
    k!(Abs("/var/lib/snapd/snaps"), UseTool,
        "Snap-Pakete samt älterer Versionen.",
        "Snap packages including older versions.",
        "`sudo snap set system refresh.retain=2` behält weniger alte Versionen.",
        "`sudo snap set system refresh.retain=2` keeps fewer old versions."),
    k!(Abs("/var/lib/flatpak"), UseTool,
        "Flatpak-Apps und Laufzeiten für alle Benutzer.",
        "Flatpak apps and runtimes for all users.",
        "`flatpak uninstall --unused` entfernt nicht mehr gebrauchte Laufzeiten.",
        "`flatpak uninstall --unused` removes runtimes nothing uses any more."),
    k!(End(".local/share/flatpak"), UseTool,
        "Flatpak-Apps und Laufzeiten dieses Benutzers.",
        "This user's Flatpak apps and runtimes.",
        "`flatpak uninstall --user --unused` entfernt nicht mehr gebrauchte Laufzeiten.",
        "`flatpak uninstall --user --unused` removes runtimes nothing uses any more."),
    k!(Abs("/var/cache/apt/archives"), UseTool,
        "Heruntergeladene .deb-Pakete.",
        "Downloaded .deb packages.",
        "`sudo apt clean` leert den Ordner.",
        "`sudo apt clean` empties it."),
    k!(Abs("/var/cache/pacman/pkg"), UseTool,
        "Heruntergeladene Pakete von pacman, auch alte Versionen.",
        "Packages downloaded by pacman, old versions too.",
        "`paccache -r` behält nur die letzten drei Versionen.",
        "`paccache -r` keeps only the last three versions."),
    k!(Abs("/var/lib/systemd/coredump"), Review,
        "Speicherabbilder abgestürzter Programme.",
        "Memory dumps of crashed programs.",
        "Kann weg; `coredumpctl list` zeigt, wozu sie gehören.",
        "Can go; `coredumpctl list` shows what they belong to."),
    k!(End("lost+found"), Keep,
        "Von der Dateisystemprüfung gerettete Dateireste.",
        "File fragments rescued by the file system check.",
        "Inhalt ansehen und ggf. löschen; der Ordner selbst muss bleiben.",
        "Look at the content and delete it if useless; the folder itself must stay."),
    // ---------------------------------------------------------------- macOS
    k!(Abs("/private/var/vm"), Keep,
        "Auslagerung und Ruhezustand (sleepimage) von macOS.",
        "macOS swap and hibernation (sleepimage).",
        "Nicht löschen; macOS verwaltet den Ordner selbst.",
        "Do not delete; macOS manages it."),
    k!(End("Library/Developer/CoreSimulator"), UseTool,
        "iOS-Simulatoren von Xcode.",
        "Xcode's iOS simulators.",
        "`xcrun simctl delete unavailable` entfernt veraltete Geräte; Laufzeiten unter Xcode › Settings › Components.",
        "`xcrun simctl delete unavailable` removes outdated devices; runtimes under Xcode › Settings › Components."),
    k!(End("Library/Developer/Xcode/iOS DeviceSupport"), Review,
        "Debug-Symbole je iOS-Version angeschlossener Geräte.",
        "Debug symbols for each iOS version of connected devices.",
        "Ordner alter iOS-Versionen können weg; Xcode lädt sie beim nächsten Anschließen neu.",
        "Folders of old iOS versions can go; Xcode fetches them again on the next connection."),
    k!(End("Library/Developer/Xcode/Archives"), Keep,
        "App-Archive mit Debug-Symbolen veröffentlichter Versionen.",
        "App archives with debug symbols of released versions.",
        "Nur löschen, wenn Absturzberichte dieser Versionen nicht mehr ausgewertet werden.",
        "Delete only if crash reports of these versions no longer need symbolication."),
    k!(End("Library/Application Support/MobileSync/Backup"), UseTool,
        "Backups von iPhone und iPad.",
        "iPhone and iPad backups.",
        "Im Finder beim Gerät unter Backups verwalten löschen, nicht ordnerweise.",
        "Delete them in Finder under the device's Manage Backups, not folder by folder."),
    k!(End("Library/Containers/com.docker.docker"), UseTool,
        "Virtuelle Platte von Docker Desktop (Docker.raw).",
        "Docker Desktop's virtual disk (Docker.raw).",
        "Ungenutztes mit `docker system prune -a` entfernen; die Plattengröße unter Settings › Resources begrenzen.",
        "Remove unused data with `docker system prune -a`; cap the disk size under Settings › Resources."),
    k!(End("Photos Library.photoslibrary"), Keep,
        "Mediathek der Fotos-App.",
        "The Photos app library.",
        "Nur in der Fotos-App aufräumen, nie im Finder darin ändern.",
        "Clean it up only inside the Photos app, never change it in Finder."),
    k!(End(".Spotlight-V100"), Keep,
        "Suchindex von Spotlight.",
        "Spotlight search index.",
        "Nicht löschen; neu aufbauen lässt er sich über Systemeinstellungen › Spotlight.",
        "Do not delete; it can be rebuilt from System Settings › Spotlight."),
    k!(End(".DocumentRevisions-V100"), Keep,
        "Versionsverlauf von Dokumenten (macOS).",
        "Document version history (macOS).",
        "Nicht löschen.",
        "Do not delete."),
    // ---------------------------------------------------------------- AI models
    k!(End(".cache/huggingface"), Review,
        "Von Hugging Face geladene KI-Modelle und Datensätze.",
        "AI models and datasets downloaded from Hugging Face.",
        "`huggingface-cli delete-cache` wählt einzelne Modelle; was fehlt, wird bei Bedarf neu geladen.",
        "`huggingface-cli delete-cache` picks single models; anything missing is downloaded again when needed."),
    k!(End(".ollama"), UseTool,
        "Ollama: lokale Sprachmodelle und Einstellungen.",
        "Ollama: local language models and settings.",
        "`ollama list` zeigt die Modelle, `ollama rm NAME` entfernt eins.",
        "`ollama list` shows the models, `ollama rm NAME` removes one."),
    k!(End(".ollama/models"), UseTool,
        "Lokale Sprachmodelle von Ollama.",
        "Ollama's local language models.",
        "`ollama list` zeigt sie, `ollama rm NAME` entfernt eins.",
        "`ollama list` shows them, `ollama rm NAME` removes one."),
    k!(End(".lmstudio/models"), UseTool,
        "Lokale Sprachmodelle von LM Studio.",
        "LM Studio's local language models.",
        "In LM Studio unter My Models löschen.",
        "Delete them in LM Studio under My Models."),
    // ---------------------------------------------------------------- development
    k!(End(".android/avd"), UseTool,
        "Android-Emulatoren.",
        "Android emulators.",
        "Im Device Manager von Android Studio löschen.",
        "Delete them in Android Studio's Device Manager."),
    k!(End("Android/Sdk"), UseTool,
        "Android SDK: Plattformen, System-Images und Build-Tools.",
        "Android SDK: platforms, system images and build tools.",
        "Nicht gebrauchte Pakete im SDK Manager von Android Studio abwählen.",
        "Uncheck unused packages in Android Studio's SDK Manager."),
    k!(End("Library/Android/sdk"), UseTool,
        "Android SDK: Plattformen, System-Images und Build-Tools.",
        "Android SDK: platforms, system images and build tools.",
        "Nicht gebrauchte Pakete im SDK Manager von Android Studio abwählen.",
        "Uncheck unused packages in Android Studio's SDK Manager."),
    k!(End(".gradle/wrapper/dists"), Review,
        "Heruntergeladene Gradle-Versionen.",
        "Downloaded Gradle versions.",
        "Alte Versionen können weg; Gradle lädt die benötigte neu.",
        "Old versions can go; Gradle downloads the one it needs again."),
    k!(End(".m2/repository"), Review,
        "Paketcache von Maven.",
        "Maven's package cache.",
        "Kann weg; der nächste Build lädt alles neu (das dauert).",
        "Can go; the next build downloads everything again (takes a while)."),
    k!(End(".rustup/toolchains"), UseTool,
        "Installierte Rust-Toolchains.",
        "Installed Rust toolchains.",
        "`rustup toolchain list`, dann `rustup toolchain uninstall NAME`.",
        "`rustup toolchain list`, then `rustup toolchain uninstall NAME`."),
    k!(End(".nvm/versions"), UseTool,
        "Mit nvm installierte Node.js-Versionen.",
        "Node.js versions installed with nvm.",
        "`nvm ls`, dann `nvm uninstall VERSION`.",
        "`nvm ls`, then `nvm uninstall VERSION`."),
    k!(End("miniconda3/pkgs"), UseTool,
        "Paketcache von Conda.",
        "Conda's package cache.",
        "`conda clean --all` leert ihn.",
        "`conda clean --all` empties it."),
    k!(End("anaconda3/pkgs"), UseTool,
        "Paketcache von Conda.",
        "Conda's package cache.",
        "`conda clean --all` leert ihn.",
        "`conda clean --all` empties it."),
    k!(End("miniforge3/pkgs"), UseTool,
        "Paketcache von Conda.",
        "Conda's package cache.",
        "`conda clean --all` leert ihn.",
        "`conda clean --all` empties it."),
    k!(End(".cache/pip"), Review,
        "Download-Cache von pip.",
        "pip's download cache.",
        "`pip cache purge` leert ihn.",
        "`pip cache purge` empties it."),
    k!(End(".vagrant.d/boxes"), UseTool,
        "Vagrant-Boxen (Vorlagen für virtuelle Maschinen).",
        "Vagrant boxes (templates for virtual machines).",
        "`vagrant box prune` entfernt alte Versionen.",
        "`vagrant box prune` removes old versions."),
    k!(End("VirtualBox VMs"), Keep,
        "Virtuelle Maschinen von VirtualBox. Ihre Platten wachsen, schrumpfen aber nicht von selbst.",
        "VirtualBox virtual machines. Their disks grow but do not shrink by themselves.",
        "Nicht mehr gebrauchte Maschinen in VirtualBox entfernen (Alle Dateien löschen).",
        "Remove machines you no longer need in VirtualBox (Delete all files)."),
    k!(End("steamapps"), UseTool,
        "Installierte Steam-Spiele.",
        "Installed Steam games.",
        "Spiele in Steam deinstallieren oder dort auf ein anderes Laufwerk verschieben.",
        "Uninstall games in Steam or move them to another drive there."),
];

fn matches(at: At, path: &Path) -> bool {
    match at {
        Abs(abs) => path == Path::new(abs),
        End(end) => {
            let mut have = path.components().rev();
            end.rsplit('/').all(|part| {
                have.next()
                    .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case(part))
            })
        }
    }
}

/// Check the leaf first so the guide can skip building full paths for ordinary files.
pub fn needs_managed_check(name: &std::ffi::OsStr) -> bool {
    static NAMES: std::sync::OnceLock<std::collections::HashSet<String>> =
        std::sync::OnceLock::new();
    let names = NAMES.get_or_init(|| {
        KNOWN
            .iter()
            .filter(|k| matches!(k.verdict, Verdict::Keep | Verdict::UseTool))
            .map(|k| match k.at {
                Abs(path) | End(path) => path.rsplit('/').next().unwrap().to_ascii_lowercase(),
            })
            .collect()
    });
    let Some(s) = name.to_str() else { return false };
    if s.len() > 64 {
        return false;
    }
    let mut key = [0u8; 64];
    key[..s.len()].copy_from_slice(s.as_bytes());
    key[..s.len()].make_ascii_lowercase();
    names.contains(std::str::from_utf8(&key[..s.len()]).unwrap())
}

/// The hand-removal policy uses the same rules as the explanation in the UI.
pub fn keep_or_use_tool(path: &Path) -> bool {
    path.file_name().is_some_and(needs_managed_check)
        && KNOWN
            .iter()
            .any(|k| matches!(k.verdict, Verdict::Keep | Verdict::UseTool) && matches(k.at, path))
}

/// OS-managed directories, including their contents. Component boundaries matter:
/// a project called "Windows" or "Program Files Backup" is an ordinary directory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ManagedFolder {
    System,
    Programs,
}

impl ManagedFolder {
    pub fn label(self, de: bool) -> &'static str {
        match (self, de) {
            (Self::Programs, true) => "Programme",
            (Self::Programs, false) => "Programs",
            (Self::System, true) => "System",
            (Self::System, false) => "System",
        }
    }

    pub fn warning(self, de: bool) -> &'static str {
        match (self, de) {
            (Self::System, true) => "Vom Betriebssystem verwaltet. Manuelles Löschen kann das System beschädigen.",
            (Self::System, false) => "Managed by the operating system. Deleting these files manually can damage the system.",
            (Self::Programs, true) => "Installierte Programme. Zum Entfernen die Deinstallation oder den Paketmanager verwenden.",
            (Self::Programs, false) => "Installed software. Use the uninstaller or package manager to remove it.",
        }
    }
}

pub fn managed_folder(path: &Path) -> Option<ManagedFolder> {
    // CLI launches can pass a relative scan root. Resolve that spelling for classification.
    let absolute;
    let path = if path.is_relative()
        && !path
            .as_os_str()
            .as_encoded_bytes()
            .get(1)
            .is_some_and(|&b| b == b':')
        && !path.to_string_lossy().starts_with(r"\\")
    {
        absolute = std::path::absolute(path).ok()?;
        &absolute
    } else {
        path
    };
    use ManagedFolder::{Programs, System};
    if path.starts_with("/Applications") {
        return Some(Programs);
    }
    if ["/System", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc"]
        .iter()
        .any(|root| path.starts_with(root))
    {
        return Some(System);
    }
    let raw = path.to_str()?;
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    let bytes = raw.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'/' | b'\\')
    {
        return None;
    }
    #[cfg(windows)]
    {
        static ROOTS: std::sync::OnceLock<Vec<(String, ManagedFolder)>> =
            std::sync::OnceLock::new();
        let lower = raw.replace('\\', "/").to_ascii_lowercase();
        for (root, kind) in ROOTS.get_or_init(|| {
            [
                ("SystemRoot", System),
                ("ProgramFiles", Programs),
                ("ProgramFiles(x86)", Programs),
                ("ProgramW6432", Programs),
            ]
            .into_iter()
            .filter_map(|(key, kind)| {
                let root = std::env::var(key).ok()?.replace('\\', "/");
                let root = root.trim_end_matches('/').to_ascii_lowercase();
                (!root.is_empty()).then_some((root, kind))
            })
            .collect()
        }) {
            if lower
                .strip_prefix(root)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
            {
                return Some(*kind);
            }
        }
    }
    let first = raw[3..]
        .split(['/', '\\'])
        .find(|s| !s.is_empty() && *s != ".")?;
    if first.eq_ignore_ascii_case("Windows") {
        return Some(System);
    }
    [
        "Program Files",
        "Program Files (x86)",
        "Programme",
        "Programme (x86)",
    ]
    .iter()
    .any(|name| first.eq_ignore_ascii_case(name))
    .then_some(Programs)
}

/// Explanation for a path from the built-in table only (no scan tree needed).
pub fn explain_path(path: &Path, de: bool) -> Option<Explanation> {
    if cleanup::safety::protected_path(path) {
        return Some(Explanation {
            verdict: Verdict::Keep,
            what: if de {
                "Geschützter Bereich"
            } else {
                "Protected location"
            }
            .into(),
            how: if de {
                "Von automatischer Bereinigung ausgenommen."
            } else {
                "Excluded from automatic cleanup."
            }
            .into(),
        });
    }
    KNOWN
        .iter()
        .find(|k| matches(k.at, path))
        .map(|k| Explanation {
            verdict: k.verdict,
            what: if de { k.what_de } else { k.what_en }.to_string(),
            how: if de { k.how_de } else { k.how_en }.to_string(),
        })
        .or_else(|| {
            managed_folder(path).map(|kind| Explanation {
                verdict: if kind == ManagedFolder::Programs {
                    Verdict::UseTool
                } else {
                    Verdict::Keep
                },
                what: kind.label(de).to_owned(),
                how: kind.warning(de).to_owned(),
            })
        })
}

/// Explanation for a node of a scan: the built-in table first, then the cleanup rules.
pub fn explain(
    store: &TreeStore,
    id: NodeId,
    rules: &[Rule],
    home: Option<&Path>,
    de: bool,
) -> Option<Explanation> {
    let path = store.full_path(id);
    if let Some(e) = explain_path(&path, de) {
        return Some(e);
    }
    let ri = cleanup::classify(store, id, rules, home)?;
    let rule = &rules[ri];
    Some(Explanation {
        verdict: Verdict::Review,
        what: format!("{}: {}", rule.category.label(de), rule.label(de)),
        how: rule.warning(de).to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_places_are_recognized() {
        let e = explain_path(Path::new("C:/Windows/WinSxS"), false).unwrap();
        assert_eq!(e.verdict, Verdict::UseTool);
        assert!(e.how.contains("StartComponentCleanup"));
        // Case is ignored, whole components only.
        assert!(explain_path(Path::new("c:/windows/winsxs"), true).is_some());
        assert!(explain_path(Path::new("/home/a/MyWinSxS"), true).is_none());
        assert!(explain_path(Path::new("/home/a/.cache/huggingface"), false).is_some());
        assert!(explain_path(Path::new("/home/a/x/.cache/huggingface/hub"), false).is_none());
        assert_eq!(
            explain_path(Path::new("/var/lib/docker"), false)
                .unwrap()
                .verdict,
            Verdict::UseTool
        );
        assert!(explain_path(Path::new("/srv/var/lib/docker"), false).is_none());
        assert_eq!(
            explain_path(Path::new("/hiberfil.sys"), true)
                .unwrap()
                .verdict,
            Verdict::UseTool
        );
    }

    #[test]
    fn managed_roots_and_descendants_only() {
        for p in [r"C:\Windows", "D:/WINDOWS/System32/foo.dll"] {
            assert_eq!(managed_folder(Path::new(p)), Some(ManagedFolder::System));
        }
        for p in [
            r"C:\Programme\App",
            "C:/Program Files (x86)/App",
            r"\\?\C:\PROGRAM FILES\App",
        ] {
            assert_eq!(managed_folder(Path::new(p)), Some(ManagedFolder::Programs));
        }
        for p in [
            "/home/user/Windows",
            "C:/WindowsBackup",
            "C:/Users/me/Programme",
            "C:Windows",
            "/usr-copy",
        ] {
            assert_eq!(managed_folder(Path::new(p)), None);
        }
    }

    #[test]
    fn every_entry_has_both_languages() {
        for k in KNOWN {
            assert!(!k.what_de.is_empty() && !k.what_en.is_empty());
            assert!(!k.how_de.is_empty() && !k.how_en.is_empty());
        }
    }
}
