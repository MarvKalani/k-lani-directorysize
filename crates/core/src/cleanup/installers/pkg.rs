//! Inspect flat macOS installer archives in memory. All embedded components must
//! have matching installed receipts, including optional components.
use super::InstallerReason;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn read_output(cmd: &mut Command, limit: usize, input: Option<&[u8]>) -> Option<String> {
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut buf = Vec::new();
    let ok = input.is_none_or(|xml| {
        child
            .stdin
            .take()
            .is_some_and(|mut pipe| pipe.write_all(xml).is_ok())
    }) && child
        .stdout
        .take()?
        .take(limit as u64 + 1)
        .read_to_end(&mut buf)
        .is_ok()
        && buf.len() <= limit;
    if !ok {
        let _ = child.kill();
    }
    (child.wait().ok()?.success() && ok)
        .then(|| String::from_utf8(buf).ok())
        .flatten()
}

fn package_identity(xml: &str) -> Option<(String, String)> {
    if xml.contains("<!DOCTYPE") {
        return None;
    }
    let identity = read_output(
        Command::new("/usr/bin/xmllint").args([
            "--nonet",
            "--xpath",
            "concat(/pkg-info/@identifier, ' ', /pkg-info/@version)",
            "-",
        ]),
        2048,
        Some(xml.as_bytes()),
    )?;
    let (id, version) = identity.trim().split_once(' ')?;
    if !id.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        || version.is_empty()
        || version.contains(char::is_whitespace)
    {
        return None;
    }
    Some((id.into(), version.into()))
}

#[cfg(target_os = "macos")]
pub(super) fn installed(path: &Path) -> Option<InstallerReason> {
    if !path.extension()?.eq_ignore_ascii_case("pkg") {
        return None;
    }
    inspect_archive(path, |id| {
        read_output(
            Command::new("/usr/sbin/pkgutil")
                .arg("--pkg-info")
                .arg(id)
                .env("LC_ALL", "C"),
            8192,
            None,
        )
    })
}

fn inspect_archive(
    path: &Path,
    receipt_for: impl Fn(&str) -> Option<String>,
) -> Option<InstallerReason> {
    let list = read_output(
        Command::new("/usr/bin/tar").arg("-tf").arg(path),
        512 * 1024,
        None,
    )?;
    let mut receipts = Vec::new();
    for member in list.lines() {
        let name = member.strip_prefix("./").unwrap_or(member);
        if name != "PackageInfo" && !name.ends_with(".pkg/PackageInfo") {
            continue;
        }
        // bsdtar interprets patterns in member names; accept literal relative paths only.
        if name
            .split('/')
            .any(|p| p.is_empty() || p == ".." || p == "." || p.starts_with('-'))
            || name.contains(['*', '?', '[', '\\'])
        {
            return None;
        }
        let xml = read_output(
            Command::new("/usr/bin/tar")
                .arg("-xOf")
                .arg(path)
                .arg("--")
                .arg(member),
            1024 * 1024,
            None,
        )?;
        let (id, version) = package_identity(&xml)?;
        let receipt = receipt_for(&id)?;
        if !receipt
            .lines()
            .any(|l| l.strip_prefix("package-id: ") == Some(id.as_str()))
            || !receipt
                .lines()
                .any(|l| l.strip_prefix("version: ") == Some(version.as_str()))
        {
            return None;
        }
        receipts.push((id, version));
    }
    if receipts.is_empty() {
        return None;
    }
    if let Some(distribution) = list
        .lines()
        .find(|m| m.trim_start_matches("./") == "Distribution")
    {
        let xml = read_output(
            Command::new("/usr/bin/tar")
                .arg("-xOf")
                .arg(path)
                .arg("--")
                .arg(distribution),
            1024 * 1024,
            None,
        )?;
        if xml.contains("<!DOCTYPE") {
            return None;
        }
        // Account for external or optional components too: an unverified reference
        // prevents this distribution from being suggested on partial receipt evidence.
        let ids = receipts
            .iter()
            .map(|(id, _)| format!("@id='{id}'"))
            .collect::<Vec<_>>()
            .join(" or ");
        let query=format!("boolean(/installer-gui-script/pkg-ref) and not(//pkg-ref[not({ids})]) and not(//pkg-ref[normalize-space(text()) != '' and not(starts-with(normalize-space(text()), '#'))])");
        let matches = read_output(
            Command::new("/usr/bin/xmllint").args(["--nonet", "--xpath", &query, "-"]),
            16,
            Some(xml.as_bytes()),
        )?;
        if matches.trim() != "true" {
            return None;
        }
    }
    Some(InstallerReason::PackageReceipts(
        receipts
            .into_iter()
            .map(|(id, v)| format!("{id} {v}"))
            .collect::<Vec<_>>()
            .join(", "),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_referenced_component_needs_a_matching_receipt() {
        if !Path::new("/usr/bin/xmllint").exists() {
            return;
        }
        let d = std::env::temp_dir().join(format!("dirsize-pkg-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Base.pkg")).unwrap();
        std::fs::write(
            d.join("Base.pkg/PackageInfo"),
            b"<pkg-info identifier='org.test.base' version='2.1'/>",
        )
        .unwrap();
        let package = d.join("demo.pkg");
        let archive = |refs: &str| {
            std::fs::write(
                d.join("Distribution"),
                format!("<installer-gui-script>{refs}</installer-gui-script>"),
            )
            .unwrap();
            assert!(Command::new("/usr/bin/tar")
                .arg("-cf")
                .arg(&package)
                .arg("-C")
                .arg(&d)
                .args(["Distribution", "Base.pkg"])
                .status()
                .unwrap()
                .success());
        };
        let matching = |_: &str| Some("package-id: org.test.base\nversion: 2.1\n".into());
        archive("<pkg-ref id='org.test.base'>#Base.pkg</pkg-ref>");
        assert!(inspect_archive(&package, matching).is_some());
        assert!(inspect_archive(&package, |_| None).is_none());
        assert!(inspect_archive(&package, |_| Some(
            "package-id: org.test.base\nversion: 2.0\n".into()
        ))
        .is_none());
        archive("<pkg-ref id='org.test.base'>#Base.pkg</pkg-ref><pkg-ref id='org.test.extra'/>");
        assert!(inspect_archive(&package, matching).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
