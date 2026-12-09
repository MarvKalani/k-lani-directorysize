use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(windows)]
pub fn id(file: &File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let info = unsafe { info.assume_init() };
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}

#[cfg(unix)]
pub fn id(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok((m.dev(), m.ino()))
}

#[cfg(windows)]
pub fn check_data_streams(path: &Path, _file: &File) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard,
            WIN32_FIND_STREAM_DATA,
        },
    };
    let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut data = std::mem::MaybeUninit::<WIN32_FIND_STREAM_DATA>::uninit();
    let handle = unsafe {
        FindFirstStreamW(
            wide.as_ptr(),
            FindStreamInfoStandard,
            data.as_mut_ptr().cast(),
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        // Filesystems without alternate streams, or a zero-byte unnamed data stream.
        if matches!(err.raw_os_error(), Some(1 | 38 | 50)) {
            return Ok(());
        }
        return Err(err);
    }
    let mut data = unsafe { data.assume_init() };
    let result = loop {
        let name = String::from_utf16_lossy(
            &data.cStreamName[..data
                .cStreamName
                .iter()
                .position(|v| *v == 0)
                .unwrap_or(data.cStreamName.len())],
        );
        if name != "::$DATA" {
            break Err(io::Error::other(
                "Zusätzlicher NTFS-Datenstrom / Additional NTFS stream",
            ));
        }
        if unsafe { FindNextStreamW(handle, (&mut data as *mut WIN32_FIND_STREAM_DATA).cast()) }
            == 0
        {
            let err = io::Error::last_os_error();
            break if err.raw_os_error() == Some(38) {
                Ok(())
            } else {
                Err(err)
            };
        }
    };
    unsafe { FindClose(handle) };
    result
}

#[cfg(target_os = "macos")]
pub fn check_data_streams(_path: &Path, file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let length = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            c"com.apple.ResourceFork".as_ptr(),
            std::ptr::null_mut(),
            0,
            0,
            0,
        )
    };
    if length == 0 {
        return Ok(());
    }
    if length > 0 {
        return Err(io::Error::other(
            "Zusätzlicher macOS Resource Fork / Additional resource fork",
        ));
    }
    let e = io::Error::last_os_error();
    if matches!(e.raw_os_error(), Some(libc::ENOATTR | libc::ENOTSUP)) {
        Ok(())
    } else {
        Err(e)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn check_data_streams(_path: &Path, _file: &File) -> io::Result<()> {
    Ok(())
}
