use super::{drive_dev, push_entry, ticks_to_unix, DirectoryEntry, WindowsFindBackend};
use crate::backend::{DirBatch, FsBackend, RootMeta, WorkerScanner};
use std::ffi::c_void;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::path::Path;

const FILE_LIST_DIRECTORY: u32 = 0x0001;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const SHARE_ALL: u32 = 7; // read, write and delete
const FILE_FULL_DIRECTORY_INFORMATION: u32 = 2;
const STATUS_NO_MORE_FILES: i32 = 0x8000_0006u32 as i32;
const STATUS_NO_SUCH_FILE: i32 = 0xC000_000Fu32 as i32;
const QUERY_BUFFER_SIZE: usize = 64 * 1024;
const NAME_OFFSET: usize = 68;

#[repr(C)]
struct IoStatusBlock {
    status_or_pointer: usize,
    information: usize,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryDirectoryFile(
        file: RawHandle,
        event: RawHandle,
        apc_routine: *mut c_void,
        apc_context: *mut c_void,
        io_status: *mut IoStatusBlock,
        file_information: *mut c_void,
        length: u32,
        file_information_class: u32,
        return_single_entry: u8,
        file_name: *const c_void,
        restart_scan: u8,
    ) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
}

pub struct WindowsQueryBackend;

impl FsBackend for WindowsQueryBackend {
    fn name(&self) -> &'static str {
        "windows-nt-directory"
    }

    fn stat_root(&self, path: &Path) -> Result<RootMeta, String> {
        WindowsFindBackend.stat_root(path)
    }

    fn new_worker(&self) -> Box<dyn WorkerScanner> {
        Box::new(QueryWorker::new())
    }
}

struct QueryWorker {
    buffer: Vec<u64>, // Windows aligns the records on 8-byte boundaries.
    name: String,
    fallback: Box<dyn WorkerScanner>,
}

impl WorkerScanner for QueryWorker {
    fn scan_dir(
        &mut self,
        path: &Path,
        root_dev: Option<u64>,
        skip_pseudo_fs: bool,
        out: &mut DirBatch,
    ) {
        out.clear();
        match self.query(path, out) {
            Ok(()) => {}
            Err(error)
                if out.entries.is_empty() && error.kind() == io::ErrorKind::PermissionDenied =>
            {
                out.record_open_error(path, &error);
            }
            Err(_) => self.fallback.scan_dir(path, root_dev, skip_pseudo_fs, out),
        }
    }
}

impl QueryWorker {
    fn new() -> Self {
        Self {
            buffer: vec![0; QUERY_BUFFER_SIZE / size_of::<u64>()],
            name: String::with_capacity(260),
            fallback: WindowsFindBackend.new_worker(),
        }
    }

    fn query(&mut self, path: &Path, out: &mut DirBatch) -> io::Result<()> {
        let directory = std::fs::OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | SYNCHRONIZE)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let capacity = std::mem::size_of_val(self.buffer.as_slice());
        let dev = drive_dev(path);
        let mut io_status = IoStatusBlock {
            status_or_pointer: 0,
            information: 0,
        };
        loop {
            // SAFETY: the handle uses synchronous I/O and both the status block and aligned
            // buffer remain live until the call returns. No APC is requested.
            let status = unsafe {
                NtQueryDirectoryFile(
                    directory.as_raw_handle(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut io_status,
                    self.buffer.as_mut_ptr().cast(),
                    capacity as u32,
                    FILE_FULL_DIRECTORY_INFORMATION,
                    0,
                    std::ptr::null(),
                    0,
                )
            };
            match status {
                STATUS_NO_MORE_FILES | STATUS_NO_SUCH_FILE => return Ok(()),
                0 => {}
                other => {
                    // SAFETY: converts an NTSTATUS value from the preceding system call.
                    let code = unsafe { RtlNtStatusToDosError(other) };
                    return Err(io::Error::from_raw_os_error(code as i32));
                }
            }
            let length = io_status.information;
            if length == 0 || length > capacity {
                return Err(io::ErrorKind::InvalidData.into());
            }
            // SAFETY: the initialized buffer contains at least length bytes.
            let bytes =
                unsafe { std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(), length) };
            parse_records(bytes, &mut self.name, dev, out).ok_or(io::ErrorKind::InvalidData)?;
        }
    }
}

// MS-FSCC FileFullDirectoryInformation. The final record has a next offset of zero.
fn parse_records(mut bytes: &[u8], name: &mut String, dev: u64, out: &mut DirBatch) -> Option<()> {
    loop {
        let header = bytes.get(..NAME_OFFSET)?;
        let next = u32::from_le_bytes(header[0..4].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(header[60..64].try_into().unwrap()) as usize;
        let end = NAME_OFFSET.checked_add(len)?;
        if len == 0
            || !len.is_multiple_of(2)
            || (next != 0 && (next < end || !next.is_multiple_of(8)))
        {
            return None;
        }
        let raw_name = bytes.get(NAME_OFFSET..end)?;
        let utf16 = raw_name.as_ptr().cast::<u16>();
        if !utf16.is_aligned() {
            return None;
        }
        // SAFETY: raw_name fits within bytes, is aligned, and has an even byte length.
        let utf16 = unsafe { std::slice::from_raw_parts(utf16, len / 2) };
        push_entry(
            out,
            name,
            utf16,
            DirectoryEntry {
                mtime_secs: ticks_to_unix(u64::from_le_bytes(header[24..32].try_into().unwrap())),
                logical: i64::from_le_bytes(header[40..48].try_into().unwrap()).max(0) as u64,
                allocated: i64::from_le_bytes(header[48..56].try_into().unwrap()).max(0) as u64,
                attrs: u32::from_le_bytes(header[56..60].try_into().unwrap()),
                // EaSize holds the reparse tag for a reparse point.
                tag: u32::from_le_bytes(header[64..68].try_into().unwrap()),
            },
            dev,
        );
        if next == 0 {
            return Some(());
        }
        bytes = bytes.get(next..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn native_query_lists_unicode_files_and_reported_sizes() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("dirsize-query-{}-{stamp}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let file = base.join("Übung-📂.bin");
        fs::write(&file, vec![7; 15_007]).unwrap();

        let mut worker = QueryWorker::new();
        let mut batch = DirBatch::default();
        worker.query(&base, &mut batch).unwrap();
        assert_eq!(batch.entries.len(), 1);
        let entry = &batch.entries[0];
        assert_eq!(batch.entry_name(entry), "Übung-📂.bin".as_bytes());
        assert_eq!(entry.logical_size, 15_007);
        assert!(entry.allocated_size > 0);
        fs::remove_file(file).unwrap();
        fs::remove_dir(base).unwrap();
    }
}
