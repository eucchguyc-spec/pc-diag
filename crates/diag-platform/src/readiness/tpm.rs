//! Only TBS device info and a version-2 context open/close are allowed.
//! No TPM command submission is linked or resolved.
use super::{Probe, Tpm};
use libloading::{
    Library,
    os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library as WinLibrary},
};
use std::{
    ffi::{OsString, c_void},
    mem::{offset_of, size_of},
    os::windows::ffi::OsStringExt,
    path::PathBuf,
};
use windows::Win32::{
    Foundation::{TBS_E_SERVICE_DISABLED, TBS_E_TPM_NOT_FOUND},
    System::{
        SystemInformation::GetSystemDirectoryW,
        TpmBaseServices::{
            TBS_CONTEXT_PARAMS, TBS_CONTEXT_PARAMS2, TBS_CONTEXT_PARAMS2_0,
            TBS_CONTEXT_VERSION_TWO, TBS_SUCCESS, TPM_DEVICE_INFO, TPM_VERSION_12, TPM_VERSION_20,
        },
    },
};

type GetInfo = unsafe extern "system" fn(u32, *mut c_void) -> u32;
type Create = unsafe extern "system" fn(*const TBS_CONTEXT_PARAMS, *mut *mut c_void) -> u32;
type Close = unsafe extern "system" fn(*mut c_void) -> u32;

const _: () = assert!(size_of::<TPM_DEVICE_INFO>() == 16);
const _: () = assert!(offset_of!(TPM_DEVICE_INFO, tpmVersion) == 4);
const _: () = assert!(size_of::<TBS_CONTEXT_PARAMS2>() == 8);
const _: () = assert!(offset_of!(TBS_CONTEXT_PARAMS2, Anonymous) == 4);

fn load() -> Probe<Library> {
    let mut system = [0u16; 1024];
    // SAFETY: GetSystemDirectoryW receives the slice's length in WCHARs.
    let n = unsafe { GetSystemDirectoryW(Some(&mut system)) } as usize;
    if n == 0 || n >= system.len() || system[..n].contains(&0) {
        return Err("Unavailable System32".into());
    }
    let path = PathBuf::from(OsString::from_wide(&system[..n])).join("tbs.dll");
    if !path.is_absolute() {
        return Err("Unavailable System32".into());
    }
    // SAFETY: fixed DLL name below the OS's system directory. Dependencies
    // can be loaded from System32 only, never PATH or the current directory.
    unsafe { WinLibrary::load_with_flags(&path, LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map(Into::into)
        .map_err(|_| "Unavailable tbs.dll".into())
}

fn failure(api: &str, code: u32) -> Probe<Tpm> {
    if code == TBS_E_TPM_NOT_FOUND.0 as u32 {
        Ok(Tpm::Missing)
    } else if code == TBS_E_SERVICE_DISABLED.0 as u32 {
        Ok(Tpm::ServiceDisabled)
    } else {
        Err(format!("Unavailable {api} 0x{code:08X}"))
    }
}

fn request() -> TBS_CONTEXT_PARAMS2 {
    // shared/tbs.h: requestRaw bit 0, includeTpm12 bit 1, includeTpm20 bit 2.
    TBS_CONTEXT_PARAMS2 {
        version: TBS_CONTEXT_VERSION_TWO,
        Anonymous: TBS_CONTEXT_PARAMS2_0 { asUINT32: 1 << 2 },
    }
}

pub(super) fn read() -> Probe<Tpm> {
    let dll = load()?;
    // SAFETY: these are the WINAPI signatures from shared/tbs.h. Borrowed
    // symbols cannot outlive dll. Resolve the release function before create.
    let (info, create, close) = unsafe {
        (
            dll.get::<GetInfo>(b"Tbsi_GetDeviceInfo\0")
                .map_err(|_| "Unavailable Tbsi_GetDeviceInfo")?,
            dll.get::<Create>(b"Tbsi_Context_Create\0")
                .map_err(|_| "Unavailable Tbsi_Context_Create")?,
            dll.get::<Close>(b"Tbsip_Context_Close\0")
                .map_err(|_| "Unavailable Tbsip_Context_Close")?,
        )
    };
    let mut device = TPM_DEVICE_INFO::default();
    // SAFETY: initialized, aligned SDK structure, bound supplied in bytes.
    let status = unsafe {
        info(
            size_of::<TPM_DEVICE_INFO>() as u32,
            (&raw mut device).cast(),
        )
    };
    if status != TBS_SUCCESS {
        return failure("DeviceInfo", status);
    }
    // The SDK header describes format 1 and Learn documents 2. Neither
    // field value identifies the TPM generation; only tpmVersion does.
    if !matches!(device.structVersion, 1 | 2) {
        return Err(format!("Unavailable TBS format {}", device.structVersion));
    }
    match device.tpmVersion {
        TPM_VERSION_12 => return Ok(Tpm::V12),
        TPM_VERSION_20 => (),
        n => return Err(format!("Unavailable TPM version {n}")),
    }
    let params = request();
    let mut context = std::ptr::null_mut();
    // SAFETY: TBS accepts the version-2 extension via its common version
    // prefix. The sole output pointer is valid for a complete TBS_HCONTEXT.
    let status = unsafe { create((&raw const params).cast(), &mut context) };
    if status != TBS_SUCCESS {
        return failure("Context", status);
    }
    if context.is_null() {
        return Err("Unavailable TBS context".into());
    }
    // SAFETY: immediately close the sole successful non-null context exactly
    // once. No fallible work or command dispatch between acquisition and close.
    let result = unsafe { close(context) };
    if result != TBS_SUCCESS {
        return Err(format!("Unavailable TBS close 0x{result:08X}"));
    }
    Ok(Tpm::V20)
}

#[test]
fn tbs_v2_requests_only_tpm20_and_keeps_loader_errors_separate() {
    let params = request();
    assert_eq!(params.version, TPM_VERSION_20);
    // SAFETY: request initializes the asUINT32 union member exclusively.
    assert_eq!(unsafe { params.Anonymous.asUINT32 }, 4);
    assert_eq!(failure("Context", 0x8028400F), Ok(Tpm::Missing));
    assert_eq!(failure("Context", 0x80284010), Ok(Tpm::ServiceDisabled));
    assert!(failure("Context", 0x80284008).is_err());
    assert!(failure("Context", 0x80070005).is_err());
}
