//! Restrict both the initial DLL and dependency search. Never use the
//! caller's PATH, working directory, or ProgramFiles environment override.
use libloading::{
    Library,
    os::windows::{
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library as WinLibrary,
    },
};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::{
            Registry::{HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_SZ, RegGetValueW},
            SystemInformation::GetSystemDirectoryW,
        },
    },
    core::w,
};

pub(crate) fn system(name: &str) -> Option<Library> {
    if !matches!(
        name,
        "nvapi64.dll" | "nvapi.dll" | "nvml.dll" | "dxcore.dll" | "atiadlxx.dll" | "atiadlxy.dll"
    ) {
        return None;
    }
    let mut path = [0u16; 1024];
    // SAFETY: the binding supplies the length in WCHARs. Check for truncation.
    let n = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    if n == 0 || n >= path.len() {
        return None;
    }
    load(&PathBuf::from(OsString::from_wide(&path[..n])).join(name))
}

pub(super) fn nvml_legacy() -> Option<Library> {
    let mut path = [0u16; 1024];
    let mut bytes = size_of_val(&path) as u32;
    // SAFETY: fixed HKLM path and value are NUL-terminated. The mutable
    // UTF-16 output is exactly the supplied byte count.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion"),
            w!("ProgramFilesDir"),
            RRF_RT_REG_SZ | RRF_NOEXPAND,
            None,
            Some(path.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if result != ERROR_SUCCESS || !bytes.is_multiple_of(2) {
        return None;
    }
    let path = path.get(..bytes as usize / 2)?.strip_suffix(&[0])?;
    if path.contains(&0) {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(path));
    load(&path.join(r"NVIDIA Corporation\NVSMI\nvml.dll"))
}

fn load(path: &Path) -> Option<Library> {
    if !path.is_absolute() {
        return None;
    }
    // SAFETY: only system-provided absolute paths with fixed filenames.
    // Dependencies are restricted to that DLL's directory and System32.
    // The safe wrapper ties each borrowed Symbol to this library's lifetime.
    unsafe {
        WinLibrary::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .ok()
    .map(Into::into)
}

#[test]
fn library_lookup_rejects_paths_and_unlisted_filenames_before_loading() {
    for name in [
        r"..\nvml.dll",
        r"C:\nvml.dll",
        r"\\server\share\nvml.dll",
        "other.dll",
        "",
    ] {
        assert!(system(name).is_none());
    }
}
