//! The identifier is data, never a path to a program, DLL or shell script.
use std::{ffi::OsString, io, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        System::SystemInformation::GetSystemDirectoryW,
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, w},
};

fn component(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(['.', '&'])
        && !s.ends_with(['.', '&'])
        && !s.contains("..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"&_-.{}#".contains(&c))
}
fn token(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    if s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    let upper = s.to_ascii_uppercase();
    // Normal PnP enumerator fields such as REV_01, MI_00, SUBSYS_*,
    // HDAUDIO FUNC_01 and the COLnn suffix of a composite HID interface.
    if let Some((key, value)) = upper.split_once('_') {
        return !value.is_empty()
            && !key.is_empty()
            && (key.bytes().all(|x| x.is_ascii_hexdigit())
                || matches!(
                    key,
                    "VID"
                        | "PID"
                        | "VEN"
                        | "DEV"
                        | "SUBSYS"
                        | "REV"
                        | "MI"
                        | "CC"
                        | "FUNC"
                        | "CLASS"
                        | "SUBCLASS"
                        | "PROT"
                        | "PROD"
                        | "FAM"
                        | "SKU"
                        | "BLUETOOTHDEVICE"
                        | "MOD"
                        | "COL"
                        | "UID"
                        | "IF"
                        | "IG"
                ));
    }
    ["COL", "UID", "IG", "IF", "MI", "PID", "REV", "VID"]
        .iter()
        .any(|prefix| {
            upper
                .strip_prefix(prefix)
                .is_some_and(|v| !v.is_empty() && v.bytes().all(|c| c.is_ascii_hexdigit()))
        })
}

pub fn valid_device_instance_id(id: &str) -> bool {
    if id.len() >= 200 {
        return false;
    }
    let mut parts = id.split('\\');
    let (Some(bus), Some(hardware), Some(instance), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if !component(bus) || bus.contains('&') || !component(hardware) || !component(instance) {
        return false;
    }
    // Ampersands only separate ID fields. No leading/trailing separators,
    // &&, environment variables, whitespace or appended shell words.
    hardware.split('&').skip(1).all(token) && instance.split('&').skip(1).all(token)
}

pub fn device_properties_arguments(id: &str) -> io::Result<String> {
    if !valid_device_instance_id(id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "InvalidDeviceInstanceId",
        ));
    }
    Ok(format!(
        r#"devmgr.dll,DeviceProperties_RunDLL /DeviceID "{id}""#
    ))
}

pub fn open_device_properties_dialog(instance_id: &str) -> io::Result<()> {
    let args = HSTRING::from(device_properties_arguments(instance_id)?);
    let mut dir = [0u16; 1024];
    // SAFETY: API takes a bounded UTF-16 output slice, used only on success.
    let n = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
    if n == 0 || n >= dir.len() || dir[..n].contains(&0) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let root = PathBuf::from(OsString::from_wide(&dir[..n]));
    if !root.is_absolute() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let exe = HSTRING::from(root.join("rundll32.exe").as_os_str());
    let cwd = HSTRING::from(root.as_os_str());
    // SAFETY: fixed absolute executable, system DLL, validated quoted ID,
    // fixed working directory. No command interpreter. Buffers outlive the call.
    let status =
        unsafe { ShellExecuteW(None, w!("open"), &exe, &args, &cwd, SW_SHOWNORMAL) }.0 as isize;
    if status <= 32 {
        return Err(io::Error::other(format!("ShellExecuteW:{status}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_pnp_identifiers_reach_the_dialog() {
        for id in [
            r"USB\VID_046D&PID_C52B\5&1A2B3C4D&0&1",
            r"PCI\VEN_10DE&DEV_2803&SUBSYS_020110DE&REV_A1\4&123456&0&0008",
            r"HID\VID_046D&PID_C52B&MI_00&Col01\7&abc&0&0001",
            r"SWD\MMDEVAPI\{0.0.0.00000000}.{00112233-4567-89AB-0000-000000000000}",
        ] {
            assert_eq!(
                device_properties_arguments(id).unwrap(),
                format!(r#"devmgr.dll,DeviceProperties_RunDLL /DeviceID "{id}""#)
            );
        }
        for id in [
            r#"USB\VID_0000&PID_0002\5""#,
            r"USB\A\B;C",
            r"USB\A\B|C",
            r"USB\A\B&",
            r"USB\A\B&&C",
            r"USB\A\B&calc.exe",
            r"USB\A\B&whoami",
            r"USB\A\B&run_tool",
            r"USB\A&run_tool\B",
            r"USB\&A\B",
            r"USB\A\B & echo",
            r"USB\A\B%TMP%",
            r"USB\A\..\B",
            "USB\\A\\B\n",
            "USB\\A\\B\0",
            r"\\.\GLOBALROOT\Device",
            r"USB\A\B/extra",
        ] {
            assert!(device_properties_arguments(id).is_err(), "{id:?}");
        }
    }
}
