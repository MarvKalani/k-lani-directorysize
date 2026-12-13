//! Evidence for installer suggestions. Never execute a downloaded file.
use crate::{NodeId, TreeStore};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub enum InstallerReason {
    NewerDownload(String),
    PackageReceipts(String),
    Installed { product: String, version: String },
}

impl InstallerReason {
    pub fn label(&self, de: bool) -> String {
        match (self, de) {
            (Self::PackageReceipts(receipts), true) => format!("Installationsbeleg: {receipts}"),
            (Self::PackageReceipts(receipts), false) => format!("Installation receipt: {receipts}"),
            (Self::NewerDownload(name), true) => format!("Neuere Datei im selben Ordner: {name}"),
            (Self::NewerDownload(name), false) => format!("Newer file in this folder: {name}"),
            (Self::Installed { product, version }, true) => {
                format!("Installiert: {product} {version}")
            }
            (Self::Installed { product, version }, false) => {
                format!("Installed: {product} {version}")
            }
        }
    }
}

pub(super) fn downloads_dir(home: &Path) -> PathBuf {
    #[cfg(windows)]
    if super::user_home().as_deref() == Some(home) {
        if let Some(path) = msi::known_downloads() {
            return path;
        }
    }
    #[cfg(target_os = "linux")]
    if crate::cleanup::user_home().as_deref() == Some(home) {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        if let Ok(text) = std::fs::read_to_string(config.join("user-dirs.dirs")) {
            for line in text.lines() {
                if let Some(value) = line
                    .trim()
                    .strip_prefix("XDG_DOWNLOAD_DIR=\"")
                    .and_then(|v| v.strip_suffix('"'))
                {
                    if value == "$HOME" {
                        return home.to_owned();
                    }
                    if let Some(part) = value.strip_prefix("$HOME/") {
                        return home.join(part);
                    }
                    if Path::new(value).is_absolute() {
                        return PathBuf::from(value);
                    }
                }
            }
        }
    }
    home.join("Downloads")
}

// Compare exactly one dotted numeric version. Keep every other character (including
// architecture, edition, channel and extension) in the group identity.
fn versioned_name(name: &str) -> Option<((&str, &str), Vec<u32>)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    let setup = stem.to_ascii_lowercase();
    match ext.as_str() {
        "msi" | "msix" | "pkg" | "deb" | "rpm" => {}
        "exe" | "dmg"
            if (setup.contains("setup") || setup.contains("installer"))
                && !setup.contains("portable") => {}
        _ => return None,
    }
    let bytes = stem.as_bytes();
    let mut i = 0;
    let mut found = None;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        while i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        let raw = &stem[start..i];
        if !raw.contains('.') {
            continue;
        }
        let prefix = &stem[..start];
        let before = prefix.strip_suffix('v').unwrap_or(prefix);
        if before.is_empty()
            || before.ends_with(char::is_alphanumeric)
            || !before.chars().any(char::is_alphabetic)
            || stem[i..].starts_with(char::is_alphanumeric)
            || found.is_some()
        {
            return None;
        }
        // A pair such as Setup-1.0.exe / Setup-2.0.exe can install unrelated products.
        let product = before
            .to_ascii_lowercase()
            .replace("installer", "")
            .replace("setup", "");
        let has_product = product.split(|c: char| !c.is_alphanumeric()).any(|part| {
            part.chars().any(char::is_alphabetic)
                && !matches!(
                    part,
                    "v" | "version"
                        | "install"
                        | "update"
                        | "package"
                        | "download"
                        | "windows"
                        | "linux"
                        | "macos"
                        | "win"
                        | "x64"
                        | "x86"
                        | "arm64"
                        | "amd64"
                        | "bit"
                )
        });
        if !has_product {
            return None;
        }
        let mut v = raw
            .split('.')
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        while v.last() == Some(&0) {
            v.pop();
        }
        found = Some(((prefix, &name[i..]), v));
    }
    found
}

/// Compare versions only within the same directory and product/edition.
/// This uses filenames alone, never package execution or installed-state queries.
pub fn superseded(paths: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let mut newest = HashMap::new();
    let mut versions = Vec::new();
    for p in paths {
        let Some((group, v)) = p
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(versioned_name)
        else {
            continue;
        };
        let key = (p.parent(), group);
        let best = newest.entry(key).or_insert((p, v.clone()));
        if v >= best.1 {
            *best = (p, v.clone());
        }
        versions.push((p, key, v));
    }
    versions
        .into_iter()
        .filter_map(|(p, key, v)| {
            let (replacement, best) = newest.get(&key)?;
            (best > &v).then(|| (p.clone(), (*replacement).clone()))
        })
        .collect()
}

/// The scan tree is only needed to collect names and paths. Package tools can run off the UI thread.
#[derive(Default)]
pub struct DownloadCandidates(Vec<(NodeId, PathBuf)>);

impl DownloadCandidates {
    pub fn collect(store: &TreeStore, rules: &[super::Rule], home: Option<&Path>) -> Self {
        if !rules
            .iter()
            .any(|r| matches!(r.matcher, super::Matcher::DownloadInstallers))
        {
            return Self::default();
        }
        let Some(home) = home else {
            return Self::default();
        };
        let path = downloads_dir(home);
        if path == home {
            return Self::default();
        }
        let Some(dir) = store.find_node_by_path(&path) else {
            return Self::default();
        };
        if !store
            .get(dir)
            .is_some_and(|n| n.is_dir() && !n.is_symlink())
        {
            return Self::default();
        }
        let mut files = Vec::new();
        for id in store.children(dir) {
            let Some(n) = store.get(id) else { continue };
            if n.is_dir() || n.is_symlink() || n.is_deleted() || n.logical_size == 0 {
                continue;
            }
            let name = store.name_lossy(id).into_owned();
            if let Some((_, ext)) = name.rsplit_once('.') {
                if ["msi", "msix", "pkg", "deb", "rpm", "exe", "dmg"]
                    .contains(&ext.to_ascii_lowercase().as_str())
                {
                    files.push((id, store.full_path(id)));
                }
            }
        }
        Self(files)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn inspect(self) -> HashMap<NodeId, InstallerReason> {
        let files: Vec<_> = self
            .0
            .iter()
            .filter_map(|(id, path)| Some((*id, path, path.file_name()?.to_str()?)))
            .collect();
        let mut newest = HashMap::new();
        for &(_, _, name) in &files {
            if let Some((group, version)) = versioned_name(name) {
                let best = newest
                    .entry(group)
                    .or_insert_with(|| (version.clone(), name));
                if version > best.0 {
                    *best = (version, name);
                }
            }
        }
        let mut reasons = HashMap::new();
        for &(id, path, name) in &files {
            if let Some((group, version)) = versioned_name(name) {
                let (best, replacement) = &newest[&group];
                if best > &version {
                    reasons.insert(
                        id,
                        InstallerReason::NewerDownload((*replacement).to_owned()),
                    );
                    continue;
                }
            }
            if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
                continue;
            }
            if let Some(reason) = installed(path) {
                reasons.insert(id, reason);
            }
        }
        reasons
    }
}

#[cfg(target_os = "linux")]
fn installed(path: &Path) -> Option<InstallerReason> {
    use std::process::Command;
    if path.extension()?.eq_ignore_ascii_case("rpm") {
        return installed_rpm(path);
    }
    if !path.extension()?.eq_ignore_ascii_case("deb") {
        return None;
    }
    let meta = Command::new("/usr/bin/dpkg-deb")
        .args([
            "--showformat=${Package}\\t${Architecture}\\t${Version}",
            "--show",
            "--",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !meta.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&meta.stdout).ok()?;
    let mut cols = text.split('\t');
    let (package, arch, version) = (cols.next()?, cols.next()?, cols.next()?);
    if cols.next().is_some()
        || !package.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !package
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-".contains(&b))
        || arch.is_empty()
        || !arch.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let product = format!("{package}:{arch}");
    let query = Command::new("/usr/bin/dpkg-query")
        .args([
            "-W",
            "-f=${db:Status-Status}\\t${Architecture}\\t${Version}",
            "--",
            &product,
        ])
        .output()
        .ok()?;
    if !query.status.success() {
        return None;
    }
    let mut fields = std::str::from_utf8(&query.stdout).ok()?.split('\t');
    if fields.next()? != "installed" || fields.next()? != arch {
        return None;
    }
    let actual = fields.next()?;
    if actual != version
        && !Command::new("/usr/bin/dpkg")
            .args(["--compare-versions", actual, "gt", version])
            .output()
            .ok()?
            .status
            .success()
    {
        return None;
    }
    Some(InstallerReason::Installed {
        product,
        version: actual.to_owned(),
    })
}

#[cfg(target_os = "linux")]
fn installed_rpm(path: &Path) -> Option<InstallerReason> {
    use std::process::Command;
    // Query only. Include epoch, release and architecture; several versions can coexist.
    let format = "%{NAME}\t%{ARCH}\t%{EPOCHNUM}:%{VERSION}-%{RELEASE}\n";
    let query = |mode: &str, arg: &std::ffi::OsStr| {
        let out = Command::new("/usr/bin/rpm")
            .args([mode, "--queryformat", format, "--"])
            .arg(arg)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).ok())
            .flatten()
    };
    let metadata = query("-qp", path.as_os_str())?;
    rpm_registration(&metadata, |name| query("-q", std::ffi::OsStr::new(name)))
}

#[cfg(target_os = "linux")]
fn rpm_registration(
    metadata: &str,
    installed: impl FnOnce(&str) -> Option<String>,
) -> Option<InstallerReason> {
    let line = metadata.trim_end();
    let mut fields = line.split('\t');
    let (name, arch, version) = (fields.next()?, fields.next()?, fields.next()?);
    if fields.next().is_some()
        || !name.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
    {
        return None;
    }
    installed(name)?
        .lines()
        .any(|entry| entry == line)
        .then(|| InstallerReason::Installed {
            product: format!("{name}.{arch}"),
            version: version.to_string(),
        })
}

#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
mod pkg;
#[cfg(target_os = "macos")]
use pkg::installed;

#[cfg(windows)]
mod msi;
#[cfg(windows)]
use msi::installed;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn installed(_: &Path) -> Option<InstallerReason> {
    None
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn rpm_requires_registered_epoch_version_release_and_architecture() {
        let header = "photo-edit\tx86_64\t1:2.9-3\n";
        assert!(rpm_registration(header, |n| {
            assert_eq!(n, "photo-edit");
            Some(format!("photo-edit\tx86_64\t1:2.8-1\n{header}"))
        })
        .is_some());
        for other in [
            "photo-edit\taarch64\t1:2.9-3",
            "photo-edit\tx86_64\t0:2.9-3",
            "photo-edit\tx86_64\t1:2.9-2",
        ] {
            assert!(rpm_registration(header, |_| Some(other.into())).is_none());
        }
    }
}
