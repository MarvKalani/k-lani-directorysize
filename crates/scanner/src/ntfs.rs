//! NTFS master file table (`$MFT`) reader: builds the whole tree of a drive from one sequential
//! read of the MFT instead of listing every folder (the method WizTree uses).
//!
//! Platform independent: it only needs random reads on the raw volume (`ReadAt`). On Windows the
//! scanner opens `\\.\C:` for it (needs administrator rights); the tests run it on NTFS images.
//! Everything read from disk is treated as untrusted: every offset is bounds-checked, damaged
//! records are skipped, and a layout it does not understand makes it give up (`Err`) so the
//! caller falls back to the normal folder-by-folder scan.

use crate::ScanProgress;
use dirsize_core::{exclude::ExcludeSet, EntrySpec, NodeId, TreeStore};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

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
const PAGE_SIZE: usize = 4096;
const NO_LINK: u32 = u32::MAX;

#[repr(C, align(4096))]
struct Page([u8; PAGE_SIZE]);

struct ChunkBuffer(Box<[std::mem::MaybeUninit<Page>]>);

impl ChunkBuffer {
    fn new(len: usize) -> Self {
        Self(Box::<[Page]>::new_zeroed_slice(len / PAGE_SIZE))
    }

    fn bytes(&mut self, len: usize) -> &mut [u8] {
        assert!(len <= self.0.len() * PAGE_SIZE);
        // SAFETY: the allocation starts zeroed and each Page occupies 4096 contiguous bytes.
        unsafe { std::slice::from_raw_parts_mut(self.0.as_mut_ptr().cast::<u8>(), len) }
    }
}

#[derive(Clone, Copy)]
struct MftChunk {
    first_record: u64,
    offset: u64,
    len: usize,
}

struct MftReadPlan {
    chunks: Vec<MftChunk>,
    buffer_len: usize,
}

type VisitChunk<'a> = dyn FnMut(u64, &mut [u8]) -> Result<(), String> + 'a;

impl MftReadPlan {
    fn new(layout: &MftLayout, total_records: u64) -> Result<Self, String> {
        let record_size = layout.geometry.record_size as u64;
        let buffer_len =
            (layout.valid_bytes.min(CHUNK_BYTES as u64) as usize).next_multiple_of(PAGE_SIZE);
        let records_per_chunk = (buffer_len as u64) / record_size;
        let mut chunks = Vec::new();
        let mut first_record = 0u64;
        for &(lcn, clusters) in &layout.runs {
            if first_record == total_records {
                break;
            }
            let run_bytes = clusters
                .checked_mul(layout.geometry.cluster)
                .ok_or("bad MFT extent length")?;
            if !run_bytes.is_multiple_of(record_size) {
                return Err("MFT record crosses an extent".into());
            }
            let records = (run_bytes / record_size).min(total_records - first_record);
            if let Some(lcn) = lcn {
                let base = lcn
                    .checked_mul(layout.geometry.cluster)
                    .ok_or("bad MFT extent")?;
                base.checked_add(records * record_size)
                    .ok_or("bad MFT extent end")?;
                chunks
                    .try_reserve(records.div_ceil(records_per_chunk) as usize)
                    .map_err(|_| "MFT read plan is too large")?;
                for start in (0..records).step_by(records_per_chunk as usize) {
                    chunks.push(MftChunk {
                        first_record: first_record + start,
                        offset: base + start * record_size,
                        len: ((records - start).min(records_per_chunk) * record_size) as usize,
                    });
                }
            }
            first_record += records;
        }
        if first_record != total_records {
            return Err("MFT extent map does not cover the initialized records".into());
        }
        Ok(Self { chunks, buffer_len })
    }

    fn read_chunk<R: ReadAt>(
        vol: &mut R,
        chunk: MftChunk,
        buffer: &mut ChunkBuffer,
    ) -> Result<(), String> {
        if vol.read_at(chunk.offset, buffer.bytes(chunk.len)) {
            Ok(())
        } else {
            Err("MFT read error".into())
        }
    }

    /// Returns true if the scan was cancelled before the final chunk.
    fn read<R: ReadAt>(
        &self,
        vol: &mut R,
        progress: &ScanProgress,
        visit: &mut VisitChunk<'_>,
    ) -> Result<bool, String> {
        let mut buffer = ChunkBuffer::new(self.buffer_len);
        for &chunk in &self.chunks {
            if !progress.wait_while_paused() {
                return Ok(true);
            }
            Self::read_chunk(vol, chunk, &mut buffer)?;
            visit(chunk.first_record, buffer.bytes(chunk.len))?;
        }
        Ok(false)
    }

    #[cfg(windows)]
    fn read_ahead<R: ReadAt + Send>(
        &self,
        vol: &mut R,
        progress: &ScanProgress,
        visit: &mut VisitChunk<'_>,
    ) -> Result<bool, String> {
        use std::{sync::mpsc::sync_channel, thread};
        if self.chunks.is_empty() || !progress.wait_while_paused() {
            return Ok(progress.cancelled.load(Ordering::Relaxed));
        }
        thread::scope(|scope| {
            // Two aligned buffers move between the reader and parser. While one is being
            // parsed the other can be read. Dropping either channel wakes the reader on exit.
            let (free_tx, free_rx) = sync_channel(2);
            for _ in 0..2 {
                assert!(free_tx.send(ChunkBuffer::new(self.buffer_len)).is_ok());
            }
            let (ready_tx, ready_rx) = sync_channel(1);
            let reader = scope.spawn(move || {
                for &chunk in &self.chunks {
                    let Ok(mut buffer) = free_rx.recv() else {
                        return Ok(true);
                    };
                    if progress.cancelled.load(Ordering::Relaxed) {
                        return Ok(true);
                    }
                    Self::read_chunk(vol, chunk, &mut buffer)?;
                    if ready_tx.send((chunk, buffer)).is_err() {
                        return Ok(true);
                    }
                }
                Ok(false)
            });
            let parsed = (|| -> Result<bool, String> {
                for (chunk, mut buffer) in &ready_rx {
                    if !progress.wait_while_paused() {
                        return Ok(true);
                    }
                    visit(chunk.first_record, buffer.bytes(chunk.len))?;
                    let _ = free_tx.send(buffer);
                }
                Ok(false)
            })();
            drop(ready_rx);
            drop(free_tx);
            let read = reader
                .join()
                .unwrap_or_else(|_| Err("MFT reader failed".into()));
            if parsed? {
                Ok(true)
            } else {
                read
            }
        })
    }
}

const ATTR_STANDARD_INFORMATION: u32 = 0x10;
const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_REPARSE_POINT: u32 = 0xC0;
const ATTR_END: u32 = 0xFFFF_FFFF;
const MAX_ATTRIBUTE_LIST_BYTES: u64 = 256 << 10;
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

pub(crate) struct MftLayout {
    pub geometry: Geometry,
    pub valid_bytes: u64,
    pub runs: Vec<(Option<u64>, u64)>,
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
    let mut off = usize::from(u16_at(rec, 20).unwrap_or(u16::MAX));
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
    if off < 64 {
        return None;
    }
    let data = attr.get(off..)?;
    let mut runs = Vec::new();
    let (mut i, mut lcn) = (0usize, 0i64);
    loop {
        let header = *data.get(i)?;
        if header == 0 {
            return Some(runs);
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
        if count == 0 {
            return None;
        }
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
}

/// What one MFT record contributes to the tree.
#[derive(Default)]
struct RecordInfo {
    mtime: Option<i64>,
    logical: u64,
    allocated: u64,
    is_link: bool,
}

struct FileName<'a> {
    parent_ref: u64,
    raw: &'a [u8],
    mtime: i64,
    dos_only: bool,
}

fn parse_record<'a>(
    rec: &'a [u8],
    mut add_name: impl FnMut(FileName<'a>) -> Result<(), String>,
) -> Result<RecordInfo, String> {
    let mut info = RecordInfo::default();
    let mut fallback_time = None;
    let mut has_long_name = false;
    let mut short_name = None;
    for (ty, attr) in attributes(rec) {
        let non_resident = attr.get(8).copied().unwrap_or(0) != 0;
        let named = attr.get(9).copied().unwrap_or(0) != 0;
        match ty {
            ATTR_STANDARD_INFORMATION => {
                if let Some(v) = resident_value(attr) {
                    info.mtime = u64_at(v, 8).map(filetime_to_unix);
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
                if ns > 3 || raw.is_empty() {
                    continue;
                }
                let name = FileName {
                    parent_ref,
                    raw,
                    mtime: u64_at(v, 16).map_or(0, filetime_to_unix),
                    dos_only: ns == 2,
                };
                if name.dos_only {
                    short_name.get_or_insert(name);
                } else {
                    has_long_name = true;
                    fallback_time.get_or_insert(name.mtime);
                    add_name(name)?;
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
    if !has_long_name {
        if let Some(name) = short_name {
            fallback_time = Some(name.mtime);
            add_name(name)?;
        }
    }
    info.mtime = info.mtime.or(fallback_time);
    Ok(info)
}

/// One base record, indexed by file record number, regardless of how many names it has.
#[derive(Clone, Default)]
struct Entry {
    logical: u64,
    allocated: u64,
    mtime: i64,
    seq: u16,
    flags: u16,
    nlink: u16,
    is_link: bool,
    has_long_name: bool,
}

impl Entry {
    fn is_dir(&self) -> bool {
        self.flags & RECORD_IS_DIRECTORY != 0
    }

    fn matches_reference(&self, sequence: u16) -> bool {
        self.flags & RECORD_IN_USE != 0 && (sequence == 0 || self.seq == sequence)
    }
}

struct NameLink {
    child: u32,
    parent: u32,
    name_off: u32,
    next: u32,
    child_seq: u16,
    parent_seq: u16,
    name_len: u16,
    dos_only: bool,
}

fn save_name(
    child: u32,
    child_seq: u16,
    name: FileName<'_>,
    names: &mut String,
    links: &mut Vec<NameLink>,
) -> Result<(), String> {
    let parent = name.parent_ref & FRN_MASK;
    if parent == u64::from(child) || parent >= u64::from(u32::MAX) {
        return Ok(());
    }
    let start = names.len();
    let units = name
        .raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]));
    names.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')));
    let filename = &names[start..];
    if matches!(filename, "." | "..")
        || filename.contains(['/', '\0'])
        || (cfg!(windows) && filename.contains(['\\', ':']))
    {
        names.truncate(start);
        return Ok(());
    }
    let name_off = u32::try_from(start).map_err(|_| "MFT name arena is too large")?;
    let name_len = filename.len() as u16; // FILE_NAME holds at most 255 UTF-16 code units.
    links.push(NameLink {
        child,
        parent: parent as u32,
        name_off,
        next: NO_LINK,
        child_seq,
        parent_seq: (name.parent_ref >> 48) as u16,
        name_len,
        dos_only: name.dos_only,
    });
    Ok(())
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
    scan_volume_with_excludes(
        vol,
        root_path,
        target,
        dev,
        progress,
        &ExcludeSet::default(),
    )
}

pub(crate) fn scan_volume_with_excludes<R: ReadAt>(
    vol: &mut R,
    root_path: PathBuf,
    target: u64,
    dev: u64,
    progress: &ScanProgress,
    exclude: &ExcludeSet,
) -> Result<TreeStore, String> {
    let layout = read_mft_layout(vol)?;
    scan_mft(vol, layout, root_path, target, dev, progress, exclude)
}

pub(crate) fn read_mft_layout<R: ReadAt>(vol: &mut R) -> Result<MftLayout, String> {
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
    let mut rec0 = vec![0; rs];
    if !vol.read_at(mft_start, &mut rec0) {
        return Err("MFT not readable".into());
    }
    if rec0.get(0..4) != Some(b"FILE") || !apply_fixup(&mut rec0) {
        return Err("MFT record 0 damaged".into());
    }
    let data = unnamed_data_extent(&rec0, 0).ok_or("MFT data attribute missing")?;
    let valid_bytes = u64_at(data, 56).ok_or("MFT data does not have a size")?;
    let (runs, covered_vcn) = decode_extent(data, 0).ok_or("invalid MFT data runs")?;
    if runs.first().and_then(|run| run.0) != Some(geo.mft_lcn) {
        return Err("MFT data runs disagree with the boot sector".into());
    }
    let mut layout = MftLayout {
        geometry: geo,
        valid_bytes,
        runs,
    };
    if covered_vcn < valid_bytes.div_ceil(geo.cluster) {
        extend_mft_runs(vol, &rec0, &mut layout, covered_vcn)?;
    }
    Ok(layout)
}

fn unnamed_data_extent(record: &[u8], lowest_vcn: u64) -> Option<&[u8]> {
    attributes(record).find_map(|(ty, attr)| {
        (ty == ATTR_DATA
            && attr.get(8..10) == Some(&[1, 0])
            && u64_at(attr, 16) == Some(lowest_vcn))
        .then_some(attr)
    })
}

fn decode_extent(attr: &[u8], lowest_vcn: u64) -> Option<(Vec<(Option<u64>, u64)>, u64)> {
    let runs = data_runs(attr)?;
    let end = runs
        .iter()
        .try_fold(lowest_vcn, |vcn, &(_, count)| vcn.checked_add(count))?;
    let expected_end = u64_at(attr, 24)?.checked_add(1)?;
    (end > lowest_vcn && end == expected_end).then_some((runs, end))
}

fn read_run_range(
    vol: &mut impl ReadAt,
    runs: &[(Option<u64>, u64)],
    cluster_size: u64,
    mut offset: u64,
    mut output: &mut [u8],
) -> Option<()> {
    for &(lcn, clusters) in runs {
        let bytes = clusters.checked_mul(cluster_size)?;
        if offset >= bytes {
            offset -= bytes;
            continue;
        }
        let read_len = (bytes - offset).min(output.len() as u64) as usize;
        let start = lcn?.checked_mul(cluster_size)?.checked_add(offset)?;
        if !vol.read_at(start, &mut output[..read_len]) {
            return None;
        }
        output = &mut output[read_len..];
        if output.is_empty() {
            return Some(());
        }
        offset = 0;
    }
    None
}

fn read_attribute_list<'a>(
    vol: &mut impl ReadAt,
    base: &'a [u8],
    cluster_size: u64,
) -> Option<std::borrow::Cow<'a, [u8]>> {
    use std::borrow::Cow;

    let (_, attr) = attributes(base).find(|&(ty, _)| ty == ATTR_ATTRIBUTE_LIST)?;
    if let Some(value) = resident_value(attr) {
        return Some(Cow::Borrowed(value));
    }
    let len = u64_at(attr, 48)?;
    if attr.get(8..10) != Some(&[1, 0])
        || u64_at(attr, 16)? != 0
        || len == 0
        || len > MAX_ATTRIBUTE_LIST_BYTES
        || u64_at(attr, 56)? < len
    {
        return None;
    }
    let (runs, _) = decode_extent(attr, 0)?;
    let mut value = vec![0; len as usize];
    read_run_range(vol, &runs, cluster_size, 0, &mut value)?;
    Some(Cow::Owned(value))
}

fn extend_mft_runs(
    vol: &mut impl ReadAt,
    base: &[u8],
    layout: &mut MftLayout,
    mut covered_vcn: u64,
) -> Result<(), String> {
    let geo = layout.geometry;
    let list =
        read_attribute_list(vol, base, geo.cluster).ok_or("MFT attribute list unavailable")?;
    let mut entries = list.as_ref();
    let mut record = vec![0; geo.record_size];
    let base_reference = u64::from(u16_at(base, 16).ok_or("MFT base sequence missing")?) << 48;
    let required_vcn = layout.valid_bytes.div_ceil(geo.cluster);
    while covered_vcn < required_vcn {
        let len = usize::from(u16_at(entries, 4).ok_or("incomplete MFT attribute list")?);
        if len < 26 || !len.is_multiple_of(8) || len > entries.len() {
            return Err("invalid MFT attribute list entry".into());
        }
        let (entry, rest) = entries.split_at(len);
        entries = rest;
        if u32_at(entry, 0) != Some(ATTR_DATA) || entry[6] != 0 {
            continue;
        }
        let vcn = u64_at(entry, 8).unwrap();
        if vcn == 0 {
            continue; // already loaded from record zero
        }
        if vcn != covered_vcn {
            return Err("MFT extent list is out of order or has a gap".into());
        }
        let reference = u64_at(entry, 16).unwrap();
        let offset = (reference & FRN_MASK)
            .checked_mul(geo.record_size as u64)
            .filter(|&offset| offset != 0 && offset < layout.valid_bytes)
            .ok_or("MFT extension record is out of range")?;
        // A table's extension records must be reachable through the extents already read.
        read_run_range(vol, &layout.runs, geo.cluster, offset, &mut record)
            .ok_or("MFT extension record is not readable from the known extents")?;
        if record.get(..4) != Some(b"FILE")
            || u16_at(&record, 16) != Some((reference >> 48) as u16)
            || u64_at(&record, 32) != Some(base_reference)
            || u16_at(&record, 22).unwrap_or(0) & RECORD_IN_USE == 0
            || !apply_fixup(&mut record)
        {
            return Err("MFT extension record damaged or stale".into());
        }
        let attr = unnamed_data_extent(&record, vcn).ok_or("MFT extension data missing")?;
        let (more, end) = decode_extent(attr, vcn).ok_or("invalid MFT extension runs")?;
        layout.runs.extend(more);
        covered_vcn = end;
    }
    Ok(())
}

pub(crate) fn scan_mft<R: ReadAt>(
    vol: &mut R,
    layout: MftLayout,
    root_path: PathBuf,
    target: u64,
    dev: u64,
    progress: &ScanProgress,
    exclude: &ExcludeSet,
) -> Result<TreeStore, String> {
    scan_mft_using(
        layout,
        root_path,
        target,
        dev,
        progress,
        exclude,
        |plan, visit| plan.read(vol, progress, visit),
    )
}

#[cfg(windows)]
pub(crate) fn scan_mft_prefetched<R: ReadAt + Send>(
    vol: &mut R,
    layout: MftLayout,
    root_path: PathBuf,
    target: u64,
    dev: u64,
    progress: &ScanProgress,
    exclude: &ExcludeSet,
) -> Result<TreeStore, String> {
    scan_mft_using(
        layout,
        root_path,
        target,
        dev,
        progress,
        exclude,
        |plan, visit| {
            // A small table or a single logical CPU doesn't benefit from a second thread.
            if plan.chunks.len() >= 4
                && std::thread::available_parallelism().is_ok_and(|cpus| cpus.get() > 1)
            {
                plan.read_ahead(vol, progress, visit)
            } else {
                plan.read(vol, progress, visit)
            }
        },
    )
}

fn scan_mft_using(
    layout: MftLayout,
    root_path: PathBuf,
    target: u64,
    dev: u64,
    progress: &ScanProgress,
    exclude: &ExcludeSet,
    read: impl FnOnce(&MftReadPlan, &mut VisitChunk<'_>) -> Result<bool, String>,
) -> Result<TreeStore, String> {
    let geo = layout.geometry;
    let rs = geo.record_size;
    let total_records = layout.valid_bytes / rs as u64;
    if total_records == 0 || total_records >= u64::from(u32::MAX) {
        return Err("implausible MFT size".into());
    }
    let plan = MftReadPlan::new(&layout, total_records)?;
    let records = total_records as usize;
    let mut entries = Vec::<Entry>::new();
    entries
        .try_reserve_exact(records)
        .map_err(|_| "MFT record index is too large")?;
    entries.resize_with(records, Entry::default);
    let estimated = records.min(1_000_000);
    let mut names = String::with_capacity(estimated * 16);
    let mut links = Vec::<NameLink>::with_capacity(estimated);
    let mut extensions = Vec::new();
    let stopped = read(&plan, &mut |first_record, buf| {
        let (mut files, mut dirs, mut bytes, mut logical) = (0u64, 0u64, 0u64, 0u64);
        for (index, rec) in buf.chunks_exact_mut(rs).enumerate() {
            let this = first_record + index as u64;
            if rec.get(0..4) != Some(b"FILE") {
                continue;
            }
            let flags = u16_at(rec, 22).unwrap_or(0);
            if flags & RECORD_IN_USE == 0 || !apply_fixup(rec) {
                continue;
            }
            let base_ref = u64_at(rec, 32).unwrap_or(0);
            let seq = u16_at(rec, 16).unwrap_or(0);
            let owner = if base_ref == 0 {
                this
            } else {
                base_ref & FRN_MASK
            };
            if owner >= total_records || (owner < RESERVED_RECORDS && owner != ROOT_FRN) {
                continue;
            }
            let owner_seq = if base_ref == 0 {
                seq
            } else {
                (base_ref >> 48) as u16
            };
            let info = parse_record(rec, |name| {
                save_name(owner as u32, owner_seq, name, &mut names, &mut links)
            })?;
            if base_ref != 0 {
                if info.logical > 0 || info.allocated > 0 || info.is_link {
                    extensions.push((owner as usize, owner_seq, info));
                }
                continue;
            }
            let is_dir = flags & RECORD_IS_DIRECTORY != 0;
            if is_dir {
                dirs += 1;
            } else {
                files += 1;
                bytes = bytes.saturating_add(info.allocated);
                logical = logical.saturating_add(info.logical);
            }
            entries[this as usize] = Entry {
                logical: info.logical,
                allocated: info.allocated,
                mtime: info.mtime.unwrap_or(0),
                seq,
                flags,
                nlink: u16_at(rec, 18).unwrap_or(1),
                is_link: info.is_link,
                has_long_name: false,
            };
        }
        progress.files.fetch_add(files, Ordering::Relaxed);
        progress.dirs.fetch_add(dirs, Ordering::Relaxed);
        progress.allocated_bytes.fetch_add(bytes, Ordering::Relaxed);
        progress.logical_bytes.fetch_add(logical, Ordering::Relaxed);
        Ok(())
    })?;

    for (base, seq, info) in extensions {
        let entry = &mut entries[base];
        if entry.matches_reference(seq) {
            entry.is_link |= info.is_link;
            entry.logical = entry.logical.saturating_add(info.logical);
            entry.allocated = entry.allocated.saturating_add(info.allocated);
        }
    }

    let parent_matches = |link: &NameLink, entries: &[Entry]| {
        entries.get(link.parent as usize).is_some_and(|parent| {
            parent.is_dir() && !parent.is_link && parent.matches_reference(link.parent_seq)
        })
    };
    if links.iter().any(|link| link.dos_only) {
        for link in &links {
            if !link.dos_only && parent_matches(link, &entries) {
                let entry = &mut entries[link.child as usize];
                entry.has_long_name |= entry.matches_reference(link.child_seq);
            }
        }
    }

    // Link children by parent record number in linear time. NTFS sequence numbers make
    // stale references to reused parent or base records harmless.
    let mut first_child = vec![NO_LINK; records];
    let mut edges = 0usize;
    for (i, link) in links.iter_mut().enumerate().rev() {
        let entry = &entries[link.child as usize];
        if entry.matches_reference(link.child_seq)
            && !(link.dos_only && entry.has_long_name)
            && parent_matches(link, &entries)
        {
            let i = u32::try_from(i)
                .ok()
                .filter(|&i| i != NO_LINK)
                .ok_or("too many MFT name links")?;
            link.next = std::mem::replace(&mut first_child[link.parent as usize], i);
            edges += 1;
        }
    }

    let target = usize::try_from(target).map_err(|_| "invalid MFT start folder")?;
    let root = entries
        .get(target)
        .filter(|root| root.is_dir() && root.matches_reference(0))
        .ok_or("start folder not in the MFT")?;
    let mut queue = std::collections::VecDeque::from([(
        NodeId::ROOT,
        target,
        (!exclude.is_empty()).then(|| root_path.clone()),
    )]);
    let mut store = TreeStore::with_capacity(root_path, 0, root.mtime, (edges + 1).max(1024));
    let mut visited = vec![false; records];
    let (mut all_files, mut all_dirs, mut all_bytes, mut all_logical) = (0u64, 0u64, 0u64, 0u64);
    while let Some((node, dir, path)) = queue.pop_front() {
        if !stopped && !progress.wait_while_paused() {
            break;
        }
        if std::mem::replace(&mut visited[dir], true) {
            continue; // never walk a folder twice, even in a damaged MFT
        }
        let (mut lg, mut al, mut fi, mut di) = (0u64, 0u64, 0i64, 0i64);
        let mut next = first_child[dir];
        while next != NO_LINK {
            let link = &links[next as usize];
            next = link.next;
            let child = link.child as usize;
            let e = &entries[child];
            let is_dir = e.is_dir() && !e.is_link;
            let start = link.name_off as usize;
            let name = &names[start..start + usize::from(link.name_len)];
            let added = store.add_entry_unpropagated(
                node,
                EntrySpec {
                    name: name.as_bytes(),
                    is_dir,
                    is_symlink: e.is_link,
                    has_error: false,
                    logical_size: if e.is_dir() { 0 } else { e.logical },
                    allocated_size: if e.is_dir() { 0 } else { e.allocated },
                    mtime_secs: e.mtime,
                    dev,
                    ino: (u64::from(e.seq) << 48) | u64::from(link.child),
                    nlink: u64::from(e.nlink),
                },
            );
            lg = lg.saturating_add(added.counted_logical);
            al = al.saturating_add(added.counted_allocated);
            fi += i64::from(added.counted_files);
            di += i64::from(added.counted_dirs);
            if is_dir {
                let path = path.as_ref().map(|parent| parent.join(name));
                if path.as_ref().is_some_and(|p| exclude.matches(p)) {
                    store.mark_excluded(added.id);
                } else {
                    queue.push_back((added.id, child, path));
                }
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
    progress
        .dirs_discovered
        .store(all_dirs + 1, Ordering::Relaxed);
    progress
        .dirs_completed
        .store(all_dirs + 1, Ordering::Relaxed);
    Ok(store)
}

#[cfg(test)]
mod image_tests {
    use super::*;
    use std::io::{Cursor, Read, Seek, SeekFrom};

    const RECORD_SIZE: usize = 1024;
    const SEQUENCE: u16 = 7;

    #[test]
    fn read_plan_keeps_record_numbers_across_fragmented_and_sparse_extents() {
        let layout = MftLayout {
            geometry: Geometry {
                cluster: 4096,
                record_size: RECORD_SIZE,
                mft_lcn: 1000,
            },
            valid_bytes: 4111 * RECORD_SIZE as u64,
            runs: vec![(Some(1000), 1025), (None, 2), (Some(5), 1)],
        };
        let plan = MftReadPlan::new(&layout, 4111).unwrap();
        let chunks: Vec<_> = plan
            .chunks
            .iter()
            .map(|chunk| (chunk.first_record, chunk.offset, chunk.len))
            .collect();
        assert_eq!(
            chunks,
            [
                (0, 1000 * 4096, CHUNK_BYTES),
                (4096, 2024 * 4096, 4096),
                (4108, 5 * 4096, 3 * RECORD_SIZE),
            ]
        );
        assert!(MftReadPlan::new(&layout, 4113).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn prefetch_shuts_down_on_cancellation_and_read_errors() {
        struct TestVolume {
            fail_at: Option<u64>,
        }
        impl ReadAt for TestVolume {
            fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> bool {
                if self.fail_at == Some(offset) {
                    return false;
                }
                buf.fill((offset / 4096) as u8);
                true
            }
        }

        let plan = MftReadPlan {
            buffer_len: 4096,
            chunks: (0..5)
                .map(|i| MftChunk {
                    first_record: i * 4,
                    offset: i * 4096,
                    len: 4096,
                })
                .collect(),
        };
        let progress = ScanProgress::default();
        let mut seen = Vec::new();
        let mut volume = TestVolume {
            fail_at: Some(4096),
        };
        let error = plan
            .read_ahead(&mut volume, &progress, &mut |first, data| {
                seen.push((first, data[0]));
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error, "MFT read error");
        assert_eq!(seen, [(0, 0)]);

        volume.fail_at = None;
        let stopped = plan
            .read_ahead(&mut volume, &progress, &mut |first, data| {
                seen.push((first, data[0]));
                progress.cancel();
                Ok(())
            })
            .unwrap();
        assert!(stopped);
        assert_eq!(seen, [(0, 0), (0, 0)]);
    }

    impl ReadAt for Cursor<Vec<u8>> {
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> bool {
            self.seek(SeekFrom::Start(offset)).is_ok() && self.read_exact(buf).is_ok()
        }
    }

    fn resident(record: &mut [u8], offset: usize, ty: u32, value: &[u8]) -> usize {
        let length = (24 + value.len()).next_multiple_of(8);
        record[offset..offset + 4].copy_from_slice(&ty.to_le_bytes());
        record[offset + 4..offset + 8].copy_from_slice(&(length as u32).to_le_bytes());
        record[offset + 16..offset + 20].copy_from_slice(&(value.len() as u32).to_le_bytes());
        record[offset + 20..offset + 22].copy_from_slice(&24u16.to_le_bytes());
        record[offset + 24..offset + 24 + value.len()].copy_from_slice(value);
        offset + length
    }

    fn file_record(
        image: &mut [u8],
        index: usize,
        flags: u16,
        link_count: u16,
        base: u64,
        names: &[(u64, u8, &str)],
        data: &[u8],
    ) {
        let record = &mut image[index * RECORD_SIZE..(index + 1) * RECORD_SIZE];
        record[..4].copy_from_slice(b"FILE");
        record[4..6].copy_from_slice(&48u16.to_le_bytes()); // Update sequence array.
        record[6..8].copy_from_slice(&3u16.to_le_bytes());
        record[16..18].copy_from_slice(&SEQUENCE.to_le_bytes());
        record[18..20].copy_from_slice(&link_count.to_le_bytes());
        record[20..22].copy_from_slice(&56u16.to_le_bytes());
        record[22..24].copy_from_slice(&(RECORD_IN_USE | flags).to_le_bytes());
        record[32..40].copy_from_slice(&base.to_le_bytes());
        let mut offset = 56;
        for &(parent, namespace, name) in names {
            let mut value = vec![0; 66];
            value[..8].copy_from_slice(&parent.to_le_bytes());
            value[64] = name.encode_utf16().count() as u8;
            value[65] = namespace;
            for unit in name.encode_utf16() {
                value.extend(unit.to_le_bytes());
            }
            offset = resident(record, offset, ATTR_FILE_NAME, &value);
        }
        if !data.is_empty() {
            offset = resident(record, offset, ATTR_DATA, data);
        }
        record[offset..offset + 4].copy_from_slice(&ATTR_END.to_le_bytes());
        for (i, end) in [510, 1022].into_iter().enumerate() {
            let original = [record[end], record[end + 1]];
            record[50 + 2 * i..52 + 2 * i].copy_from_slice(&original);
            record[end..end + 2].copy_from_slice(&[0xA5, 0x5A]);
        }
        record[48..50].copy_from_slice(&[0xA5, 0x5A]);
    }

    fn nonresident_extent(
        record: &mut [u8],
        offset: usize,
        ty: u32,
        lowest_vcn: u64,
        clusters: u8,
        lcn: u8,
        data_size: u64,
    ) -> usize {
        let attr = &mut record[offset..offset + 72];
        attr[..4].copy_from_slice(&ty.to_le_bytes());
        attr[4..8].copy_from_slice(&72u32.to_le_bytes());
        attr[8] = 1;
        attr[16..24].copy_from_slice(&lowest_vcn.to_le_bytes());
        attr[24..32].copy_from_slice(&(lowest_vcn + u64::from(clusters) - 1).to_le_bytes());
        attr[32..34].copy_from_slice(&64u16.to_le_bytes());
        attr[48..56].copy_from_slice(&data_size.to_le_bytes());
        attr[56..64].copy_from_slice(&data_size.to_le_bytes());
        attr[64..68].copy_from_slice(&[0x11, clusters, lcn, 0]);
        offset + attr.len()
    }

    #[test]
    fn boot_fallback_follows_fragmented_mft_attribute_lists() {
        const CLUSTER: usize = 4096;
        const RECORDS_PER_CLUSTER: usize = CLUSTER / RECORD_SIZE;
        let reference = |index: u64| index | (u64::from(SEQUENCE) << 48);

        for nonresident_list in [false, true] {
            let mut image = vec![0; 64 * CLUSTER];
            image[3..11].copy_from_slice(b"NTFS    ");
            image[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
            image[0x0D] = 8;
            image[0x30..0x38].copy_from_slice(&8u64.to_le_bytes());
            image[0x40] = (-10i8) as u8;

            let base_index = 8 * RECORDS_PER_CLUSTER;
            file_record(&mut image, base_index, 0, 1, 0, &[], &[]);
            file_record(
                &mut image,
                base_index + ROOT_FRN as usize,
                RECORD_IS_DIRECTORY,
                1,
                0,
                &[(reference(ROOT_FRN), 1, ".")],
                &[],
            );
            let mut list = [0; 96];
            for (entry, (vcn, frn)) in list.chunks_exact_mut(32).zip([(0u64, 0), (5, 16), (7, 24)])
            {
                entry[..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
                entry[4..6].copy_from_slice(&32u16.to_le_bytes());
                entry[8..16].copy_from_slice(&vcn.to_le_bytes());
                entry[16..24].copy_from_slice(&reference(frn).to_le_bytes());
            }
            if nonresident_list {
                image[48 * CLUSTER..48 * CLUSTER + list.len()].copy_from_slice(&list);
            }
            let base = &mut image[8 * CLUSTER..8 * CLUSTER + RECORD_SIZE];
            let list_end = if nonresident_list {
                nonresident_extent(base, 56, ATTR_ATTRIBUTE_LIST, 0, 1, 48, list.len() as u64)
            } else {
                resident(base, 56, ATTR_ATTRIBUTE_LIST, &list)
            };
            let end = nonresident_extent(
                base,
                list_end,
                ATTR_DATA,
                0,
                5,
                8,
                (32 * RECORD_SIZE) as u64,
            );
            base[end..end + 4].copy_from_slice(&ATTR_END.to_le_bytes());

            // The first extension belongs to the base run. The second can only be loaded
            // once the reader has mapped the first extension's runs.
            let later_record = 33 * RECORDS_PER_CLUSTER;
            for (index, vcn, clusters, lcn) in
                [(base_index + 16, 5, 2, 32), (later_record, 7, 1, 28)]
            {
                file_record(&mut image, index, 0, 0, reference(0), &[], &[]);
                let record = &mut image[index * RECORD_SIZE..(index + 1) * RECORD_SIZE];
                let end = nonresident_extent(record, 56, ATTR_DATA, vcn, clusters, lcn, 0);
                record[end..end + 4].copy_from_slice(&ATTR_END.to_le_bytes());
            }
            file_record(
                &mut image,
                28 * RECORDS_PER_CLUSTER + 1,
                0,
                1,
                0,
                &[(reference(ROOT_FRN), 1, "fragment.txt")],
                b"NTFS",
            );

            let mut volume = Cursor::new(image);
            let layout = read_mft_layout(&mut volume).unwrap();
            assert_eq!(
                layout.runs,
                vec![(Some(8), 5), (Some(32), 2), (Some(28), 1)]
            );
            let tree = scan_volume(
                &mut volume,
                PathBuf::from("scan-root"),
                ROOT_FRN,
                1,
                &ScanProgress::default(),
            )
            .unwrap();
            let child = tree.children(NodeId::ROOT).next().unwrap();
            assert_eq!(tree.name_bytes(child), b"fragment.txt");
            assert_eq!(tree.live_nodes(), 2);
            assert_eq!(tree.root().logical_size, 4);

            volume.get_mut()[later_record * RECORD_SIZE + 16] ^= 1;
            assert!(read_mft_layout(&mut volume).is_err());
        }
    }

    #[test]
    fn table_scan_keeps_hardlink_names_respects_excludes_and_checks_sequence_numbers() {
        use dirsize_core::exclude::{ExcludeEntry, ExcludeKind};

        let reference = |index: u64| index | (u64::from(SEQUENCE) << 48);
        let root = reference(ROOT_FRN);
        let mut image = vec![0; 64 * RECORD_SIZE];
        file_record(
            &mut image,
            ROOT_FRN as usize,
            RECORD_IS_DIRECTORY,
            1,
            0,
            &[(root, 1, ".")],
            &[],
        );
        file_record(
            &mut image,
            24,
            RECORD_IS_DIRECTORY,
            1,
            0,
            &[(root, 1, "skip")],
            &[],
        );
        file_record(
            &mut image,
            25,
            0,
            3,
            0,
            &[
                (root, 1, "alpha.txt"),
                (root, 2, "ALPHA~1.TXT"),
                (reference(24), 1, "third.txt"),
            ],
            b"1234567",
        );
        file_record(
            &mut image,
            26,
            0,
            0,
            reference(25),
            &[(root, 1, "beta.txt")],
            &[],
        );
        file_record(
            &mut image,
            27,
            0,
            1,
            0,
            &[(reference(24), 1, "ignored.bin")],
            b"ignored",
        );
        file_record(
            &mut image,
            28,
            0,
            0,
            reference(25) ^ (1 << 48),
            &[(root, 1, "stale.txt")],
            b"stale",
        );
        file_record(
            &mut image,
            29,
            0,
            1,
            0,
            &[(root ^ (1 << 48), 1, "stale-parent.txt")],
            b"stale",
        );

        let rule = ExcludeEntry::new(ExcludeKind::Manual, "skip").unwrap();
        let progress = ScanProgress::default();
        let scanned = scan_mft(
            &mut Cursor::new(image),
            MftLayout {
                geometry: Geometry {
                    cluster: 4096,
                    record_size: RECORD_SIZE,
                    mft_lcn: 0,
                },
                valid_bytes: 64 * RECORD_SIZE as u64,
                runs: vec![(Some(0), 16)],
            },
            PathBuf::from("scan-root"),
            ROOT_FRN,
            1,
            &progress,
            &ExcludeSet::new([&rule]),
        )
        .unwrap();
        let mut names: Vec<_> = scanned
            .children(NodeId::ROOT)
            .map(|id| scanned.name_bytes(id))
            .collect();
        names.sort_unstable();
        assert_eq!(names, [b"alpha.txt".as_slice(), b"beta.txt", b"skip"]);
        assert_eq!(scanned.live_nodes(), 4);
        assert_eq!(scanned.excluded_count(), 1);
        assert_eq!(scanned.root().logical_size, 7);
        assert_eq!(scanned.root().allocated_size, 0);
    }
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
