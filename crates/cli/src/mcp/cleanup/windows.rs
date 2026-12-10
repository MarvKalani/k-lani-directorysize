//! Request recycle-only deletion from the shell. SHFileOperation's ALLOWUNDO
//! alone can fall back to permanent deletion and is inappropriate for this tool.
use std::{ffi::c_void, io, os::windows::ffi::OsStrExt, path::Path, ptr};
use windows_sys::{
    core::GUID,
    Win32::{System::Com::*, UI::Shell::*},
};

type Raw = *mut c_void;
type Release = unsafe extern "system" fn(Raw) -> u32;

#[repr(C)]
struct Unknown {
    query_interface: Raw,
    add_ref: Raw,
    release: Release,
}
#[repr(C)]
struct FileOperationVtable {
    unknown: Unknown,
    advise: Raw,
    unadvise: Raw,
    flags: unsafe extern "system" fn(Raw, u32) -> i32,
    // SetProgressMessage through CopyItems, in the order specified by shobjidl.h.
    configuration_and_copy: [Raw; 12],
    delete: unsafe extern "system" fn(Raw, Raw, Raw) -> i32,
    delete_items: Raw,
    new_item: Raw,
    perform: unsafe extern "system" fn(Raw) -> i32,
    aborted: unsafe extern "system" fn(Raw, *mut i32) -> i32,
}
struct Object(Raw);
impl Object {
    fn new(raw: Raw) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::other("Missing shell interface"))
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Object {
    fn drop(&mut self) {
        unsafe {
            let vt = *(self.0 as *const *const Unknown);
            ((*vt).release)(self.0);
        }
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn check(hr: i32) -> io::Result<()> {
    if hr < 0 {
        Err(io::Error::other(format!("Recycle Bin HRESULT {hr:#x}")))
    } else {
        Ok(())
    }
}

pub(super) fn recycle(path: &Path) -> Result<dirsize_core::DeleteReport, String> {
    dirsize_core::validate_safe_delete_path(path).map_err(|e| e.to_string())?;
    shell_recycle(path).map_err(|e| e.to_string())?;
    Ok(dirsize_core::DeleteReport::default())
}

fn shell_recycle(path: &Path) -> io::Result<()> {
    // Network paths have no reliable system Recycle Bin.
    let path = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    if !matches!(Path::new(path).components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let wide: Vec<_> = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain(Some(0))
        .collect();
    unsafe {
        check(CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32))?;
        let _apartment = Apartment;
        let mut op = ptr::null_mut();
        check(CoCreateInstance(
            &FileOperation,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &GUID::from_u128(0x947aab5f_0a5c_4c13_b4d6_4bf7836fc9f8),
            &mut op,
        ))?;
        let op = Object::new(op)?;
        let mut item = ptr::null_mut();
        check(SHCreateItemFromParsingName(
            wide.as_ptr(),
            ptr::null_mut(),
            &GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe),
            &mut item,
        ))?;
        let item = Object::new(item)?;
        let vt = &**(op.0 as *const *const FileOperationVtable);
        check((vt.flags)(
            op.0,
            FOFX_RECYCLEONDELETE
                | FOFX_EARLYFAILURE
                | FOF_NOERRORUI
                | FOF_NOCONFIRMATION
                | FOF_SILENT,
        ))?;
        check((vt.delete)(op.0, item.0, ptr::null_mut()))?;
        check((vt.perform)(op.0))?;
        let mut aborted = 0;
        check((vt.aborted)(op.0, &mut aborted))?;
        if aborted != 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
    }
    Ok(())
}
