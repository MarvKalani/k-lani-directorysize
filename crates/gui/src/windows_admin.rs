use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, ERROR_INVALID_NAME};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows_sys::Win32::UI::Shell::{
    IsUserAnAdmin, ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub fn is_admin() -> bool {
    // Checks the effective token, including UAC filtering of administrator accounts.
    unsafe { IsUserAnAdmin() != 0 }
}

fn quoted_path(path: &Path) -> io::Result<Vec<u16>> {
    let mut arg = vec![b'"' as u16];
    for unit in path.as_os_str().encode_wide() {
        if unit == 0 || unit == b'"' as u16 {
            return Err(io::Error::from_raw_os_error(ERROR_INVALID_NAME as i32));
        }
        arg.push(unit);
    }
    // Backslashes immediately before the closing quote must be doubled, including for C:\.
    let trailing = arg.iter().rev().take_while(|&&u| u == b'\\' as u16).count();
    arg.resize(arg.len() + trailing, b'\\' as u16);
    arg.extend([b'"' as u16, 0]);
    Ok(arg)
}

/// Opens this executable in a new window. A declined UAC prompt leaves the current scan alone.
pub fn open_scan(path: &Path) -> io::Result<bool> {
    let exe: Vec<u16> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let arg = quoted_path(&std::path::absolute(path)?)?;
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: unsafe { GetActiveWindow() },
        lpVerb: windows_sys::w!("runas"),
        lpFile: exe.as_ptr(),
        lpParameters: arg.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // The UTF-16 strings remain alive until the synchronous shell request returns.
    if unsafe { ShellExecuteExW(&mut request) } != 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
        Ok(false)
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_drive_roots_and_folders_as_one_windows_argument() {
        for (path, expected) in [
            ("C:\\", "\"C:\\\\\""),
            ("C:\\Müller & Test", "\"C:\\Müller & Test\""),
            ("C:\\A B\\", "\"C:\\A B\\\\\""),
        ] {
            let arg = quoted_path(Path::new(path)).unwrap();
            assert_eq!(arg.last(), Some(&0));
            assert_eq!(String::from_utf16(&arg[..arg.len() - 1]).unwrap(), expected);
        }
        assert!(quoted_path(Path::new("C:\\a\"b")).is_err());
    }
}
