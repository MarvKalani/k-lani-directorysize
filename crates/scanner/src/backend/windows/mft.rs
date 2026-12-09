use crate::ntfs::{self, Geometry, MftLayout, ReadAt};
use crate::ScanProgress;
use dirsize_core::{exclude::ExcludeSet, TreeStore};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::path::{Component, Path, Prefix};

const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;
const FSCTL_GET_RETRIEVAL_POINTERS: u32 = 0x0009_0073;
const FILE_READ_DATA: u32 = 0x0001;
const FILE_READ_ATTRIBUTES: u32 = 0x0080;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_SHARE_ALL: u32 = 7;
const ERROR_MORE_DATA: i32 = 234;
const PAGE_SIZE: usize = 4096;

#[link(name = "kernel32")]
extern "system" {
    fn DeviceIoControl(
        device: RawHandle,
        code: u32,
        input: *const c_void,
        input_len: u32,
        output: *mut c_void,
        output_len: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

fn drive_root(path: &Path) -> Option<u8> {
    let mut components = path.components();
    let Component::Prefix(prefix) = components.next()? else {
        return None;
    };
    let (Some(Component::RootDir), None) = (components.next(), components.next()) else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter),
        _ => None,
    }
}

pub(crate) fn scan(
    path: &Path,
    progress: &ScanProgress,
    exclude: &ExcludeSet,
) -> Result<TreeStore, String> {
    let drive = drive_root(path).ok_or("NTFS MFT scanning requires a local drive root")?;
    let device = format!(r"\\.\{}:", char::from(drive));
    let file = OpenOptions::new()
        .access_mode(FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(FILE_SHARE_ALL)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(&device)
        .map_err(|error| format!("Cannot open {device} for reading: {error}"))?;

    let layout = volume_layout(&file, drive);
    let mut volume = AlignedVolume {
        file,
        bounce: Vec::new(),
        sector_size: PAGE_SIZE as u64,
    };
    let root = path.to_path_buf();
    let dev = u64::from(drive);
    match layout {
        Ok((sector_size, layout)) => {
            volume.sector_size = sector_size;
            ntfs::scan_mft_prefetched(
                &mut volume,
                layout,
                root,
                ntfs::ROOT_FRN,
                dev,
                progress,
                exclude,
            )
        }
        Err(layout_error) => {
            // Reconstruct the run map from NTFS metadata when the kernel query is unavailable.
            ntfs::read_mft_layout(&mut volume)
                .and_then(|layout| {
                    ntfs::scan_mft_prefetched(
                        &mut volume,
                        layout,
                        root,
                        ntfs::ROOT_FRN,
                        dev,
                        progress,
                        exclude,
                    )
                })
                .map_err(|error| format!("{error} (Windows extent query: {layout_error})"))
        }
    }
}

fn ioctl(file: &File, code: u32, input: Option<&i64>, output: &mut [u64]) -> io::Result<usize> {
    let (pointer, length) = input.map_or((std::ptr::null(), 0), |value| {
        ((value as *const i64).cast(), size_of::<i64>() as u32)
    });
    let mut returned = 0;
    // SAFETY: this is synchronous I/O with live, aligned input and output buffers.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            pointer,
            length,
            output.as_mut_ptr().cast(),
            std::mem::size_of_val(output) as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(returned as usize)
}

fn volume_layout(file: &File, drive: u8) -> io::Result<(u64, MftLayout)> {
    let mut volume = [0u64; 12];
    if ioctl(file, FSCTL_GET_NTFS_VOLUME_DATA, None, &mut volume)? < size_of_val(&volume) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // NTFS_VOLUME_DATA_BUFFER packs BytesPerSector/BytesPerCluster into word 5,
    // followed by BytesPerFileRecordSegment/ClustersPerFileRecordSegment in word 6.
    let sector = u64::from(volume[5] as u32);
    let cluster = volume[5] >> 32;
    let record_size = volume[6] as u32 as usize;
    let valid_bytes = volume[7];
    if !matches!(sector, 512 | 1024 | 2048 | 4096)
        || cluster < sector
        || cluster > (2 << 20)
        || !cluster.is_power_of_two()
        || !(512..=65536).contains(&record_size)
        || !record_size.is_power_of_two()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }

    let table = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(FILE_SHARE_ALL)
        .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(format!(r"\\?\{}:\$MFT::$DATA", char::from(drive)))?;
    let mut pointers = vec![0u64; 256];
    let returned = loop {
        match ioctl(
            &table,
            FSCTL_GET_RETRIEVAL_POINTERS,
            Some(&0),
            &mut pointers,
        ) {
            Ok(length) => break length,
            Err(error)
                if error.raw_os_error() == Some(ERROR_MORE_DATA) && pointers.len() < (1 << 19) =>
            {
                pointers.resize(pointers.len() * 2, 0);
            }
            Err(error) => return Err(error),
        }
    };
    let runs = parse_retrieval_pointers(&pointers, returned, volume[2])
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok((
        sector,
        MftLayout {
            geometry: Geometry {
                cluster,
                record_size,
                mft_lcn: volume[8],
            },
            valid_bytes,
            runs,
        },
    ))
}

fn parse_retrieval_pointers(
    data: &[u64],
    bytes: usize,
    volume_clusters: u64,
) -> Option<Vec<(Option<u64>, u64)>> {
    let words = data.get(..bytes / size_of::<u64>())?;
    let count = *words.first()? as u32 as usize;
    if *words.get(1)? != 0 || count == 0 {
        return None;
    }
    let end = 2usize.checked_add(count.checked_mul(2)?)?;
    let extents = words.get(2..end)?;
    let mut runs = Vec::with_capacity(count);
    let mut start = 0u64;
    for pair in extents.chunks_exact(2) {
        let [next, lcn] = [pair[0], pair[1]];
        let clusters = next.checked_sub(start).filter(|&n| n != 0)?;
        let lcn = if lcn == u64::MAX {
            None
        } else {
            (lcn.checked_add(clusters)? <= volume_clusters).then_some(Some(lcn))?
        };
        runs.push((lcn, clusters));
        start = next;
    }
    Some(runs)
}

/// Read a raw volume without buffering. Full, aligned chunks can go straight into the
/// parser's buffer. Only sector fragments and small unaligned buffers need a bounce buffer.
struct AlignedVolume {
    file: File,
    bounce: Vec<u8>,
    sector_size: u64,
}

impl ReadAt for AlignedVolume {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> bool {
        let sector = self.sector_size;
        if offset.is_multiple_of(sector)
            && (buf.len() as u64).is_multiple_of(sector)
            && buf.as_ptr().align_offset(PAGE_SIZE) == 0
        {
            return self.file.seek(SeekFrom::Start(offset)).is_ok()
                && self.file.read_exact(buf).is_ok();
        }
        let start = offset - offset % sector;
        let Some(end) = offset
            .checked_add(buf.len() as u64)
            .and_then(|end| end.div_ceil(sector).checked_mul(sector))
        else {
            return false;
        };
        let len = (end - start) as usize;
        let need = len + PAGE_SIZE;
        if self.bounce.len() < need {
            self.bounce.resize(need, 0);
        }
        let pad = self.bounce.as_ptr().align_offset(PAGE_SIZE);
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
    fn accepts_only_absolute_drive_roots() {
        for root in [r"C:\", "c:/", r"\\?\C:\"] {
            assert_eq!(drive_root(Path::new(root)), Some(b'C'));
        }
        for path in ["C:", "C:foo", r"C:\foo", r"\\server\share\", "."] {
            assert_eq!(drive_root(Path::new(path)), None);
        }
    }

    #[test]
    fn validates_retrieval_pointers() {
        let extents = [2, 0, 100, 1_000, 120, 10];
        assert_eq!(
            parse_retrieval_pointers(&extents, 48, 1_100),
            Some(vec![(Some(1_000), 100), (Some(10), 20)])
        );
        assert!(parse_retrieval_pointers(&extents, 40, 1_100).is_none());
        assert!(parse_retrieval_pointers(&extents, 48, 1_099).is_none());
    }

    #[test]
    fn aligned_volume_reads_unaligned_ranges() {
        let p = std::env::temp_dir().join(format!("k-dirsize-align-{}", std::process::id()));
        let data: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let mut v = AlignedVolume {
            file: File::open(&p).unwrap(),
            bounce: Vec::new(),
            sector_size: PAGE_SIZE as u64,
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
        drop(v);
        let _ = std::fs::remove_file(&p);
    }
}
