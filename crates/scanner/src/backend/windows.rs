//! Native Windows directory enumeration. The Win32 fallback uses a large fetch buffer.
//!
//! The directory listing already carries size, timestamps and attributes of every entry, so this
//! backend never opens a file. The portable `std::fs` backend calls `symlink_metadata` per entry,
//! which on Windows is a `CreateFileW` + `GetFileInformationByHandle` (and an antivirus hook) for
//! every single file — that is what made scans of `C:\` slow.

use crate::backend::{BatchEntry, DirBatch, FsBackend, RootMeta, WorkerScanner};
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, Prefix};

mod mft;
mod query;
pub(crate) use mft::scan as scan_mft;
pub use query::WindowsQueryBackend;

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
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter.to_ascii_uppercase()),
        _ => None,
    }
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
    ticks_to_unix((u64::from(ft.high) << 32) | u64::from(ft.low))
}

fn ticks_to_unix(ticks: u64) -> i64 {
    if ticks == 0 {
        return 0;
    }
    (ticks / 10_000_000) as i64 - FILETIME_UNIX_OFFSET_SECS
}

struct DirectoryEntry {
    attrs: u32,
    tag: u32,
    logical: u64,
    allocated: u64,
    mtime_secs: i64,
}

fn push_entry(
    out: &mut DirBatch,
    utf8: &mut String,
    name: &[u16],
    entry: DirectoryEntry,
    dev: u64,
) {
    if name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16] {
        return;
    }
    utf8.clear();
    utf8.extend(char::decode_utf16(name.iter().copied()).map(|r| r.unwrap_or('\u{FFFD}')));

    // Symlinks and junctions (including volume mounts) are listed without following them.
    // Other reparse points, such as OneDrive placeholders, remain normal files and folders.
    let is_symlink = entry.attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && matches!(
            entry.tag,
            IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT
        );
    let is_dir = entry.attrs & FILE_ATTRIBUTE_DIRECTORY != 0 && !is_symlink;
    out.push(
        utf8.as_bytes(),
        BatchEntry {
            name_offset: 0,
            name_len: 0,
            is_dir,
            is_symlink,
            has_error: false,
            logical_size: if is_dir { 0 } else { entry.logical },
            allocated_size: if is_dir || entry.attrs & CLOUD_ONLY != 0 {
                0
            } else {
                entry.allocated
            },
            mtime_secs: entry.mtime_secs,
            dev,
            ino: 0,
            nlink: 1,
        },
    );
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
                out.record_open_error(dir_path, &std::io::Error::from_raw_os_error(code as i32));
            }
            return;
        }
        loop {
            let end = data
                .file_name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(data.file_name.len());
            let logical = (u64::from(data.file_size_high) << 32) | u64::from(data.file_size_low);
            push_entry(
                out,
                &mut self.name,
                &data.file_name[..end],
                DirectoryEntry {
                    attrs: data.file_attributes,
                    tag: data.reserved0,
                    logical,
                    allocated: round_up_cluster(logical, self.cluster),
                    mtime_secs: filetime_to_unix(data.last_write_time),
                },
                dev,
            );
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

#[cfg(test)]
mod tests {
    use super::*;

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
