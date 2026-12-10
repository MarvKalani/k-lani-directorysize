//! Read the MSI Property table and the installed product registration. No installation session.
use super::InstallerReason;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

#[link(name = "msi")]
extern "system" {
    fn MsiOpenDatabaseW(path: *const u16, mode: *const u16, db: *mut u32) -> u32;
    fn MsiDatabaseOpenViewW(db: u32, sql: *const u16, view: *mut u32) -> u32;
    fn MsiViewExecute(view: u32, record: u32) -> u32;
    fn MsiViewFetch(view: u32, record: *mut u32) -> u32;
    fn MsiRecordGetStringW(record: u32, field: u32, buf: *mut u16, len: *mut u32) -> u32;
    fn MsiCloseHandle(handle: u32) -> u32;
    fn MsiQueryProductStateW(product: *const u16) -> i32;
    fn MsiGetProductInfoW(
        product: *const u16,
        property: *const u16,
        buf: *mut u16,
        len: *mut u32,
    ) -> u32;
}

#[derive(Default)]
struct Handle(u32);
impl Drop for Handle {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { MsiCloseHandle(self.0) };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn string(call: impl FnOnce(*mut u16, *mut u32) -> u32) -> Option<String> {
    let mut buf = [0; 512];
    let mut len = buf.len() as u32;
    if call(buf.as_mut_ptr(), &mut len) != 0 {
        return None;
    }
    String::from_utf16(buf.get(..len as usize)?)
        .ok()
        .filter(|s| !s.is_empty())
}

impl Handle {
    fn property(&self, name: &str) -> Option<String> {
        let sql = wide(&format!(
            "SELECT `Value` FROM `Property` WHERE `Property`='{name}'"
        ));
        let mut view = Handle::default();
        let mut rec = Handle::default();
        unsafe {
            if MsiDatabaseOpenViewW(self.0, sql.as_ptr(), &mut view.0) != 0
                || MsiViewExecute(view.0, 0) != 0
                || MsiViewFetch(view.0, &mut rec.0) != 0
            {
                return None;
            }
            string(|buf, len| MsiRecordGetStringW(rec.0, 1, buf, len))
        }
    }
}

pub(super) fn installed(path: &Path) -> Option<InstallerReason> {
    if !path.extension()?.eq_ignore_ascii_case("msi") {
        return None;
    }
    let file: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut db = Handle::default();
    unsafe {
        if MsiOpenDatabaseW(file.as_ptr(), std::ptr::null(), &mut db.0) != 0 {
            return None;
        }
    }
    let code = wide(&db.property("ProductCode")?);
    if unsafe { MsiQueryProductStateW(code.as_ptr()) } != 5 {
        return None;
    }
    let info = |prop| {
        string(|buf, len| unsafe {
            MsiGetProductInfoW(code.as_ptr(), wide(prop).as_ptr(), buf, len)
        })
    };
    let version = info("VersionString")?;
    if version != db.property("ProductVersion")? {
        return None;
    }
    Some(InstallerReason::Installed {
        product: info("InstalledProductName")?,
        version,
    })
}

/// Resolve redirected Downloads directories (including OneDrive and other volumes).
pub(super) fn known_downloads() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(
            folder: *const Guid,
            flags: u32,
            token: *mut std::ffi::c_void,
            path: *mut *mut u16,
        ) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(ptr: *mut std::ffi::c_void);
    }
    let id = Guid(
        0x374de290,
        0x123f,
        0x4565,
        [0x91, 0x64, 0x39, 0xc4, 0x92, 0x5e, 0x46, 0x7b],
    );
    let mut path = std::ptr::null_mut();
    unsafe {
        let hr = SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut path);
        if path.is_null() {
            return None;
        }
        let result = if hr >= 0 {
            let mut n = 0;
            while *path.add(n) != 0 {
                n += 1;
            }
            Some(std::ffi::OsString::from_wide(std::slice::from_raw_parts(path, n)).into())
        } else {
            None
        };
        CoTaskMemFree(path.cast());
        result
    }
}
