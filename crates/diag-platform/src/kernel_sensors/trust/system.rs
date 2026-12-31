//! Resolve only the machine installation. Neither PATH, the current directory,
//! nor a process-supplied ProgramFiles environment variable is a trust root.
use super::{DLL_21, DLL_22, Result, failed, pin, pin_tree, signed};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::{
            Com::CoTaskMemFree,
            Registry::{
                HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY,
                RRF_SUBKEY_WOW6464KEY, RegGetValueW,
            },
        },
        UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    },
    core::{PCWSTR, w},
};

pub(in crate::kernel_sensors) fn program_files() -> Result<PathBuf> {
    // SAFETY: the folder ID is a constant. Do not request creation.
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) }
        .map_err(|_| failed("ProgramFiles"))?;
    // SAFETY: on success the shell owns a terminated, task-allocated UTF-16
    // buffer until it is freed here, including on invalid UTF-16.
    let value = unsafe {
        let value = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        value
    };
    value.map(PathBuf::from).map_err(|_| failed("ProgramFiles"))
}

fn location(key: PCWSTR, view: REG_ROUTINE_FLAGS) -> Result<Option<String>> {
    let mut buf = vec![0u16; 32768];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: callers use only fixed terminated HKLM keys. The writable
    // buffer matches the advertised byte length. REG_SZ only, no expansion.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            w!("InstallLocation"),
            RRF_RT_REG_SZ | view,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    match result {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS
            if bytes >= 4 && bytes.is_multiple_of(2) && bytes as usize <= buf.len() * 2 =>
        {
            let value = &buf[..bytes as usize / 2];
            if value.last() != Some(&0) || value[..value.len() - 1].contains(&0) {
                return Err(failed("InstallLocation"));
            }
            String::from_utf16(&value[..value.len() - 1])
                .map(Some)
                .map_err(|_| failed("InstallLocation"))
        }
        _ => Err(failed(&format!("InstallLocation:{}", result.0))),
    }
}

// Reject traversal before normalizing. Compare the complete directory name,
// never a string prefix, and construct the path from the trusted root only.
fn protected_dll(programs: &Path, value: &str) -> Result<PathBuf> {
    let expected = programs.join("PawnIO");
    let path = value
        .strip_prefix(r"\??\")
        .or_else(|| value.strip_prefix(r"\\?\"))
        .unwrap_or(value);
    let path = path.trim_end_matches('\\');
    // Recognize only the exact installer default. Never expand user-controlled
    // environment variables into the trusted install path.
    if path.eq_ignore_ascii_case(r"%ProgramFiles%\PawnIO") {
        return Ok(expected.join("PawnIOLib.dll"));
    }
    let valid = path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && path.as_bytes().get(1..3) == Some(br":\")
        && !path[3..].contains([':', '/', '"'])
        && !path.chars().any(char::is_control)
        && !path[3..]
            .split('\\')
            .any(|s| s.is_empty() || s.ends_with(['.', ' ']))
        && expected.as_os_str().eq_ignore_ascii_case(path);
    if !valid {
        return Err(failed("UnprotectedInstallPath"));
    }
    Ok(expected.join("PawnIOLib.dll"))
}

pub(super) fn discover() -> Result<Option<PathBuf>> {
    let programs = program_files()?;
    let default = programs.join("PawnIO");
    let mut registered = false;
    for key in [
        w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO"),
        w!(r"SOFTWARE\PawnIO"),
    ] {
        for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
            if let Some(dir) = location(key, view)? {
                protected_dll(&programs, &dir)?;
                registered = true;
            }
        }
    }
    let dll = protected_dll(
        &programs,
        default.to_str().ok_or_else(|| failed("InstallLocation"))?,
    )?;
    // Check the parent first so a broken junction cannot look like absence.
    match pin(&default, true) {
        Ok(_root) => match fs::symlink_metadata(&dll) {
            Ok(_) => Ok(Some(dll)),
            Err(e) if !registered && e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(failed("SystemDllMissingOrInaccessible")),
        },
        Err(diag_model::PawnioStatus::DriverFilesMissing) if !registered => Ok(None),
        Err(_) => Err(failed("SystemDirectoryMissingOrUnsafe")),
    }
}

pub(super) fn verify(dll: &Path, pins: &mut Vec<File>) -> Result<&'static str> {
    pin_tree(dll.parent().ok_or_else(|| failed("SystemDllPath"))?, pins)?;
    let (file, hash) = signed(dll, &[DLL_21, DLL_22], "PawnIOLib.dll")?;
    pins.push(file);
    let real = fs::canonicalize(dll).map_err(|_| failed("SystemDllPath"))?;
    let real = real
        .to_str()
        .and_then(|p| p.strip_prefix(r"\\?\"))
        .ok_or_else(|| failed("SystemDllPath"))?;
    if !dll.as_os_str().eq_ignore_ascii_case(real) {
        return Err(failed("SystemDllRedirection"));
    }
    Ok(if hash == DLL_22 { "2.2.0" } else { "2.1.0" })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn machine_install_path_must_be_the_protected_directory() {
        let root = Path::new(r"C:\Program Files");
        for value in [
            r"C:\Program Files\PawnIO",
            r"\??\%ProgramFiles%\PawnIO",
            r"\??\C:\Program Files\PawnIO\",
            r"\\?\C:\PROGRAM FILES\pawnio",
        ] {
            assert_eq!(
                protected_dll(root, value).unwrap(),
                root.join(r"PawnIO\PawnIOLib.dll")
            );
        }
        for value in [
            r"C:\Temp\PawnIO",
            r"C:\Program Files\PawnIO-evil",
            r"C:\Program Files\PawnIO\..\PawnIO",
            r"C:\Program Files\PawnIO\..\..\Temp",
            r"C:\Program Files\PawnIO\PawnIOLib.dll",
            r"C:\Program Files\PawnIO:stream",
            r"%TEMP%\PawnIO",
            r"\\server\Program Files\PawnIO",
            r"\\?\GLOBALROOT\Device\PawnIO",
            r"C:\Program Files\PawnIO. ",
            r".\PawnIO",
        ] {
            assert!(protected_dll(root, value).is_err(), "{value}");
        }
    }
}
