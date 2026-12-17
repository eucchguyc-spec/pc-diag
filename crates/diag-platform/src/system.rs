//! Native, read-only Windows platform queries. A failed source never prevents
//! independent sources from producing a report.
mod churn;
pub(crate) mod devices;
mod guard;
pub(crate) use guard::collect as collect_guard;

use diag_model::{GpuAdapterReport, PlatformReport};
use windows::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA,
        ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HLOCAL, LocalFree,
    },
    System::{
        Power::{PowerGetActiveScheme, PowerReadFriendlyName},
        Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
        Wmi::WBEM_E_ACCESS_DENIED,
    },
};
use windows::core::{Error, GUID, HSTRING, Result};

pub(crate) fn collect(
    report: &mut PlatformReport,
    adapters: &[GpuAdapterReport],
    include_disabled: bool,
) {
    report.flags.fast_startup_enabled = setting(
        report,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Power",
        "HiberbootEnabled",
    );
    match active_scheme() {
        Ok(guid) => {
            report.flags.active_power_plan_guid = Some(format!("{guid:?}").to_ascii_lowercase());
            match friendly_name(&guid) {
                Ok(name) => report.flags.active_power_plan_name = Some(name),
                Err(error) => warn(report, "PowerReadFriendlyName", error),
            }
        }
        Err(error) => warn(report, "PowerGetActiveScheme", error),
    }
    guard::collect(report);
    devices::collect(report, adapters, include_disabled);
    churn::collect(report);
}

fn warn(report: &mut PlatformReport, source: &str, error: Error) {
    let code = error.code();
    let list = if code == ERROR_ACCESS_DENIED.to_hresult() || code.0 == WBEM_E_ACCESS_DENIED.0 {
        &mut report.permission_warnings
    } else {
        &mut report.warnings
    };
    let message = format!("{source}:0x{:08X}", code.0);
    if !list.contains(&message) {
        list.push(message);
    }
}

fn setting(report: &mut PlatformReport, key: &str, name: &str) -> Option<bool> {
    match registry_dword(key, name).and_then(boolean_dword) {
        Ok(value) => value,
        Err(error) => {
            warn(report, name, error);
            None
        }
    }
}

fn boolean_dword(value: Option<u32>) -> windows::core::Result<Option<bool>> {
    match value {
        Some(0) => Ok(Some(false)),
        Some(1) => Ok(Some(true)),
        None => Ok(None),
        _ => Err(ERROR_INVALID_DATA.into()),
    }
}

// A missing value, a failed read and a DWORD of zero have distinct meanings.
// Device Guard policy values can include non-boolean payloads.
fn registry_dword(key: &str, name: &str) -> windows::core::Result<Option<u32>> {
    let mut value = 0u32;
    let mut bytes = size_of::<u32>() as u32;
    // SAFETY: Both input strings are NUL terminated. The type filter requests
    // a single DWORD and the buffer has exactly the stated size.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut bytes),
        )
    };
    match status {
        ERROR_SUCCESS if bytes == 4 => Ok(Some(value)),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => Err(ERROR_INVALID_DATA.into()),
        other => Err(other.into()),
    }
}

fn active_scheme() -> Result<GUID> {
    let mut pointer = std::ptr::null_mut();
    // SAFETY: a null root selects the current user. Windows allocates a GUID
    // into the writable out parameter on success.
    unsafe { PowerGetActiveScheme(None, &mut pointer) }.ok()?;
    if pointer.is_null() {
        return Err(ERROR_INVALID_DATA.into());
    }
    // SAFETY: copy the returned GUID before releasing its LocalAlloc storage.
    let guid = unsafe { *pointer };
    // SAFETY: sole owner, one LocalFree for the successful call above.
    let _ = unsafe { LocalFree(Some(HLOCAL(pointer.cast()))) };
    Ok(guid)
}

fn friendly_name(guid: &GUID) -> Result<String> {
    let mut bytes = 0;
    // SAFETY: a null buffer requests the localized scheme name size in bytes.
    let status = unsafe { PowerReadFriendlyName(None, Some(guid), None, None, None, &mut bytes) };
    if !matches!(
        status,
        ERROR_SUCCESS | ERROR_MORE_DATA | ERROR_INSUFFICIENT_BUFFER
    ) {
        return Err(status.into());
    }
    if !(2..=65_536).contains(&bytes) || !bytes.is_multiple_of(2) {
        return Err(ERROR_INVALID_DATA.into());
    }
    let mut name = vec![0u16; (bytes / 2) as usize];
    // SAFETY: UTF-16 buffer holds exactly the requested byte count. No power
    // setting or subgroup GUID is passed, so this reads the scheme itself.
    unsafe {
        PowerReadFriendlyName(
            None,
            Some(guid),
            None,
            None,
            Some(name.as_mut_ptr().cast()),
            &mut bytes,
        )
    }
    .ok()?;
    let used = name.get(..(bytes / 2) as usize).ok_or(ERROR_INVALID_DATA)?;
    let result = wide_string(used);
    if !bytes.is_multiple_of(2) || result.is_empty() {
        return Err(ERROR_INVALID_DATA.into());
    }
    Ok(result)
}

fn wide_string(buffer: &[u16]) -> String {
    let length = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localized_names_keep_unicode_until_first_terminator() {
        let buffer = "最高效能 ⚡\0padding".encode_utf16().collect::<Vec<_>>();
        assert_eq!(wide_string(&buffer), "最高效能 ⚡");
    }

    #[test]
    fn denied_sources_are_distinct_from_unavailable_sources() {
        let mut report = PlatformReport::default();
        for _ in 0..2 {
            warn(&mut report, "System", ERROR_ACCESS_DENIED.into());
        }
        warn(&mut report, "Input", ERROR_INVALID_DATA.into());
        assert_eq!(report.permission_warnings, ["System:0x80070005"]);
        assert_eq!(report.warnings, ["Input:0x8007000D"]);
    }
}
