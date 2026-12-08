//! NTFS master file table (`$MFT`) reader: builds the whole tree of a drive from one sequential
//! read of the MFT instead of listing every folder (the method WizTree uses).
//!
//! Platform independent: it only needs random reads on the raw volume (`ReadAt`). On Windows the
//! scanner opens `\\.\C:` for it (needs administrator rights); the tests run it on NTFS images.
//! Everything read from disk is treated as untrusted: every offset is bounds-checked, damaged
//! records are skipped, and a layout it does not understand makes it give up (`Err`) so the
//! caller falls back to the normal folder-by-folder scan.

use crate::ScanProgress;
use dirsize_core::{EntrySpec, NodeId, TreeStore};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Random read access to a volume (or a volume image).
pub trait ReadAt {
    /// Fills `buf` from byte `offset`; `false` on any error or short read.
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> bool;
}

impl ReadAt for std::fs::File {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> bool {
        use std::io::{Read, Seek, SeekFrom};
        self.seek(SeekFrom::Start(offset)).is_ok() && self.read_exact(buf).is_ok()
    }
}

/// Record number of the root folder.
pub const ROOT_FRN: u64 = 5;
/// Records 0–23 are reserved for NTFS metadata files (`$MFT`, `$LogFile`, `$Bitmap` …).
const RESERVED_RECORDS: u64 = 24;
/// NTFS fixups protect every 512-byte block, whatever the disk's sector size.
const FIXUP_STRIDE: usize = 512;
const FRN_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
const FILETIME_UNIX_OFFSET_SECS: i64 = 11_644_473_600;
/// Read this much of the MFT at once (a multiple of every record and sector size).
const CHUNK_BYTES: usize = 4 << 20;

const ATTR_STANDARD_INFORMATION: u32 = 0x10;
const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_REPARSE_POINT: u32 = 0xC0;
const ATTR_END: u32 = 0xFFFF_FFFF;
const RECORD_IN_USE: u16 = 0x0001;
const RECORD_IS_DIRECTORY: u16 = 0x0002;
const REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub cluster: u64,
    pub record_size: usize,
    pub mft_lcn: u64,
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

fn filetime_to_unix(ticks: u64) -> i64 {
    if ticks == 0 {
        0
    } else {
        (ticks / 10_000_000) as i64 - FILETIME_UNIX_OFFSET_SECS
    }
}

/// Reads cluster size, record size and the MFT's position from the NTFS boot sector.
pub fn parse_boot_sector(b: &[u8]) -> Option<Geometry> {
    if b.get(3..11)? != b"NTFS    " {
        return None;
    }
    let bytes_per_sector = u64::from(u16_at(b, 0x0B)?);
    if !matches!(bytes_per_sector, 512 | 1024 | 2048 | 4096) {
        return None;
    }
    let spc_raw = *b.get(0x0D)?;
    let sectors_per_cluster = match spc_raw {
        0 => return None,
        1..=0x80 => u64::from(spc_raw),
        // Large clusters: stored as a negative power of two
        _ => 1u64 << (256 - u32::from(spc_raw)).min(20),
    };
    let cluster = bytes_per_sector * sectors_per_cluster;
    if !cluster.is_power_of_two() || cluster > (2 << 20) {
        return None;
    }
    let mft_lcn = u64_at(b, 0x30)?;
    let cpr = *b.get(0x40)? as i8;
    let record_size = if cpr > 0 {
        (cpr as u64).checked_mul(cluster)?
    } else {
        1u64 << (-(cpr as i32)).clamp(0, 20)
    };
    if !(512..=65536).contains(&record_size) || !record_size.is_power_of_two() {
        return None;
    }
    Some(Geometry {
        cluster,
        record_size: record_size as usize,
        mft_lcn,
    })
}

/// Undoes the NTFS "update sequence" protection of one record in place; `false` if damaged.
pub fn apply_fixup(rec: &mut [u8]) -> bool {
    let (Some(usa_off), Some(usa_cnt)) = (u16_at(rec, 4), u16_at(rec, 6)) else {
        return false;
    };
    let (usa_off, usa_cnt) = (usa_off as usize, usa_cnt as usize);
    if usa_cnt < 2 || usa_off + usa_cnt * 2 > rec.len() || (usa_cnt - 1) * FIXUP_STRIDE > rec.len()
    {
        return false;
    }
    let usn = [rec[usa_off], rec[usa_off + 1]];
    for s in 0..usa_cnt - 1 {
        let end = (s + 1) * FIXUP_STRIDE - 2;
        if rec[end..end + 2] != usn {
            return false;
        }
        let rep = usa_off + 2 + s * 2;
        rec[end] = rec[rep];
        rec[end + 1] = rec[rep + 1];
    }
    true
}

/// Iterates the attributes of a record: `(type, attribute bytes)`.
fn attributes(rec: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let mut off = u16_at(rec, 20).map_or(usize::MAX, usize::from);
    std::iter::from_fn(move || {
        let ty = u32_at(rec, off)?;
        if ty == ATTR_END {
            return None;
        }
        let len = u32_at(rec, off + 4)? as usize;
        if len < 16 || !len.is_multiple_of(8) {
            return None;
        }
        let attr = rec.get(off..off.checked_add(len)?)?;
        off += len;
        Some((ty, attr))
    })
}

/// Value of a resident attribute.
fn resident_value(attr: &[u8]) -> Option<&[u8]> {
    if attr.get(8)? != &0 {
        return None;
    }
    let len = u32_at(attr, 16)? as usize;
    let off = usize::from(u16_at(attr, 20)?);
    attr.get(off..off.checked_add(len)?)
}

/// Data runs of a non-resident attribute: `(lcn, clusters)`, `lcn = None` for sparse holes.
fn data_runs(attr: &[u8]) -> Option<Vec<(Option<u64>, u64)>> {
    let off = usize::from(u16_at(attr, 32)?);
    let data = attr.get(off..)?;
    let mut runs = Vec::new();
    let (mut i, mut lcn) = (0usize, 0i64);
    while let Some(&header) = data.get(i) {
        if header == 0 {
            break;
        }
        i += 1;
        let (len_n, off_n) = ((header & 0x0F) as usize, (header >> 4) as usize);
        if len_n == 0 || len_n > 8 || off_n > 8 {
            return None;
        }
        let field = data.get(i..i + len_n + off_n)?;
        let count = field[..len_n]
            .iter()
            .rev()
            .fold(0u64, |a, &b| (a << 8) | u64::from(b));
        i += len_n + off_n;
        if off_n == 0 {
            runs.push((None, count));
            continue;
        }
        let raw = &field[len_n..];
        let mut delta = raw.iter().rev().fold(0i64, |a, &b| (a << 8) | i64::from(b));
        if off_n < 8 && raw[off_n - 1] & 0x80 != 0 {
            delta |= -1i64 << (off_n * 8); // sign-extend
        }
        lcn = lcn.checked_add(delta)?;
        if lcn <= 0 {
            return None;
        }
        runs.push((Some(lcn as u64), count));
    }
    Some(runs)
}

/// What one MFT record contributes to the tree.
#[derive(Default)]
struct RecordInfo {
    parent: u64,
    parent_seq: u16,
    name: Option<(String, u8)>,
    mtime: i64,
    logical: u64,
    allocated: u64,
    is_link: bool,
}

fn namespace_rank(ns: u8) -> u8 {
    match ns {
        3 => 4, // Win32 + DOS
        1 => 3, // Win32
        0 => 2, // POSIX
        2 => 1, // DOS 8.3 only
        _ => 0,
    }
}

fn parse_record(rec: &[u8], info: &mut RecordInfo) {
    let mut si_mtime = None;
    for (ty, attr) in attributes(rec) {
        let non_resident = attr.get(8).copied().unwrap_or(0) != 0;
        let named = attr.get(9).copied().unwrap_or(0) != 0;
        match ty {
            ATTR_STANDARD_INFORMATION => {
                if let Some(v) = resident_value(attr) {
                    si_mtime = u64_at(v, 8).map(filetime_to_unix);
                }
            }
            ATTR_FILE_NAME => {
                let Some(v) = resident_value(attr) else {
                    continue;
                };
                let (Some(parent_ref), Some(&chars), Some(&ns)) =
                    (u64_at(v, 0), v.get(64), v.get(65))
                else {
                    continue;
                };
                let Some(raw) = v.get(66..66 + usize::from(chars) * 2) else {
                    continue;
                };
                let better = info
                    .name
                    .as_ref()
                    .is_none_or(|(_, cur)| namespace_rank(ns) > namespace_rank(*cur));
                if better {
                    let units = raw
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]));
                    let name: String = char::decode_utf16(units)
                        .map(|r| r.unwrap_or('\u{FFFD}'))
                        .collect();
                    info.parent = parent_ref & FRN_MASK;
                    info.parent_seq = (parent_ref >> 48) as u16;
                    info.mtime = u64_at(v, 16).map_or(0, filetime_to_unix);
                    info.name = Some((name, ns));
                }
            }
            // Only the unnamed stream is the file's content (alternate streams are not counted,
            // as in Explorer).
            ATTR_DATA if !named => {
                if !non_resident {
                    // Stored inside the MFT record itself: no clusters on disk.
                    if let Some(len) = u32_at(attr, 16) {
                        info.logical = info.logical.saturating_add(u64::from(len));
                    }
                } else if u64_at(attr, 16) == Some(0) {
                    // First extent of the stream carries the sizes.
                    let flags = u16_at(attr, 12).unwrap_or(0);
                    let alloc = if flags & 0x8001 != 0 {
                        u64_at(attr, 64) // compressed / sparse: clusters really used
                    } else {
                        u64_at(attr, 40)
                    };
                    info.allocated = info.allocated.saturating_add(alloc.unwrap_or(0));
                    info.logical = info.logical.saturating_add(u64_at(attr, 48).unwrap_or(0));
                }
            }
            ATTR_REPARSE_POINT => {
                if let Some(tag) = resident_value(attr).and_then(|v| u32_at(v, 0)) {
                    info.is_link |= matches!(tag, REPARSE_TAG_SYMLINK | REPARSE_TAG_MOUNT_POINT);
                }
            }
            _ => {}
        }
    }
    if let Some(t) = si_mtime {
        info.mtime = t;
    }
}

/// One in-use base record, as kept between reading the MFT and building the tree.
struct Entry {
    parent: u64,
    parent_seq: u16,
    seq: u16,
    name_off: u32,
    name_len: u16,
    is_dir: bool,
    is_link: bool,
    logical: u64,
    allocated: u64,
    mtime: i64,
}

/// Reads the whole MFT of the volume behind `vol` and builds the tree below record
/// `target` (use [`ROOT_FRN`] for the whole drive). `Err` = layout not supported or read
/// error: the caller should scan folder by folder instead.
pub fn scan_volume<R: ReadAt>(
    vol: &mut R,
    root_path: PathBuf,
    target: u64,
    dev: u64,
    progress: &ScanProgress,
) -> Result<TreeStore, String> {
    let mut boot = vec![0u8; 4096];
    if !vol.read_at(0, &mut boot) {
        return Err("boot sector not readable".into());
    }
    let geo = parse_boot_sector(&boot).ok_or("not an NTFS volume")?;
    let rs = geo.record_size;

    // Record 0 describes the MFT itself: where its pieces are and how big it is.
    let mft_start = geo
        .mft_lcn
        .checked_mul(geo.cluster)
        .ok_or("bad MFT position")?;
    let mut rec0 = vec![0u8; rs.max(4096)];
    if !vol.read_at(mft_start, &mut rec0) {
        return Err("MFT not readable".into());
    }
    let rec0 = &mut rec0[..rs];
    if rec0.get(0..4) != Some(b"FILE") || !apply_fixup(rec0) {
        return Err("MFT record 0 damaged".into());
    }
    let mut runs = None;
    let mut mft_bytes = 0u64;
    for (ty, attr) in attributes(rec0) {
        if ty == ATTR_ATTRIBUTE_LIST {
            return Err("MFT too fragmented (attribute list)".into());
        }
        if ty == ATTR_DATA && attr.get(8) == Some(&1) && attr.get(9) == Some(&0) {
            mft_bytes = u64_at(attr, 48).unwrap_or(0);
            runs = data_runs(attr);
        }
    }
    let runs = runs.ok_or("MFT data runs missing")?;
    let total_records = mft_bytes / rs as u64;
    if total_records == 0 || total_records > (1 << 32) {
        return Err("implausible MFT size".into());
    }

    let mut entries: Vec<Option<Entry>> = Vec::new();
    let mut names = String::new();
    let mut extension_sizes: Vec<(u64, u64, u64)> = Vec::new();
    let mut buf = vec![0u8; CHUNK_BYTES.max(rs)];
    let mut frn = 0u64;
    let mut stopped = false;

    'runs: for (lcn, clusters) in runs {
        let run_bytes = clusters.saturating_mul(geo.cluster);
        if !run_bytes.is_multiple_of(rs as u64) {
            return Err("MFT record crosses an extent".into());
        }
        let run_records = run_bytes / rs as u64;
        let Some(lcn) = lcn else {
            frn += run_records; // sparse hole: records that do not exist
            continue;
        };
        let base = lcn.checked_mul(geo.cluster).ok_or("bad MFT extent")?;
        let mut done = 0u64;
        while done < run_bytes && frn < total_records {
            while progress.paused.load(Ordering::Relaxed) {
                if progress.cancelled.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            if progress.cancelled.load(Ordering::Relaxed) {
                stopped = true;
                break 'runs;
            }
            let left_records = (total_records - frn).min((run_bytes - done) / rs as u64);
            let n = (buf.len() / rs).min(left_records as usize) * rs;
            if n == 0 {
                break;
            }
            if !vol.read_at(base + done, &mut buf[..n]) {
                return Err("MFT read error".into());
            }
            let (mut files, mut dirs, mut bytes) = (0u64, 0u64, 0u64);
            for rec in buf[..n].chunks_exact_mut(rs) {
                let this = frn;
                frn += 1;
                if rec.get(0..4) != Some(b"FILE") {
                    continue;
                }
                let flags = u16_at(rec, 22).unwrap_or(0);
                if flags & RECORD_IN_USE == 0 || !apply_fixup(rec) {
                    continue;
                }
                let mut info = RecordInfo::default();
                parse_record(rec, &mut info);
                let base_ref = u64_at(rec, 32).unwrap_or(0) & FRN_MASK;
                if base_ref != 0 {
                    // Extension record of a heavily fragmented file: add its sizes later.
                    if info.logical > 0 || info.allocated > 0 {
                        extension_sizes.push((base_ref, info.logical, info.allocated));
                    }
                    continue;
                }
                let Some((name, _)) = info.name else { continue };
                let is_dir = flags & RECORD_IS_DIRECTORY != 0;
                if is_dir {
                    dirs += 1;
                } else {
                    files += 1;
                    bytes = bytes.saturating_add(info.allocated);
                }
                let idx = this as usize;
                if entries.len() <= idx {
                    entries.resize_with(idx + 1, || None);
                }
                let name_off = names.len() as u32;
                let name_len = name.len().min(u16::MAX as usize) as u16;
                names.push_str(&name[..usize::from(name_len)]);
                entries[idx] = Some(Entry {
                    parent: info.parent,
                    parent_seq: info.parent_seq,
                    seq: u16_at(rec, 16).unwrap_or(0),
                    name_off,
                    name_len,
                    is_dir,
                    is_link: info.is_link,
                    logical: info.logical,
                    allocated: info.allocated,
                    mtime: info.mtime,
                });
            }
            progress.files.fetch_add(files, Ordering::Relaxed);
            progress.dirs.fetch_add(dirs, Ordering::Relaxed);
            progress.allocated_bytes.fetch_add(bytes, Ordering::Relaxed);
            done += n as u64;
        }
    }

    for (base, logical, allocated) in extension_sizes {
        if let Some(Some(e)) = entries.get_mut(base as usize) {
            if !e.is_dir {
                e.logical = e.logical.saturating_add(logical);
                e.allocated = e.allocated.saturating_add(allocated);
            }
        }
    }

    // Children of every folder: (parent, child) sorted by parent. A child only counts if its
    // parent is an in-use folder with the same sequence number (else the reference is stale).
    let mut edges: Vec<(u64, u64)> = Vec::with_capacity(entries.len());
    for (i, e) in entries.iter().enumerate() {
        let Some(e) = e else { continue };
        let i = i as u64;
        if i == e.parent || (i < RESERVED_RECORDS && i != ROOT_FRN) {
            continue; // the root points to itself; NTFS metadata files are hidden
        }
        let parent_ok = entries
            .get(e.parent as usize)
            .and_then(Option::as_ref)
            .is_some_and(|p| p.is_dir && (e.parent_seq == 0 || p.seq == e.parent_seq));
        if parent_ok {
            edges.push((e.parent, i));
        }
    }
    edges.sort_unstable();

    let root_mtime = entries
        .get(target as usize)
        .and_then(Option::as_ref)
        .ok_or("start folder not in the MFT")?
        .mtime;
    let mut store = TreeStore::with_capacity(root_path, 0, root_mtime, edges.len().max(1024));
    let mut queue = std::collections::VecDeque::from([(NodeId::ROOT, target)]);
    let mut visited = vec![false; entries.len()];
    let (mut all_files, mut all_dirs, mut all_bytes, mut all_logical) = (0u64, 0u64, 0u64, 0u64);
    while let Some((node, dir)) = queue.pop_front() {
        if std::mem::replace(&mut visited[dir as usize], true) {
            continue; // never walk a folder twice, even in a damaged MFT
        }
        let start = edges.partition_point(|&(p, _)| p < dir);
        let (mut lg, mut al, mut fi, mut di) = (0u64, 0u64, 0i64, 0i64);
        for &(_, child) in edges[start..].iter().take_while(|&&(p, _)| p == dir) {
            let Some(e) = entries[child as usize].as_ref() else {
                continue;
            };
            let is_dir = e.is_dir && !e.is_link;
            let name = &names[e.name_off as usize..e.name_off as usize + usize::from(e.name_len)];
            let added = store.add_entry_unpropagated(
                node,
                EntrySpec {
                    name: name.as_bytes(),
                    is_dir,
                    is_symlink: e.is_link,
                    has_error: false,
                    logical_size: if e.is_dir { 0 } else { e.logical },
                    allocated_size: if e.is_dir { 0 } else { e.allocated },
                    mtime_secs: e.mtime,
                    dev,
                    ino: child,
                    nlink: 1,
                },
            );
            lg = lg.saturating_add(added.counted_logical);
            al = al.saturating_add(added.counted_allocated);
            fi += i64::from(added.counted_files);
            di += i64::from(added.counted_dirs);
            if is_dir {
                queue.push_back((added.id, child));
            }
        }
        store.propagate_delta(node, lg as i64, al as i64, fi, di);
        all_files += fi as u64;
        all_dirs += di as u64;
        all_bytes = all_bytes.saturating_add(al);
        all_logical = all_logical.saturating_add(lg);
    }
    // The counters showed the whole drive while reading; now the exact numbers of the tree.
    progress.files.store(all_files, Ordering::Relaxed);
    progress.dirs.store(all_dirs, Ordering::Relaxed);
    progress.allocated_bytes.store(all_bytes, Ordering::Relaxed);
    progress.logical_bytes.store(all_logical, Ordering::Relaxed);
    if stopped {
        progress.cancelled.store(true, Ordering::Relaxed);
    }
    Ok(store)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    //! Run against real NTFS images made with `mkntfs` and filled through `ntfs-3g`
    //! (skipped when those tools are missing or FUSE mounts are not allowed).
    use super::*;
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::process::Command;

    fn sh(cmd: &str) -> bool {
        Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Builds the test image; returns `(image, expected files: path -> size, inode of "a")`.
    fn make_image(dir: &Path) -> Option<(PathBuf, BTreeMap<String, u64>, u64)> {
        make_image_with(dir, "")
    }

    fn make_image_with(
        dir: &Path,
        mkntfs_args: &str,
    ) -> Option<(PathBuf, BTreeMap<String, u64>, u64)> {
        if !sh("command -v mkntfs >/dev/null && command -v ntfs-3g >/dev/null") {
            eprintln!("skipped: mkntfs / ntfs-3g not installed");
            return None;
        }
        let img = dir.join("vol.img");
        let mnt = dir.join("mnt");
        std::fs::create_dir_all(&mnt).ok()?;
        let q = |p: &Path| format!("'{}'", p.display());
        if !sh(&format!(
            "truncate -s 48M {} && mkntfs -F -f -q {mkntfs_args} {} >/dev/null 2>&1",
            q(&img),
            q(&img)
        )) {
            return None;
        }
        if !sh(&format!("ntfs-3g {} {} 2>/dev/null", q(&img), q(&mnt))) {
            eprintln!("skipped: cannot mount NTFS image (FUSE)");
            return None;
        }
        let w = |rel: &str, len: usize| std::fs::write(mnt.join(rel), vec![7u8; len]).is_ok();
        let ok = std::fs::create_dir_all(mnt.join("a/b/c")).is_ok()
            && std::fs::create_dir_all(mnt.join("many")).is_ok()
            && w("a/tiny.txt", 10)
            && w("a/mid.bin", 5000)
            && w("a/b/big.bin", 1 << 20)
            && w("a/b/c/\u{dc}bung \u{2713}.txt", 321)
            && (0..300).all(|i| w(&format!("many/f{i:03}.dat"), 100 + i))
            && w("gone.tmp", 4000)
            && std::fs::remove_file(mnt.join("gone.tmp")).is_ok()
            && sh(&format!("truncate -s 10M {}", q(&mnt.join("a/sparse.bin"))))
            && std::os::unix::fs::symlink("b", mnt.join("a/link")).is_ok();
        // Alternate data stream (not part of the file size); not fatal if unsupported.
        let _ = sh(&format!(
            "setfattr -n user.extra -v 0s$(head -c 30000 /dev/zero | base64 -w0) {} 2>/dev/null",
            q(&mnt.join("a/mid.bin"))
        ));
        let ino = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(mnt.join("a")).ok()?);
        let mut expected = BTreeMap::new();
        let mut stack = vec![mnt.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).ok()?.flatten() {
                let m = e.path().symlink_metadata().ok()?;
                let rel = e
                    .path()
                    .strip_prefix(&mnt)
                    .ok()?
                    .to_string_lossy()
                    .into_owned();
                if m.is_dir() {
                    stack.push(e.path());
                } else if m.is_file() {
                    expected.insert(rel, m.len());
                }
            }
        }
        sh(&format!(
            "fusermount -u {} || fusermount3 -u {}",
            q(&mnt),
            q(&mnt)
        ));
        ok.then_some((img, expected, ino))
    }

    fn files_of(store: &TreeStore) -> BTreeMap<String, (u64, u64)> {
        let root = store.root_path().to_path_buf();
        let mut out = BTreeMap::new();
        for i in 1..store.len() as u32 {
            let id = NodeId(i);
            let Some(n) = store.get(id) else { continue };
            if !n.is_dir() && !n.is_symlink() {
                let p = store.full_path(id);
                let rel = p
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                out.insert(rel, (n.logical_size, n.allocated_size));
            }
        }
        out
    }

    #[test]
    fn mft_tree_matches_the_mounted_volume() {
        let dir = std::env::temp_dir().join(format!("k-dirsize-ntfs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let Some((img, expected, a_ino)) = make_image(&dir) else {
            return;
        };
        let mut f = std::fs::File::open(&img).unwrap();
        let progress = ScanProgress::default();
        let store = scan_volume(&mut f, PathBuf::from("/vol"), ROOT_FRN, 1, &progress).unwrap();
        let got = files_of(&store);
        // ntfs-3g writes symlinks in the old Interix format, which Windows (and the MFT) see as
        // a small system file, not as a link: leave it out of the comparison.
        let sizes: BTreeMap<String, u64> = got
            .iter()
            .filter(|(k, _)| k.as_str() != "a/link")
            .map(|(k, v)| (k.clone(), v.0))
            .collect();
        assert_eq!(
            sizes, expected,
            "same files with the same sizes as the mounted volume"
        );
        assert_eq!(got["a/tiny.txt"].1, 0, "resident file uses no clusters");
        assert_eq!(got["a/b/big.bin"].1, 1 << 20);
        assert!(
            got["a/sparse.bin"].1 < (1 << 20),
            "sparse file is not fully allocated"
        );
        assert!(!got.keys().any(|k| k.starts_with('$') || k.contains("gone")));
        let root = store.root();
        assert_eq!(root.file_count as usize, expected.len() + 1);
        assert_eq!(
            progress.files.load(Ordering::Relaxed),
            expected.len() as u64 + 1
        );

        // Subtree: only the folder "a"
        let sub = scan_volume(&mut f, PathBuf::from("/vol/a"), a_ino, 1, &progress).unwrap();
        let sub_files = files_of(&sub);
        let mut want: Vec<String> = expected
            .keys()
            .filter_map(|k| k.strip_prefix("a/").map(str::to_owned))
            .chain(["link".to_owned()])
            .collect();
        want.sort();
        assert_eq!(sub_files.keys().cloned().collect::<Vec<_>>(), want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn other_sector_and_cluster_sizes() {
        for (i, args) in ["-s 4096", "-c 65536", "-c 512", "-c 2048 -s 2048"]
            .iter()
            .enumerate()
        {
            let dir =
                std::env::temp_dir().join(format!("k-dirsize-ntfsgeo-{}-{i}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let Some((img, expected, _)) = make_image_with(&dir, args) else {
                eprintln!("{args}: image not created");
                continue;
            };
            let mut f = std::fs::File::open(&img).unwrap();
            let progress = ScanProgress::default();
            let res = scan_volume(&mut f, PathBuf::from("/vol"), ROOT_FRN, 1, &progress);
            eprintln!("{args}: {:?}", res.as_ref().map(|s| s.root().file_count));
            match res {
                Ok(store) => {
                    let got = files_of(&store);
                    for (k, v) in &expected {
                        assert_eq!(got.get(k).map(|x| x.0), Some(*v), "{args}: {k}");
                    }
                }
                // Allowed only where records can straddle extents (512-byte clusters):
                // the caller then scans folder by folder.
                Err(e) => assert!(args.contains("-c 512"), "{args}: {e}"),
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn damaged_mft_never_panics() {
        let dir = std::env::temp_dir().join(format!("k-dirsize-ntfsfuzz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let Some((img, _, _)) = make_image(&dir) else {
            return;
        };
        let clean = std::fs::read(&img).unwrap();
        let geo = parse_boot_sector(&clean).unwrap();
        let mft = (geo.mft_lcn * geo.cluster) as usize;
        let span = 400 * geo.record_size;
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        struct Mem(Vec<u8>);
        impl ReadAt for Mem {
            fn read_at(&mut self, off: u64, buf: &mut [u8]) -> bool {
                let off = off as usize;
                match self.0.get(off..off + buf.len()) {
                    Some(s) => {
                        buf.copy_from_slice(s);
                        true
                    }
                    None => false,
                }
            }
        }
        for round in 0..300 {
            let mut img = clean.clone();
            let flips = 1 + (next() % 64) as usize;
            for _ in 0..flips {
                let at = mft + (next() as usize % span);
                img[at] = next() as u8;
            }
            if round % 10 == 0 {
                img[(next() as usize) % 512] ^= 0xFF; // boot sector too
            }
            let progress = ScanProgress::default();
            let _ = scan_volume(&mut Mem(img), PathBuf::from("/v"), ROOT_FRN, 1, &progress);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
