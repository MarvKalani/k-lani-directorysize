//! Native Windows backend: `FindFirstFileExW(FindExInfoBasic, FIND_FIRST_EX_LARGE_FETCH)`.
//!
//! The directory listing already carries size, timestamps and attributes of every entry, so this
//! backend never opens a file. The portable `std::fs` backend calls `symlink_metadata` per entry,
//! which on Windows is a `CreateFileW` + `GetFileInformationByHandle` (and an antivirus hook) for
//! every single file — that is what made scans of `C:\` slow.

use crate::backend::{BatchEntry, DirBatch, FsBackend, RootMeta, WorkerScanner};
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

const FIND_EX_INFO_BASIC: i32 = 1;
const FIND_EX_SEARCH_NAME_MATCH: i32 = 0;
const FIND_FIRST_EX_LARGE_FETCH: u32 = 2;
const INVALID_HANDLE_VALUE: isize = -1;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_NO_MORE_FILES: u32 = 18;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x4_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
/// Cloud placeholders (OneDrive "files on demand"): listed, but not stored on this disk.
const CLOUD_ONLY: u32 =
    FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
/// Seconds between 1601-01-01 (FILETIME epoch) and 1970-01-01.
const FILETIME_UNIX_OFFSET_SECS: i64 = 11_644_473_600;

#[repr(C)]
#[derive(Copy, Clone)]
struct FileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
struct Win32FindDataW {
    file_attributes: u32,
    creation_time: FileTime,
    last_access_time: FileTime,
    last_write_time: FileTime,
    file_size_high: u32,
    file_size_low: u32,
    reserved0: u32,
    reserved1: u32,
    file_name: [u16; 260],
    alternate_file_name: [u16; 14],
}

#[link(name = "kernel32")]
extern "system" {
    fn FindFirstFileExW(
        file_name: *const u16,
        info_level: i32,
        find_data: *mut Win32FindDataW,
        search_op: i32,
        search_filter: *mut c_void,
        additional_flags: u32,
    ) -> isize;
    fn FindNextFileW(find_file: isize, find_data: *mut Win32FindDataW) -> i32;
    fn FindClose(find_file: isize) -> i32;
    fn GetLastError() -> u32;
    fn GetDiskFreeSpaceW(
        root: *const u16,
        sectors_per_cluster: *mut u32,
        bytes_per_sector: *mut u32,
        free_clusters: *mut u32,
        total_clusters: *mut u32,
    ) -> i32;
}

/// `C:\…` → `b'C'` (also behind a `\\?\` prefix); `None` for UNC paths.
pub(crate) fn drive_letter_upper(path: &Path) -> Option<u8> {
    let s = path.to_str()?;
    let b = s.strip_prefix(r"\\?\").unwrap_or(s).as_bytes();
    (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic()).then(|| b[0].to_ascii_uppercase())
}

/// Volume id for the "stay on one drive" rule (drive letter; 0 for UNC shares).
fn drive_dev(path: &Path) -> u64 {
    drive_letter_upper(path).map_or(0, u64::from)
}

fn cluster_size(drive: u8) -> Option<u64> {
    let root: Vec<u16> = format!("{}:\\", drive as char)
        .encode_utf16()
        .chain([0])
        .collect();
    let (mut spc, mut bps, mut free, mut total) = (0u32, 0u32, 0u32, 0u32);
    // SAFETY: NUL-terminated path, out-pointers to locals.
    let ok = unsafe { GetDiskFreeSpaceW(root.as_ptr(), &mut spc, &mut bps, &mut free, &mut total) };
    (ok != 0 && spc > 0 && bps > 0).then(|| u64::from(spc) * u64::from(bps))
}

/// Space a file of `size` bytes takes on disk (whole clusters), like Explorer's "Size on disk".
pub(crate) fn round_up_cluster(size: u64, cluster: u64) -> u64 {
    let c = cluster.max(512);
    size.div_ceil(c).saturating_mul(c)
}

pub struct WindowsFindBackend;

impl FsBackend for WindowsFindBackend {
    fn name(&self) -> &'static str {
        "windows-findfirstfileex"
    }

    fn stat_root(&self, path: &Path) -> Result<RootMeta, String> {
        let mut meta = crate::backend::portable::PortableStdBackend.stat_root(path)?;
        meta.dev = drive_dev(path);
        Ok(meta)
    }

    fn new_worker(&self) -> Box<dyn WorkerScanner> {
        Box::new(WindowsWorker {
            pattern: Vec::with_capacity(512),
            name: String::with_capacity(260),
            drive: 0,
            cluster: 4096,
        })
    }
}

struct WindowsWorker {
    pattern: Vec<u16>,
    name: String,
    /// Drive whose cluster size is cached in `cluster`.
    drive: u8,
    cluster: u64,
}

/// `C:\dir` → `C:\dir\*` as NUL-terminated UTF-16; long paths get the `\\?\` prefix.
fn search_pattern(dir: &Path, out: &mut Vec<u16>) {
    out.clear();
    let wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    let is_verbatim = wide.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]);
    if wide.len() >= 240 && !is_verbatim {
        let is_unc = wide.starts_with(&[b'\\' as u16, b'\\' as u16]);
        if is_unc {
            out.extend("\\\\?\\UNC\\".encode_utf16());
            out.extend(
                wide[2..]
                    .iter()
                    .map(|&c| if c == b'/' as u16 { b'\\' as u16 } else { c }),
            );
        } else {
            out.extend("\\\\?\\".encode_utf16());
            out.extend(
                wide.iter()
                    .map(|&c| if c == b'/' as u16 { b'\\' as u16 } else { c }),
            );
        }
    } else {
        out.extend_from_slice(&wide);
    }
    if !matches!(out.last(), Some(&c) if c == b'\\' as u16 || c == b'/' as u16) {
        out.push(b'\\' as u16);
    }
    out.push(b'*' as u16);
    out.push(0);
}

fn filetime_to_unix(ft: FileTime) -> i64 {
    let ticks = ((ft.high as u64) << 32) | ft.low as u64;
    if ticks == 0 {
        return 0;
    }
    (ticks / 10_000_000) as i64 - FILETIME_UNIX_OFFSET_SECS
}

impl WindowsWorker {
    fn push_entry(&mut self, data: &Win32FindDataW, dev: u64, out: &mut DirBatch) {
        let len = data
            .file_name
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(data.file_name.len());
        let name = &data.file_name[..len];
        // Skip `.` and `..`
        if name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16] {
            return;
        }
        self.name.clear();
        self.name
            .extend(char::decode_utf16(name.iter().copied()).map(|r| r.unwrap_or('\u{FFFD}')));

        let attrs = data.file_attributes;
        let reparse = attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        // Same rule as `std::fs::FileType::is_symlink` on Windows: symlinks and junctions /
        // volume mount points are links (never followed); other reparse points (OneDrive
        // placeholders, dedup) are ordinary files and folders.
        let is_symlink = reparse
            && matches!(
                data.reserved0,
                IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT
            );
        let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0 && !is_symlink;
        let size = ((data.file_size_high as u64) << 32) | data.file_size_low as u64;
        let logical = if is_dir { 0 } else { size };
        let allocated = if attrs & CLOUD_ONLY != 0 {
            0
        } else {
            round_up_cluster(logical, self.cluster)
        };

        out.push(
            self.name.as_bytes(),
            BatchEntry {
                name_offset: 0,
                name_len: 0,
                is_dir,
                is_symlink,
                has_error: false,
                logical_size: logical,
                allocated_size: allocated,
                mtime_secs: filetime_to_unix(data.last_write_time),
                dev,
                ino: 0,
                nlink: 1,
            },
        );
    }
}

impl WorkerScanner for WindowsWorker {
    fn scan_dir(
        &mut self,
        dir_path: &Path,
        _root_dev: Option<u64>,
        _skip_pseudo_fs: bool,
        out: &mut DirBatch,
    ) {
        out.clear();
        let dev = drive_dev(dir_path);
        if let Some(d) = drive_letter_upper(dir_path).filter(|&d| d != self.drive) {
            self.drive = d;
            self.cluster = cluster_size(d).unwrap_or(4096);
        }
        search_pattern(dir_path, &mut self.pattern);
        // SAFETY: zeroed POD struct; the pattern is NUL-terminated and outlives the call.
        let mut data: Win32FindDataW = unsafe { std::mem::zeroed() };
        let handle = unsafe {
            FindFirstFileExW(
                self.pattern.as_ptr(),
                FIND_EX_INFO_BASIC,
                &mut data,
                FIND_EX_SEARCH_NAME_MATCH,
                std::ptr::null_mut(),
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let code = unsafe { GetLastError() };
            // An empty drive root has no `.` entry and reports "file not found".
            if code != ERROR_FILE_NOT_FOUND {
                out.record_error(
                    dir_path.to_path_buf(),
                    std::io::Error::from_raw_os_error(code as i32).to_string(),
                );
            }
            return;
        }
        loop {
            self.push_entry(&data, dev, out);
            // SAFETY: valid handle from FindFirstFileExW, closed below.
            if unsafe { FindNextFileW(handle, &mut data) } == 0 {
                let code = unsafe { GetLastError() };
                if code != ERROR_NO_MORE_FILES {
                    out.record_error(
                        dir_path.to_path_buf(),
                        std::io::Error::from_raw_os_error(code as i32).to_string(),
                    );
                }
                break;
            }
        }
        unsafe {
            FindClose(handle);
        }
    }
}

/// Whole-drive scans as administrator: read the NTFS master file table in one sequential pass
/// (seconds for millions of files). `None` without admin rights, on other file systems, for
/// folders below the drive root, or on any read problem: the caller then lists folder by folder.
pub(crate) fn try_mft_scan(
    path: &Path,
    progress: &crate::ScanProgress,
) -> Option<dirsize_core::TreeStore> {
    use std::os::windows::fs::OpenOptionsExt;
    let drive = drive_letter_upper(path)?;
    let s = path.to_str()?;
    let rest = s.strip_prefix(r"\\?\").unwrap_or(s);
    if !(rest.len() == 2 || (rest.len() == 3 && rest.ends_with(['\\', '/']))) {
        return None;
    }
    // Opening the raw volume only works with administrator rights.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0x7) // read | write | delete: the drive stays fully usable
        .open(format!(r"\\.\{}:", drive as char))
        .ok()?;
    let mut vol = AlignedVolume {
        file,
        bounce: Vec::new(),
    };
    crate::ntfs::scan_volume(
        &mut vol,
        path.to_path_buf(),
        crate::ntfs::ROOT_FRN,
        u64::from(drive),
        progress,
    )
    .ok()
}

/// Raw volume handles are unbuffered: every read must start and end on a sector boundary and
/// go into a sector-aligned buffer. Reads through a 4096-aligned bounce buffer (covers 512-byte
/// and 4K-sector disks) and copies out the requested part.
struct AlignedVolume {
    file: std::fs::File,
    bounce: Vec<u8>,
}

const VOLUME_ALIGN: u64 = 4096;

impl crate::ntfs::ReadAt for AlignedVolume {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> bool {
        use std::io::{Read, Seek, SeekFrom};
        let start = offset - offset % VOLUME_ALIGN;
        let Some(end) = offset
            .checked_add(buf.len() as u64)
            .map(|e| e.div_ceil(VOLUME_ALIGN) * VOLUME_ALIGN)
        else {
            return false;
        };
        let len = (end - start) as usize;
        let need = len + VOLUME_ALIGN as usize;
        if self.bounce.len() < need {
            self.bounce = vec![0u8; need];
        }
        let pad = self.bounce.as_ptr().align_offset(VOLUME_ALIGN as usize);
        let Some(window) = self.bounce.get_mut(pad..pad + len) else {
            return false;
        };
        if self.file.seek(SeekFrom::Start(start)).is_err() || self.file.read_exact(window).is_err()
        {
            return false;
        }
        let skip = (offset - start) as usize;
        buf.copy_from_slice(&window[skip..skip + buf.len()]);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_volume_reads_unaligned_ranges() {
        use crate::ntfs::ReadAt;
        let p = std::env::temp_dir().join(format!("k-dirsize-align-{}", std::process::id()));
        let data: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let mut v = AlignedVolume {
            file: std::fs::File::open(&p).unwrap(),
            bounce: Vec::new(),
        };
        for (off, len) in [
            (0usize, 512usize),
            (100, 1000),
            (4095, 2),
            (8192, 4096),
            (5000, 9000),
        ] {
            let mut b = vec![0u8; len];
            assert!(v.read_at(off as u64, &mut b));
            assert_eq!(b, data[off..off + len]);
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn pattern_and_filetime() {
        let mut p = Vec::new();
        search_pattern(Path::new("C:\\Users"), &mut p);
        assert_eq!(String::from_utf16_lossy(&p), "C:\\Users\\*\0");
        search_pattern(Path::new("C:\\"), &mut p);
        assert_eq!(String::from_utf16_lossy(&p), "C:\\*\0");
        let long = format!("C:\\{}", "a".repeat(300));
        search_pattern(Path::new(&long), &mut p);
        assert!(String::from_utf16_lossy(&p).starts_with("\\\\?\\C:\\aaa"));
        // 2024-01-01T00:00:00Z
        let ticks: u64 = (1_704_067_200 + 11_644_473_600) * 10_000_000;
        let ft = FileTime {
            low: ticks as u32,
            high: (ticks >> 32) as u32,
        };
        assert_eq!(filetime_to_unix(ft), 1_704_067_200);
    }

    #[test]
    fn scans_temp_tree_like_portable() {
        let base = std::env::temp_dir().join(format!("k-dirsize-win-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.txt"), vec![0u8; 1234]).unwrap();
        std::fs::write(base.join("sub").join("Übung.bin"), vec![0u8; 99]).unwrap();
        let mut w = WindowsFindBackend.new_worker();
        let mut b = DirBatch::default();
        w.scan_dir(&base, None, true, &mut b);
        let mut got: Vec<(String, bool, u64)> = b
            .entries
            .iter()
            .map(|e| {
                (
                    String::from_utf8_lossy(b.entry_name(e)).into_owned(),
                    e.is_dir,
                    e.logical_size,
                )
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![("a.txt".into(), false, 1234), ("sub".into(), true, 0)]
        );
        w.scan_dir(&base.join("sub"), None, true, &mut b);
        assert_eq!(b.entries.len(), 1);
        assert_eq!(b.entry_name(&b.entries[0]), "Übung.bin".as_bytes());
        let _ = std::fs::remove_dir_all(&base);
    }
}
