//! Inventory existing physical files, and split a single hard-linked name.
//! No matching by filename, extension or byte count.
use super::{compare, ordinary, CheckedFile, Match, Progress, BLOCK};
use dirsize_core::{
    snapshot::{file_info, FileInfo, Stamp},
    temp_dir::TempDir,
    TreeStore,
};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

pub struct Group {
    pub info: FileInfo,
    pub paths: Vec<PathBuf>,
}

impl Group {
    /// Estimate for names actually found. Outside names are counted, never invented.
    pub fn saved(&self) -> u64 {
        self.info
            .allocated
            .saturating_mul(self.paths.len().saturating_sub(1) as u64)
    }
}

#[derive(Default)]
pub struct Inventory {
    pub groups: Vec<Group>,
    pub skipped: usize,
}

impl Inventory {
    pub fn saved(&self) -> u64 {
        self.groups
            .iter()
            .map(Group::saved)
            .fold(0, u64::saturating_add)
    }
}

/// Directory enumeration on Windows can omit the link count. Only the explicit
/// hard-link tool pays for opening those metadata handles.
pub fn candidates(store: &TreeStore) -> Vec<PathBuf> {
    #[cfg(windows)]
    let ids = (1..store.len()).map(|i| dirsize_core::NodeId(i as u32));
    #[cfg(not(windows))]
    let ids = store.hardlink_nodes();
    ids.filter(|&id| {
        store.get(id).is_some_and(|n| {
            !n.is_deleted()
                && !n.has_error()
                && !n.is_symlink()
                && !n.is_dir()
                && !store.is_excluded(id)
        })
    })
    .map(|id| store.full_path(id))
    .collect()
}

pub fn inspect(paths: Vec<PathBuf>, progress: &Progress) -> io::Result<Inventory> {
    let mut groups = HashMap::<Stamp, Group>::new();
    let mut skipped = 0;
    for path in paths {
        progress.check()?;
        progress.checked.fetch_add(1, Ordering::Relaxed);
        match file_info(&path) {
            Ok(info)
                if info.links > 1
                    && !info.stamp.dir
                    && !info.stamp.link
                    && fs::symlink_metadata(&path).is_ok_and(|m| ordinary(&m)) =>
            {
                groups
                    .entry(info.stamp.clone())
                    .or_insert_with(|| Group {
                        info,
                        paths: Vec::new(),
                    })
                    .paths
                    .push(path);
            }
            Err(_) => skipped += 1,
            _ => {}
        }
    }
    let mut groups: Vec<_> = groups
        .into_values()
        .filter_map(|mut g| {
            g.paths.sort_unstable();
            g.paths.dedup();
            if g.paths.len() as u64 > g.info.links
                || file_info(&g.paths[0]).ok().as_ref() != Some(&g.info)
            {
                skipped += g.paths.len();
                return None;
            }
            Some(g)
        })
        .collect();
    groups.sort_by(|a, b| {
        b.saved()
            .cmp(&a.saved())
            .then_with(|| a.paths[0].cmp(&b.paths[0]))
    });
    Ok(Inventory { groups, skipped })
}

pub(super) fn changed() -> io::Error {
    io::Error::other(
        "Datei oder Linkzahl geändert. Neu prüfen. / File or link count changed. Rescan.",
    )
}

fn rights_error() -> io::Error {
    io::Error::other("Unterschiedliche Rechte oder zusätzliche Metadaten / Different permissions or extra metadata")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn no_extra_attributes(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn acl_get_fd(fd: libc::c_int) -> *mut libc::c_void;
            fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
        }
        let acl = unsafe { acl_get_fd(file.as_raw_fd()) };
        if !acl.is_null() {
            unsafe { acl_free(acl) };
            return Err(rights_error());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ENOENT) {
            return Err(err);
        }
    }
    // Query only the size. Do not copy ACLs, security labels or resource forks blindly.
    #[cfg(target_os = "linux")]
    let size = unsafe { libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0) };
    #[cfg(target_os = "macos")]
    let size = unsafe { libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0, 0) };
    if size == 0 {
        return Ok(());
    }
    if size < 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ENOTSUP) {
            return Ok(());
        }
        return Err(e);
    }
    Err(rights_error())
}

#[cfg(windows)]
fn descriptor(path: &Path) -> io::Result<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::*;
    let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let parts = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut need = 0;
    unsafe {
        GetFileSecurityW(path.as_ptr(), parts, std::ptr::null_mut(), 0, &mut need);
    }
    if need == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buf = vec![0u8; need as usize];
    if unsafe {
        GetFileSecurityW(
            path.as_ptr(),
            parts,
            buf.as_mut_ptr().cast(),
            need,
            &mut need,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(buf)
}

pub(super) fn compatible(_a: &Path, a: &File, _b: &Path, b: &File) -> io::Result<()> {
    if [_a, _b].iter().any(|p| in_backup(p)) {
        return Err(io::Error::other("Sicherung geschützt / Protected backup"));
    }
    if crate::file_identity::id(a)?.0 != crate::file_identity::id(b)?.0 {
        return Err(io::Error::other(
            "Verschiedene Laufwerke / Different volumes",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            no_extra_attributes(a)?;
            no_extra_attributes(b)?;
        }
        let (x, y) = (a.metadata()?, b.metadata()?);
        if (x.uid(), x.gid(), x.mode()) != (y.uid(), y.gid(), y.mode()) || x.mode() & 0o6000 != 0 {
            return Err(rights_error());
        }
    }
    #[cfg(windows)]
    if descriptor(_a)? != descriptor(_b)?
        || a.metadata()?.permissions() != b.metadata()?.permissions()
    {
        return Err(rights_error());
    }
    Ok(())
}

#[derive(Clone)]
pub struct Detach {
    path: PathBuf,
    expected: FileInfo,
}

impl Detach {
    pub fn prepare(path: &Path, info: &FileInfo) -> io::Result<Self> {
        dirsize_core::validate_safe_delete_path(path).map_err(io::Error::other)?;
        let path = std::path::absolute(path)?;
        if info.links < 2 || info.stamp.link || info.stamp.dir || file_info(&path)? != *info {
            return Err(changed());
        }
        let src = CheckedFile::open(&path)?;
        crate::file_identity::check_data_streams(&path, &src.file)?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        no_extra_attributes(&src.file)?;
        if let Some(space) = dirsize_scanner::filesystem_space(path.parent().unwrap()) {
            if space.free_bytes < info.stamp.len {
                return Err(io::Error::other(
                    "Nicht genug freier Platz / Insufficient free space",
                ));
            }
        }
        Ok(Self {
            path,
            expected: info.clone(),
        })
    }
    pub fn log(&self) {
        use dirsize_core::{ActionKind, ActionLog, ActionLogEntry};
        let _ = ActionLog::append(&ActionLogEntry::now(
            ActionKind::Detach,
            self.copy_size(),
            1,
            self.path.clone(),
            None,
        ));
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn copy_size(&self) -> u64 {
        self.expected.stamp.len
    }
    pub fn links(&self) -> u64 {
        self.expected.links
    }

    /// All fallible copying and verification precedes the replacement.
    pub fn apply(&self, mut checkpoint: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        checkpoint()?;
        Self::prepare(&self.path, &self.expected)?;
        let path = self.path();
        let mut src = CheckedFile::open(path)?;
        let parent = path.parent().unwrap();
        let dir = TempDir::new_in(parent)?;
        let staged = dir.path().join("independent");
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut dst = options.open(&staged)?;
        let mut left = self.copy_size();
        let mut buf = [0; BLOCK];
        while left > 0 {
            checkpoint()?;
            let n = left.min(BLOCK as u64) as usize;
            src.file.read_exact(&mut buf[..n])?;
            dst.write_all(&buf[..n])?;
            left -= n as u64;
        }
        dst.set_permissions(src.file.metadata()?.permissions())?;
        dst.set_modified(self.expected.stamp.modified)?;
        dst.sync_all()?;
        drop(dst);
        let copied = file_info(&staged)?;
        if copied.links != 1 || copied.stamp.same_object(&self.expected.stamp) {
            return Err(changed());
        }
        let Match::Equal(original, new) = compare(path, &staged, &mut checkpoint)? else {
            return Err(changed());
        };
        compatible(path, &original.file, &staged, &new.file)?;
        drop((original, new));
        checkpoint()?;
        src.verify(path)?;
        if file_info(path)? != self.expected || file_info(&staged)? != copied {
            return Err(changed());
        }
        publish(dir, &staged, path, &self.expected, &copied)?;
        Ok(())
    }
}

fn publish(
    dir: TempDir,
    staged: &Path,
    path: &Path,
    expected: &FileInfo,
    copied: &FileInfo,
) -> io::Result<()> {
    #[cfg(windows)]
    let displaced = dir.path().join("previous");
    #[cfg(not(windows))]
    let displaced = staged.to_owned();

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    dirsize_core::delete::exchange_files(staged, path)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
        let wide = |p: &Path| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        };
        let (old, new, backup) = (wide(path), wide(staged), wide(&displaced));
        if unsafe {
            ReplaceFileW(
                old.as_ptr(),
                new.as_ptr(),
                backup.as_ptr(),
                0,
                std::ptr::null(),
                std::ptr::null(),
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            if fs::symlink_metadata(&displaced).is_ok() {
                return Err(preserve(dir, error));
            }
            return Err(error);
        }
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )))]
    return Err(io::ErrorKind::Unsupported.into());

    // Do not discard an unexpected file if another process replaced a name at commit time.
    let same = |p: &Path, old: &FileInfo| {
        file_info(p).is_ok_and(|i| {
            i.stamp.same_object(&old.stamp)
                && i.stamp.len == old.stamp.len
                && i.stamp.modified == old.stamp.modified
                && i.links == old.links
        })
    };
    if !same(&displaced, expected) || !same(path, copied) {
        return Err(preserve(dir, changed()));
    }
    Ok(())
}

fn preserve(dir: TempDir, err: io::Error) -> io::Error {
    let where_ = dir.path().display().to_string();
    std::mem::forget(dir);
    io::Error::other(format!("{err} · Sicherung / recovery: {where_}"))
}

/// A destination is captured before confirmation so a substituted directory
/// cannot silently redirect the backup.
#[derive(Clone)]
pub struct Destination {
    pub folder: PathBuf,
    stamp: Stamp,
}

impl Destination {
    pub fn new(folder: &Path) -> io::Result<Self> {
        let folder = folder.canonicalize()?;
        let stamp = dirsize_core::snapshot::stamp(&folder)?;
        if !stamp.dir || stamp.link {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self { folder, stamp })
    }
    pub fn volume(&self) -> u64 {
        self.stamp.volume
    }
    pub fn check(&self) -> io::Result<()> {
        if !dirsize_core::snapshot::stamp(&self.folder)?.same_object(&self.stamp) {
            return Err(changed());
        }
        Ok(())
    }
}

pub(super) fn digest(path: &Path, progress: &Progress) -> io::Result<[u8; 64]> {
    struct Cancellable<'a>(&'a mut File, &'a Progress);
    impl Read for Cancellable<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.1.check()?;
            self.0.read(buf)
        }
    }
    let mut f = CheckedFile::open(path)?;
    crate::file_identity::check_data_streams(path, &f.file)?;
    let hash = dirsize_core::update::sha512_reader(std::io::BufReader::with_capacity(
        BLOCK,
        Cancellable(&mut f.file, progress),
    ))?;
    f.verify(path)?;
    Ok(hash)
}
pub(super) fn hex(hash: &[u8; 64]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(128);
    for b in hash {
        write!(s, "{b:02x}").unwrap();
    }
    s
}

/// Write a normal file plus a sha512sum-compatible checksum. A backup is
/// published as a unit only after the staged copy has been flushed and re-read.
pub fn backup(
    path: &Path,
    expected: &FileInfo,
    dest: &Destination,
    progress: &Progress,
) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.contains(['\n', '\r', '\\']) && !s.eq_ignore_ascii_case("SHA512SUMS"))
        .ok_or_else(|| io::Error::other("Unsupported backup name"))?;
    dest.check()?;
    if &file_info(path)? != expected {
        return Err(changed());
    }
    let mut src = CheckedFile::open(path)?;
    crate::file_identity::check_data_streams(path, &src.file)?;
    if dirsize_scanner::filesystem_space(&dest.folder).is_some_and(|s| s.free_bytes < src.size) {
        return Err(io::Error::other(
            "Nicht genug freier Platz / Insufficient free space",
        ));
    }
    let staging = TempDir::new_in(&dest.folder)?;
    let payload = staging.path().join("backup");
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&payload)?;
    let copy = payload.join(name);
    let out = File::create_new(&copy)?;
    copy_payload(&mut src, out, progress)?;
    let hash = digest(path, progress)?;
    if hash != digest(&copy, progress)? || file_info(&copy)?.stamp.same_object(&expected.stamp) {
        return Err(changed());
    }
    let hash = hex(&hash);
    let target = dest
        .folder
        .join(format!("DirectorySize-Backup-{}", &hash[..24]));
    let mut list = File::create_new(payload.join("SHA512SUMS"))?;
    writeln!(list, "{hash}  {name}")?;
    list.sync_all()?;
    drop(list);
    progress.check()?;
    dest.check()?;
    if &file_info(path)? != expected {
        return Err(changed());
    }
    crate::publish_new(&payload, &target)?;
    Ok(target.join(name))
}

pub(super) fn copy_payload(
    src: &mut CheckedFile,
    mut out: File,
    progress: &Progress,
) -> io::Result<()> {
    let mut buf = [0; BLOCK];
    let mut left = src.size;
    while left > 0 {
        progress.check()?;
        let n = left.min(BLOCK as u64) as usize;
        src.file.read_exact(&mut buf[..n])?;
        out.write_all(&buf[..n])?;
        left -= n as u64;
    }
    out.set_modified(src.modified)?;
    out.sync_all()?;
    drop(out);
    Ok(())
}

pub struct Recovery {
    live: PathBuf,
    expected: FileInfo,
    backup: PathBuf,
    saved: FileInfo,
    digest: String,
    dest: Destination,
    output: PathBuf,
}

impl Recovery {
    pub fn prepare(
        live: &Path,
        expected: &FileInfo,
        folder: &Path,
        dest: Destination,
    ) -> io::Result<Self> {
        let digest = super::integrity::History::load().reference_digest(live, expected)?;
        let name = live.file_name().ok_or_else(changed)?;
        let sub = format!("DirectorySize-Backup-{}", &digest[..24]);
        let folder = if folder.file_name() == Some(sub.as_ref()) {
            folder.to_owned()
        } else {
            folder.join(sub)
        };
        let backup = folder.join(name);
        let saved = file_info(&backup)?;
        let output = dest.folder.join(name);
        if &file_info(live)? != expected
            || saved.stamp.link
            || saved.stamp.dir
            || saved.links != 1
            || saved.stamp.same_object(&expected.stamp)
            || in_backup(&output)
        {
            return Err(changed());
        }
        if output.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(Self {
            live: live.to_owned(),
            expected: expected.clone(),
            backup,
            saved,
            digest,
            dest,
            output,
        })
    }
    pub fn backup(&self) -> &Path {
        &self.backup
    }
    pub fn output(&self) -> &Path {
        &self.output
    }

    /// Never change a shared file in place, even when its hash differs.
    pub fn apply(&self, progress: &Progress) -> io::Result<()> {
        self.dest.check()?;
        if file_info(&self.backup)? != self.saved
            || file_info(&self.live)? != self.expected
            || super::integrity::History::load().reference_digest(&self.live, &self.expected)?
                != self.digest
        {
            return Err(changed());
        }
        verify_backup(&self.backup, progress)?;
        let mut src = CheckedFile::open(&self.backup)?;
        let dir = TempDir::new_in(&self.dest.folder)?;
        let staged = dir.path().join("restored");
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        copy_payload(&mut src, options.open(&staged)?, progress)?;
        if hex(&digest(&staged, progress)?) != self.digest {
            return Err(io::Error::other(
                "Sicherung weicht von Referenz ab / Backup differs from reference",
            ));
        }
        progress.check()?;
        self.dest.check()?;
        if file_info(&self.backup)? != self.saved || file_info(&self.live)? != self.expected {
            return Err(changed());
        }
        crate::publish_new(&staged, &self.output)
    }
}

pub fn verify_backup(path: &Path, progress: &Progress) -> io::Result<()> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut list = CheckedFile::open(&path.with_file_name("SHA512SUMS"))?;
    let mut expected = String::new();
    Read::by_ref(&mut list.file)
        .take(4096)
        .read_to_string(&mut expected)?;
    if expected != format!("{}  {name}\n", hex(&digest(path, progress)?)) {
        return Err(io::Error::other(
            "Prüfsumme stimmt nicht / Checksum mismatch",
        ));
    }
    Ok(())
}

pub fn in_backup(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str()
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("directorysize-backup-")
    })
}
pub fn package_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("nupkg"))
        || path
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("packages"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn names(dir: &TempDir, n: usize) -> Vec<PathBuf> {
        let paths: Vec<_> = (0..n)
            .map(|i| dir.path().join(format!("test{i}.dll")))
            .collect();
        fs::write(&paths[0], b"shared contents").unwrap();
        for p in paths.iter().skip(1) {
            fs::hard_link(&paths[0], p).unwrap();
        }
        paths
    }
    #[test]
    fn update_by_writing_affects_every_name_but_replacing_a_name_is_isolated() {
        let d = TempDir::new().unwrap();
        let mut paths = Vec::new();
        for n in 0..10 {
            let folder = d.path().join(n.to_string());
            fs::create_dir(&folder).unwrap();
            let dll = folder.join("zip.dll");
            if n == 0 {
                fs::write(&dll, b"0.1.0").unwrap();
            } else {
                fs::hard_link(&paths[0], &dll).unwrap();
            }
            paths.push(dll);
        }
        fs::write(&paths[0], b"1.0.0").unwrap();
        assert!(paths.iter().all(|p| fs::read(p).unwrap() == b"1.0.0"));
        fs::write(&paths[0], b"0.1.0").unwrap();
        let next = d.path().join("updated.dll");
        fs::write(&next, b"1.0.0").unwrap();
        fs::rename(&next, &paths[0]).unwrap();
        assert_eq!(fs::read(&paths[0]).unwrap(), b"1.0.0");
        assert!(paths[1..].iter().all(|p| fs::read(p).unwrap() == b"0.1.0"));
        assert_eq!(file_info(&paths[1]).unwrap().links, 9);
    }

    #[test]
    fn ten_names_external_links_and_detaching_the_first_path() {
        let d = TempDir::new().unwrap();
        let p = names(&d, 10);
        let inventory = inspect(p[..8].to_vec(), &Progress::default()).unwrap();
        assert_eq!(inventory.groups.len(), 1);
        let g = &inventory.groups[0];
        assert_eq!((g.paths.len(), g.info.links), (8, 10));
        assert_eq!(inventory.saved(), 7 * g.info.allocated);
        Detach::prepare(&p[0], &g.info)
            .unwrap()
            .apply(|| Ok(()))
            .unwrap();
        assert_eq!(file_info(&p[0]).unwrap().links, 1);
        assert_eq!(fs::read(&p[0]).unwrap(), b"shared contents");
        fs::write(&p[0], b"independent").unwrap();
        for other in p.iter().skip(1) {
            assert_eq!(file_info(other).unwrap().links, 9);
            assert_eq!(fs::read(other).unwrap(), b"shared contents");
        }
        let fresh = dirsize_scanner::scan_path(d.path(), &Default::default()).unwrap();
        let after = inspect(candidates(&fresh.store), &Progress::default()).unwrap();
        assert_eq!(after.groups[0].paths.len(), 9);
    }
    #[test]
    fn changed_alias_and_cancel_leave_files_intact() {
        let d = TempDir::new().unwrap();
        let p = names(&d, 2);
        let job = Detach::prepare(&p[1], &file_info(&p[1]).unwrap()).unwrap();
        let mut steps = 0;
        let result = job.apply(|| {
            steps += 1;
            if steps == 3 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(file_info(&p[1]).unwrap().links, 2);
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
        let result = job.apply(|| {
            if p[1].exists() && file_info(&p[1])?.links == 2 {
                fs::rename(&p[1], d.path().join("moved"))?;
                fs::write(&p[1], b"unrelated")?;
            }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&p[1]).unwrap(), b"unrelated");
        assert_eq!(fs::read(&p[0]).unwrap(), b"shared contents");
        assert!(Detach::prepare(&p[1], &file_info(&p[1]).unwrap()).is_err());
    }
    #[test]
    fn two_independent_backups_survive_damage_and_identify_corruption() {
        let d = TempDir::new().unwrap();
        let p = names(&d, 3);
        let info = file_info(&p[0]).unwrap();
        let progress = Progress::default();
        let first = TempDir::new().unwrap();
        let second = TempDir::new().unwrap();
        let dest = Destination::new(first.path()).unwrap();
        let a = backup(&p[0], &info, &dest, &progress).unwrap();
        let b = backup(
            &p[0],
            &info,
            &Destination::new(second.path()).unwrap(),
            &progress,
        )
        .unwrap();
        assert!(backup(&p[0], &info, &dest, &progress).is_err());
        assert_eq!(file_info(&a).unwrap().links, 1);
        fs::write(&p[1], b"damage").unwrap();
        assert_eq!(fs::read(&p[2]).unwrap(), b"damage");
        verify_backup(&a, &progress).unwrap();
        fs::write(&a, b"bad").unwrap();
        assert!(verify_backup(&a, &progress).is_err());
        verify_backup(&b, &progress).unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"shared contents");
    }
    #[cfg(unix)]
    #[test]
    fn permissions_and_symlinks_are_checked() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let d = TempDir::new().unwrap();
        let p = names(&d, 2);
        let sym = d.path().join("symlink");
        symlink(&p[0], &sym).unwrap();
        assert!(Detach::prepare(&sym, &file_info(&sym).unwrap()).is_err());
        let other = d.path().join("second");
        fs::write(&other, b"shared contents").unwrap();
        fs::set_permissions(&p[0], fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(
            super::super::dedupe(&p[0], &other, super::super::Action::Hardlink, false).is_err()
        );
    }
}
