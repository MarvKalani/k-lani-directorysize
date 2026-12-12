//! Update check against the npm registry: version comparison, validation of the registry
//! answer, SHA-512 check of the download, reading the package tarball and swapping the
//! program files next to the running executable.
//!
//! Everything here is free of network and process calls so it can be tested; downloading
//! and restarting live in the GUI (`updater.rs`).
//!
//! Trust model: the version, the tarball address and its SHA-512 come from
//! `registry.npmjs.org` over HTTPS, the download is checked against that SHA-512. npm
//! versions can never be overwritten once published. The registry's own signature and the
//! provenance attestation are *not* verified here.

use crate::json::{self, Json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const REGISTRY: &str = "https://registry.npmjs.org/";
pub const NPM_META_PACKAGE: &str = "@k-lani/k-dirsize";
pub const RELEASES_PAGE: &str =
    "https://github.com/MarvKalani/k-lani-directorysize/releases/latest";

/// Platform package that carries this build's binaries, e.g. `@k-lani/k-dirsize-win32-x64`.
pub fn platform_package() -> Option<&'static str> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some("@k-lani/k-dirsize-win32-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("@k-lani/k-dirsize-linux-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("@k-lani/k-dirsize-linux-arm64")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("@k-lani/k-dirsize-darwin-arm64")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("@k-lani/k-dirsize-darwin-x64")
    } else {
        None
    }
}

/// `https://registry.npmjs.org/@k-lani/k-dirsize-linux-x64/latest`
pub fn latest_url(package: &str) -> String {
    format!("{REGISTRY}{package}/latest")
}

/// `0.1.2612091` → `[0, 1, 2612091]`; anything that is not dot-separated digits is rejected.
pub fn parse_version(s: &str) -> Option<Vec<u64>> {
    let s = s.trim().trim_start_matches('v');
    if s.is_empty() {
        return None;
    }
    s.split('.')
        .map(|p| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                p.parse().ok()
            }
        })
        .collect()
}

/// Is `candidate` strictly newer than `current`? Unparsable versions never count as newer.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(mut a), Some(mut b)) => {
            let n = a.len().max(b.len());
            a.resize(n, 0);
            b.resize(n, 0);
            a > b
        }
        _ => false,
    }
}

/// A newer release found on npm, already validated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NpmRelease {
    pub package: String,
    pub version: String,
    pub tarball: String,
    pub sha512: [u8; 64],
}

/// Reads the registry answer for `<package>/latest` and accepts it only if it names the
/// expected package, a well-formed version, a tarball on the registry itself and a SHA-512.
pub fn parse_npm_latest(body: &str, package: &str) -> Result<NpmRelease, String> {
    let doc = json::parse(body)?;
    let field = |v: &Json, k: &str| -> Result<String, String> {
        v.get(k)
            .and_then(Json::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("npm: field '{k}' missing"))
    };
    let name = field(&doc, "name")?;
    if name != package {
        return Err(format!("npm: unexpected package '{name}'"));
    }
    let version = field(&doc, "version")?;
    if parse_version(&version).is_none() {
        return Err(format!("npm: invalid version '{version}'"));
    }
    let dist = doc.get("dist").ok_or("npm: field 'dist' missing")?;
    let tarball = field(dist, "tarball")?;
    let short = package.rsplit('/').next().unwrap_or(package);
    let expected = format!("{REGISTRY}{package}/-/{short}-{version}.tgz");
    if tarball != expected {
        return Err(format!("npm: unexpected tarball address '{tarball}'"));
    }
    let integrity = field(dist, "integrity")?;
    let b64 = integrity
        .strip_prefix("sha512-")
        .ok_or("npm: no SHA-512 integrity")?;
    let raw = base64_decode(b64).ok_or("npm: invalid integrity")?;
    let sha512: [u8; 64] = raw
        .try_into()
        .map_err(|_| "npm: invalid integrity length")?;
    Ok(NpmRelease {
        package: name,
        version,
        tarball,
        sha512,
    })
}

/// Standard base64 (with or without padding).
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let s = s.trim().trim_end_matches('=').as_bytes();
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        let mut acc = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            acc |= val(c)? << (18 - 6 * i);
        }
        let bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

// ---------------------------------------------------------------- SHA-512 (FIPS 180-4)

const K512: [u64; 80] = [
    0x428a2f98d728ae22,
    0x7137449123ef65cd,
    0xb5c0fbcfec4d3b2f,
    0xe9b5dba58189dbbc,
    0x3956c25bf348b538,
    0x59f111f1b605d019,
    0x923f82a4af194f9b,
    0xab1c5ed5da6d8118,
    0xd807aa98a3030242,
    0x12835b0145706fbe,
    0x243185be4ee4b28c,
    0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f,
    0x80deb1fe3b1696b1,
    0x9bdc06a725c71235,
    0xc19bf174cf692694,
    0xe49b69c19ef14ad2,
    0xefbe4786384f25e3,
    0x0fc19dc68b8cd5b5,
    0x240ca1cc77ac9c65,
    0x2de92c6f592b0275,
    0x4a7484aa6ea6e483,
    0x5cb0a9dcbd41fbd4,
    0x76f988da831153b5,
    0x983e5152ee66dfab,
    0xa831c66d2db43210,
    0xb00327c898fb213f,
    0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2,
    0xd5a79147930aa725,
    0x06ca6351e003826f,
    0x142929670a0e6e70,
    0x27b70a8546d22ffc,
    0x2e1b21385c26c926,
    0x4d2c6dfc5ac42aed,
    0x53380d139d95b3df,
    0x650a73548baf63de,
    0x766a0abb3c77b2a8,
    0x81c2c92e47edaee6,
    0x92722c851482353b,
    0xa2bfe8a14cf10364,
    0xa81a664bbc423001,
    0xc24b8b70d0f89791,
    0xc76c51a30654be30,
    0xd192e819d6ef5218,
    0xd69906245565a910,
    0xf40e35855771202a,
    0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8,
    0x1e376c085141ab53,
    0x2748774cdf8eeb99,
    0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63,
    0x4ed8aa4ae3418acb,
    0x5b9cca4f7763e373,
    0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc,
    0x78a5636f43172f60,
    0x84c87814a1f0ab72,
    0x8cc702081a6439ec,
    0x90befffa23631e28,
    0xa4506cebde82bde9,
    0xbef9a3f7b2c67915,
    0xc67178f2e372532b,
    0xca273eceea26619c,
    0xd186b8c721c0c207,
    0xeada7dd6cde0eb1e,
    0xf57d4f7fee6ed178,
    0x06f067aa72176fba,
    0x0a637dc5a2c898a6,
    0x113f9804bef90dae,
    0x1b710b35131c471b,
    0x28db77f523047d84,
    0x32caab7b40c72493,
    0x3c9ebe0a15c9bebc,
    0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6,
    0x597f299cfc657e2a,
    0x5fcb6fab3ad6faec,
    0x6c44198c4a475817,
];

/// SHA-512 of `data`.
pub fn sha512(data: &[u8]) -> [u8; 64] {
    sha512_reader(data).expect("reading a byte slice cannot fail")
}

/// Hash large files without buffering their contents. A reader can also report
/// progress or cancel by returning a read error.
pub fn sha512_reader(mut input: impl std::io::Read) -> std::io::Result<[u8; 64]> {
    let mut hash = Sha512::default();
    let mut data = [0u8; 8192];
    loop {
        let n = input.read(&mut data)?;
        if n == 0 {
            return Ok(hash.finish());
        }
        hash.update(&data[..n]);
    }
}

/// Incremental SHA-512 so a byte comparison can also record the exact content
/// it verified without reopening the file or making a second pass.
pub struct Sha512 {
    h: [u64; 8],
    length: u128,
    buf: [u8; 128],
    used: usize,
}
impl Default for Sha512 {
    fn default() -> Self {
        Self {
            h: [
                0x6a09e667f3bcc908,
                0xbb67ae8584caa73b,
                0x3c6ef372fe94f82b,
                0xa54ff53a5f1d36f1,
                0x510e527fade682d1,
                0x9b05688c2b3e6c1f,
                0x1f83d9abfb41bd6b,
                0x5be0cd19137e2179,
            ],
            length: 0,
            buf: [0; 128],
            used: 0,
        }
    }
}
impl Sha512 {
    pub fn update(&mut self, mut bytes: &[u8]) {
        self.length += bytes.len() as u128;
        if self.used > 0 {
            let n = (128 - self.used).min(bytes.len());
            self.buf[self.used..self.used + n].copy_from_slice(&bytes[..n]);
            self.used += n;
            if self.used < 128 {
                return;
            }
            compress(&mut self.h, &self.buf);
            bytes = &bytes[n..];
        }
        let (blocks, tail) = bytes.as_chunks::<128>();
        for block in blocks {
            compress(&mut self.h, block);
        }
        self.buf[..tail.len()].copy_from_slice(tail);
        self.used = tail.len();
    }
    pub fn finish(self) -> [u8; 64] {
        let Self {
            mut h,
            mut buf,
            used,
            length,
        } = self;
        buf[used..].fill(0);
        buf[used] = 0x80;
        if used >= 112 {
            compress(&mut h, &buf);
            buf.fill(0);
        }
        buf[112..].copy_from_slice(&(length * 8).to_be_bytes());
        compress(&mut h, &buf);
        let mut out = [0u8; 64];
        for (i, v) in h.iter().enumerate() {
            out[i * 8..i * 8 + 8].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

fn compress(h: &mut [u64; 8], block: &[u8; 128]) {
    let mut w = [0u64; 80];
    for (i, word) in w.iter_mut().take(16).enumerate() {
        *word = u64::from_be_bytes(block[i * 8..i * 8 + 8].try_into().unwrap());
    }
    for i in 16..80 {
        let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
        let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for i in 0..80 {
        let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
        let ch = (e & f) ^ (!e & g);
        let t1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K512[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
        *x = x.wrapping_add(y);
    }
}

// ---------------------------------------------------------------- package contents

/// File names inside the npm package (`package/...`) and where they go next to the program.
pub fn package_files() -> Vec<(&'static str, &'static str)> {
    if cfg!(windows) {
        vec![
            ("package/bin/k-dirsize-gui.exe", "k-dirsize-gui.exe"),
            ("package/bin/k-dirsize.exe", "k-dirsize.exe"),
            (
                "package/THIRD-PARTY-LICENSES.txt",
                "THIRD-PARTY-LICENSES.txt",
            ),
            ("package/RUST-STD-COPYRIGHT.html", "RUST-STD-COPYRIGHT.html"),
        ]
    } else {
        vec![
            ("package/bin/k-dirsize-gui", "k-dirsize-gui"),
            ("package/bin/k-dirsize", "k-dirsize"),
            (
                "package/THIRD-PARTY-LICENSES.txt",
                "THIRD-PARTY-LICENSES.txt",
            ),
            ("package/RUST-STD-COPYRIGHT.html", "RUST-STD-COPYRIGHT.html"),
        ]
    }
}

/// Reads the regular files named in `wanted` from an (uncompressed) tar archive. Nothing else
/// is taken from the archive, so no path in it decides where anything is written.
pub fn tar_extract(tar: &[u8], wanted: &[&str]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 512 <= tar.len() {
        let hdr = &tar[pos..pos + 512];
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let cstr = |b: &[u8]| {
            let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            String::from_utf8_lossy(&b[..end]).into_owned()
        };
        let mut name = cstr(&hdr[0..100]);
        if &hdr[257..262] == b"ustar" {
            let prefix = cstr(&hdr[345..500]);
            if !prefix.is_empty() {
                name = format!("{prefix}/{name}");
            }
        }
        let size_field = cstr(&hdr[124..136]);
        let size = u64::from_str_radix(size_field.trim().trim_matches(' '), 8)
            .map_err(|_| "tar: invalid size")? as usize;
        let typeflag = hdr[156];
        let data_start = pos + 512;
        let data_end = data_start
            .checked_add(size)
            .filter(|&e| e <= tar.len())
            .ok_or("tar: truncated")?;
        if (typeflag == b'0' || typeflag == 0) && wanted.contains(&name.as_str()) {
            if out.iter().any(|(n, _): &(String, Vec<u8>)| *n == name) {
                return Err(format!("tar: duplicate entry {name}"));
            }
            out.push((name, tar[data_start..data_end].to_vec()));
        }
        pos = data_start + size.div_ceil(512) * 512;
    }
    Ok(out)
}

// ---------------------------------------------------------------- install kind

/// How this copy of the program was installed, which decides what an update may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallKind {
    /// Microsoft Store / Mac App Store: the store updates it; no check at all.
    Store,
    /// Installed by npm: show the npm command.
    Npm,
    /// Installed by winget: show the winget command.
    Winget,
    /// macOS app bundle: the notarized `.app` is not in the npm package, point to the download.
    MacApp,
    /// Folder that the user cannot write to: point to the download.
    ReadOnly,
    /// Unpacked zip/tarball in a writable folder: update with one click.
    Portable,
}

impl InstallKind {
    /// Pure detection. `exe` is `current_exe()`, `dir_writable` whether its folder accepts
    /// new files.
    pub fn detect(exe: &Path, is_store: bool, dir_writable: bool) -> Self {
        if is_store {
            return Self::Store;
        }
        let p = exe.to_string_lossy().replace('\\', "/").to_lowercase();
        if p.contains("/node_modules/") {
            Self::Npm
        } else if p.contains("/winget/packages/") || p.contains("/winget/links/") {
            Self::Winget
        } else if cfg!(target_os = "macos") || p.contains(".app/contents/macos/") {
            Self::MacApp
        } else if !dir_writable {
            Self::ReadOnly
        } else {
            Self::Portable
        }
    }

    pub fn can_self_update(self) -> bool {
        self == Self::Portable
    }

    pub fn checks_for_updates(self) -> bool {
        self != Self::Store
    }
}

/// Can new files be created in `dir`? Probes with a temporary file.
pub fn dir_writable(dir: &Path) -> bool {
    crate::temp_dir::TempDir::new_in(dir).is_ok()
}

// ---------------------------------------------------------------- swapping files

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Puts `files` (name, content) into `dir`. Existing files are first renamed to `<name>.old`
/// (Windows allows renaming a running program, not overwriting it), then the new versions,
/// staged in a private directory, are renamed into place. If any step fails, everything is put back.
pub fn swap_in(dir: &Path, files: &[(String, Vec<u8>)]) -> io::Result<()> {
    let staging = crate::temp_dir::TempDir::new_in(dir)?;
    for (name, data) in files {
        if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name))
            || name.contains(['/', '\\'])
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let target = dir.join(name);
        if fs::symlink_metadata(&target).is_ok_and(|m| !m.is_file()) {
            return Err(io::Error::other(
                "Refusing to replace non-file update target",
            ));
        }
        write_file(&staging.path().join(name), data, is_program(name))?;
    }
    // 2. Move old files aside and the new ones in; undo on the first failure.
    let mut done = Vec::new();
    let mut failure = None;
    for (name, _) in files {
        let target = dir.join(name);
        let new = staging.path().join(name);
        let old = with_suffix(&target, ".old");
        let moved_old = if target.exists() {
            if let Err(e) = retry(|| crate::delete::rename_planned(&target, &old)) {
                failure = Some(e);
                break;
            }
            Some(old)
        } else {
            None
        };
        if let Err(e) = retry(|| crate::delete::rename_planned(&new, &target)) {
            if let Some(o) = &moved_old {
                let _ = crate::delete::rename_planned(o, &target);
            }
            failure = Some(e);
            break;
        }
        let installed = crate::snapshot::stamp(&target).ok();
        done.push((target, moved_old, installed));
    }
    if let Some(e) = failure {
        for (target, old, installed) in done.into_iter().rev() {
            if installed.is_some() && crate::snapshot::stamp(&target).ok() == installed {
                let _ = fs::remove_file(&target);
            }
            if let Some(o) = old {
                let _ = crate::delete::rename_planned(&o, &target);
            }
        }
        return Err(e);
    }
    // Only completed swaps own a backup. A failed rollback must never be
    // mistaken for a disposable leftover at the next launch.
    for (_, old, _) in done {
        if let Some(old) = old {
            if let Ok(stamp) = crate::snapshot::stamp(&old) {
                let marker = with_suffix(&old, ".k-dirsize");
                if let Ok(mut f) = fs::File::create_new(marker) {
                    use std::io::Write;
                    let _ = f.write_all(stamp.undo_key().as_bytes());
                }
            }
        }
    }
    Ok(())
}

pub fn cleanup_leftovers(dir: &Path) {
    for (_, name) in package_files() {
        let target = dir.join(name);
        let old = with_suffix(&target, ".old");
        let marker = with_suffix(&old, ".k-dirsize");
        if !fs::symlink_metadata(&target).is_ok_and(|m| m.is_file())
            || !fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file() && m.len() < 256)
        {
            continue;
        }
        if let (Ok(stamp), Ok(expected)) =
            (crate::snapshot::stamp(&old), fs::read_to_string(&marker))
        {
            if !stamp.dir
                && !stamp.link
                && stamp.undo_key() == expected
                && fs::remove_file(&old).is_ok()
            {
                let _ = fs::remove_file(marker);
            }
        }
    }
}

/// The two programs (with or without `.exe`); everything else is a plain data file.
fn is_program(name: &str) -> bool {
    let stem = name.strip_suffix(".exe").unwrap_or(name);
    stem == "k-dirsize" || stem == "k-dirsize-gui"
}

fn write_file(path: &Path, data: &[u8], program: bool) -> io::Result<()> {
    use std::io::Write;
    let mut f = fs::File::create_new(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if program { 0o755 } else { 0o644 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = program;
    Ok(())
}

/// A freshly written program may be locked for a moment by a virus scanner (Windows).
fn retry(mut f: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut last = None;
    for attempt in 0..5 {
        match f() {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(150 * (attempt + 1)));
            }
        }
    }
    Err(last.unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn sha512_matches_known_vectors() {
        assert_eq!(
            hex(&sha512(b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(
            hex(&sha512(b"")),
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce\
             47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e"
        );
        // Two blocks of padding.
        let long = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        assert_eq!(
            hex(&sha512(long)),
            "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018\
             501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909"
        );
    }

    #[test]
    fn base64_round_trip() {
        assert_eq!(base64_decode("TWFu").unwrap(), b"Man");
        assert_eq!(base64_decode("TWE=").unwrap(), b"Ma");
        assert_eq!(base64_decode("TQ==").unwrap(), b"M");
        assert!(base64_decode("T").is_none());
        assert!(base64_decode("T$==").is_none());
    }

    #[test]
    fn versions_compare_numerically_and_never_downgrade() {
        assert!(is_newer("0.1.2612091", "0.1.2612086"));
        assert!(is_newer("0.2.0", "0.1.9999999"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.2612086", "0.1.2612086"));
        assert!(!is_newer("0.1.2612085", "0.1.2612086"));
        assert!(!is_newer("0.1.x", "0.1.0"));
        assert!(!is_newer("", "0.1.0"));
        assert!(!is_newer("0.1.-1", "0.1.0"));
    }

    fn latest_json(name: &str, version: &str, tarball: &str, integrity: &str) -> String {
        format!(
            r#"{{"name":"{name}","version":"{version}","maintainers":[{{"name":"x"}}],"dist":{{"tarball":"{tarball}","integrity":"{integrity}","shasum":"00"}}}}"#
        )
    }

    #[test]
    fn registry_answer_is_validated() {
        let pkg = "@k-lani/k-dirsize-win32-x64";
        let integ = format!("sha512-{}", "A".repeat(86) + "==");
        let good_tar =
            "https://registry.npmjs.org/@k-lani/k-dirsize-win32-x64/-/k-dirsize-win32-x64-0.1.2612091.tgz";
        let r = parse_npm_latest(&latest_json(pkg, "0.1.2612091", good_tar, &integ), pkg).unwrap();
        assert_eq!(r.version, "0.1.2612091");
        assert_eq!(r.sha512, [0u8; 64]);

        // Wrong package, foreign host, other file, weak hash, bad version.
        assert!(parse_npm_latest(
            &latest_json("@evil/x", "0.1.2612091", good_tar, &integ),
            pkg
        )
        .is_err());
        let foreign = good_tar.replace("registry.npmjs.org", "evil.example");
        assert!(parse_npm_latest(&latest_json(pkg, "0.1.2612091", &foreign, &integ), pkg).is_err());
        let other = good_tar.replace("2612091.tgz", "2612090.tgz");
        assert!(parse_npm_latest(&latest_json(pkg, "0.1.2612091", &other, &integ), pkg).is_err());
        assert!(
            parse_npm_latest(&latest_json(pkg, "0.1.2612091", good_tar, "sha1-AAAA"), pkg).is_err()
        );
        assert!(parse_npm_latest(
            &latest_json(pkg, "0.1.2612091", good_tar, "sha512-AAAA"),
            pkg
        )
        .is_err());
        let bad_ver = good_tar.replace("0.1.2612091", "../x");
        assert!(parse_npm_latest(&latest_json(pkg, "../x", &bad_ver, &integ), pkg).is_err());
    }

    fn tar_entry(name: &str, data: &[u8], typeflag: u8) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..107].copy_from_slice(b"0000644");
        let size = format!("{:011o}", data.len());
        h[124..135].copy_from_slice(size.as_bytes());
        h[156] = typeflag;
        h[257..262].copy_from_slice(b"ustar");
        let mut out = h;
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
        out
    }

    #[test]
    fn tar_reads_only_wanted_regular_files() {
        let mut tar = Vec::new();
        tar.extend(tar_entry("package/bin/k-dirsize", b"cli", b'0'));
        tar.extend(tar_entry("package/../../evil", b"x", b'0'));
        tar.extend(tar_entry("package/bin/k-dirsize-gui", b"gui-binary", b'0'));
        tar.extend(tar_entry("package/link", b"", b'2'));
        tar.extend(vec![0u8; 1024]);
        let got = tar_extract(
            &tar,
            &[
                "package/bin/k-dirsize-gui",
                "package/bin/k-dirsize",
                "package/link",
            ],
        )
        .unwrap();
        assert_eq!(
            got,
            vec![
                ("package/bin/k-dirsize".to_string(), b"cli".to_vec()),
                (
                    "package/bin/k-dirsize-gui".to_string(),
                    b"gui-binary".to_vec()
                ),
            ]
        );
        // Archive cut off inside the first file.
        assert!(tar_extract(&tar[..514], &["package/bin/k-dirsize"]).is_err());
    }

    #[test]
    fn install_kind_detection() {
        use InstallKind::*;
        let d = |p: &str, store: bool, w: bool| InstallKind::detect(Path::new(p), store, w);
        assert_eq!(
            d("C:\\Tools\\k-dirsize\\k-dirsize-gui.exe", true, true),
            Store
        );
        assert_eq!(
            d("C:\\Users\\me\\AppData\\Roaming\\npm\\node_modules\\@k-lani\\k-dirsize-win32-x64\\bin\\k-dirsize-gui.exe", false, true),
            Npm
        );
        assert_eq!(
            d(
                "/usr/lib/node_modules/@k-lani/k-dirsize-linux-x64/bin/k-dirsize-gui",
                false,
                true
            ),
            Npm
        );
        assert_eq!(
            d("C:\\Users\\me\\AppData\\Local\\Microsoft\\WinGet\\Packages\\KLANI.DirectorySize_x\\k-dirsize-v1-windows-x64\\k-dirsize-gui.exe", false, true),
            Winget
        );
        assert_eq!(
            d(
                "/Applications/K-LANI DirectorySize.app/Contents/MacOS/k-dirsize-gui",
                false,
                true
            ),
            MacApp
        );
        if !cfg!(target_os = "macos") {
            assert_eq!(
                d(
                    "C:\\Program Files\\k-dirsize\\k-dirsize-gui.exe",
                    false,
                    false
                ),
                ReadOnly
            );
            assert_eq!(d("/home/me/tools/k-dirsize-gui", false, true), Portable);
        }
        assert!(Portable.can_self_update() && !Npm.can_self_update());
        assert!(!Store.checks_for_updates() && Npm.checks_for_updates());
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("k-dirsize-upd-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn swap_replaces_files_and_keeps_old_ones_aside() {
        let d = temp_dir("swap");
        let gui = package_files()[0].1;
        let gui_old = format!("{gui}.old");
        let gui_new = format!("{gui}.new");
        fs::write(d.join(gui), b"old gui").unwrap();
        let files = vec![
            (gui.to_string(), b"new gui".to_vec()),
            ("THIRD-PARTY-LICENSES.txt".to_string(), b"licenses".to_vec()),
        ];
        swap_in(&d, &files).unwrap();
        assert_eq!(fs::read(d.join(gui)).unwrap(), b"new gui");
        assert_eq!(fs::read(d.join(&gui_old)).unwrap(), b"old gui");
        assert_eq!(
            fs::read(d.join("THIRD-PARTY-LICENSES.txt")).unwrap(),
            b"licenses"
        );
        assert!(!d.join(&gui_new).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(d.join(gui)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        cleanup_leftovers(&d);
        assert!(!d.join(&gui_old).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn unrelated_update_names_are_never_removed() {
        let d = crate::temp_dir::TempDir::new().unwrap();
        let name = package_files()[0].1;
        let old = d.path().join(format!("{name}.old"));
        let new = d.path().join(format!("{name}.new"));
        fs::write(d.path().join(name), "original").unwrap();
        fs::write(&old, "personal backup").unwrap();
        fs::write(&new, "unrelated").unwrap();
        cleanup_leftovers(d.path());
        assert!(swap_in(d.path(), &[(name.into(), vec![1])]).is_err());
        assert_eq!(fs::read(&old).unwrap(), b"personal backup");
        assert_eq!(fs::read(&new).unwrap(), b"unrelated");
        assert_eq!(fs::read(d.path().join(name)).unwrap(), b"original");
    }

    #[test]
    fn swap_rolls_back_when_a_file_cannot_be_placed() {
        let d = temp_dir("rollback");
        fs::write(d.join("k-dirsize-gui"), b"old gui").unwrap();
        fs::write(d.join("k-dirsize"), b"old cli").unwrap();
        // The old CLI cannot be moved aside: a non-empty folder blocks `k-dirsize.old`.
        fs::create_dir_all(d.join("k-dirsize.old").join("busy")).unwrap();
        let files = vec![
            ("k-dirsize-gui".to_string(), b"new gui".to_vec()),
            ("k-dirsize".to_string(), b"new cli".to_vec()),
        ];
        assert!(swap_in(&d, &files).is_err());
        assert_eq!(fs::read(d.join("k-dirsize-gui")).unwrap(), b"old gui");
        assert_eq!(fs::read(d.join("k-dirsize")).unwrap(), b"old cli");
        assert!(!d.join("k-dirsize-gui.old").exists());
        assert!(!d.join("k-dirsize-gui.new").exists());
        assert!(!d.join("k-dirsize.new").exists());
        let _ = fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod streaming_tests {
    #[test]
    fn sha512_padding_boundaries_and_short_reads() {
        struct Slow<'a>(&'a [u8]);
        impl std::io::Read for Slow<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = buf.len().min(7);
                self.0.read(&mut buf[..n])
            }
        }
        for n in [0, 1, 111, 112, 127, 128, 129, 255, 256, 257, 100001] {
            let bytes = vec![42; n];
            assert_eq!(
                super::sha512_reader(Slow(&bytes)).unwrap(),
                super::sha512(&bytes)
            );
        }
    }
}
