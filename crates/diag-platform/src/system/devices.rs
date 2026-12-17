//! Present PnP device status, including user-disabled entries only on request.
mod bar;

use diag_model::{DeviceProblemEntry, DiagnosticTag, GpuAdapterReport, PlatformReport};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::core::{HSTRING, PCWSTR};

use super::wide_string;

type CmResult<T> = Result<T, CONFIGRET>;

fn check(code: CONFIGRET) -> CmResult<()> {
    match code {
        CR_SUCCESS => Ok(()),
        error => Err(error),
    }
}

fn report_error(report: &mut PlatformReport, source: &str, code: CONFIGRET) {
    let list = if code == CR_ACCESS_DENIED {
        &mut report.permission_warnings
    } else {
        &mut report.warnings
    };
    let message = format!("{source}:CONFIGRET=0x{:X}", code.0);
    if !list.contains(&message) {
        list.push(message);
    }
}

pub(super) fn collect(
    report: &mut PlatformReport,
    adapters: &[GpuAdapterReport],
    include_disabled: bool,
) {
    bar::collect(report, adapters);
    report.device_scan_complete = Some(false);
    let ids = match present_ids() {
        Ok(ids) => ids,
        Err(code) => return report_error(report, "CM_Get_Device_ID_List", code),
    };
    report.device_scan_complete = Some(true);
    for raw in ids.split(|&c| c == 0).take_while(|id| !id.is_empty()) {
        let Ok(id) = String::from_utf16(raw) else {
            report.device_scan_complete = Some(false);
            report_error(report, "DeviceInstanceID", CR_INVALID_DATA);
            continue;
        };
        match device_problem(id, include_disabled, report) {
            Ok(Some(entry)) => report.device_problems.push(entry),
            // Hot unplug between listing and status is normal.
            Ok(None) | Err(CR_NO_SUCH_DEVNODE) => {}
            Err(error) => {
                report.device_scan_complete = Some(false);
                report_error(report, "PnPStatus", error);
            }
        }
    }
    report
        .device_problems
        .sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
    if report
        .device_problems
        .iter()
        .any(|entry| entry.problem_code != CM_PROB_DISABLED.0)
    {
        report.tags.push(DiagnosticTag::DeviceProblemCode);
    }
}

fn present_ids() -> CmResult<Vec<u16>> {
    // The list can grow if a device connects between calls. The reported
    // size is in UTF-16 units, including the terminating empty string.
    let flags = CM_GETIDLIST_FILTER_PRESENT;
    for _ in 0..3 {
        let mut units = 0;
        // SAFETY: null enumerator filter, one writable DWORD output.
        check(unsafe { CM_Get_Device_ID_List_SizeW(&mut units, PCWSTR::null(), flags) })?;
        if !(1..=16_777_216).contains(&units) {
            return Err(CR_INVALID_DATA);
        }
        let mut ids = vec![0u16; units as usize];
        // SAFETY: binding derives the UTF-16 capacity from the mutable slice.
        match unsafe { CM_Get_Device_ID_ListW(PCWSTR::null(), &mut ids, flags) } {
            CR_BUFFER_SMALL => continue,
            CR_SUCCESS => return Ok(ids),
            error => return Err(error),
        }
    }
    Err(CR_BUFFER_SMALL)
}

fn locate(id: &str) -> CmResult<u32> {
    // A null/empty identifier would locate the root devnode.
    if id.is_empty() || id.contains('\0') {
        return Err(CR_INVALID_DEVICE_ID);
    }
    let mut node = 0;
    // SAFETY: instance ID is NUL terminated, normal flags require presence.
    check(unsafe { CM_Locate_DevNodeW(&mut node, &HSTRING::from(id), CM_LOCATE_DEVNODE_NORMAL) })?;
    Ok(node)
}

fn property(node: u32, key: u32, report: &mut PlatformReport) -> Option<String> {
    let mut bytes = 0;
    // SAFETY: zero-byte size probe, valid output length in bytes.
    let status = unsafe { CM_Get_DevNode_Registry_PropertyW(node, key, None, None, &mut bytes, 0) };
    if status == CR_ACCESS_DENIED {
        report_error(report, "CM_Get_DevNode_Registry_Property", status);
    }
    if !matches!(status, CR_BUFFER_SMALL | CR_SUCCESS)
        || !(2..=65_536).contains(&bytes)
        || !bytes.is_multiple_of(2)
    {
        return None;
    }
    let mut text = vec![0u16; (bytes / 2) as usize];
    // SAFETY: string property, buffer contains exactly the requested bytes.
    let status = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            node,
            key,
            None,
            Some(text.as_mut_ptr().cast()),
            &mut bytes,
            0,
        )
    };
    if status != CR_SUCCESS {
        report_error(report, "CM_Get_DevNode_Registry_Property", status);
        return None;
    }
    let name = wide_string(text.get(..(bytes / 2) as usize)?);
    (!name.is_empty()).then_some(name)
}

fn device_problem(
    id: String,
    include_disabled: bool,
    report: &mut PlatformReport,
) -> CmResult<Option<DeviceProblemEntry>> {
    let node = locate(&id)?;
    let mut status = CM_DEVNODE_STATUS_FLAGS::default();
    let mut problem = CM_PROB::default();
    // SAFETY: node refers to the local machine, output values are disjoint.
    check(unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) })?;
    if !include_problem(status, problem, include_disabled) {
        return Ok(None);
    }
    let (vendor_id, device_id) = hardware_ids(&id);
    let friendly_name = property(node, CM_DRP_FRIENDLYNAME, report)
        .or_else(|| property(node, CM_DRP_DEVICEDESC, report))
        .unwrap_or_else(|| id.clone());
    Ok(Some(DeviceProblemEntry {
        friendly_name,
        instance_id: id,
        class_name: property(node, CM_DRP_CLASS, report).unwrap_or_default(),
        vendor_id,
        device_id,
        problem_code: problem.0,
        problem_name: format!("{} (Code {})", problem_symbol(problem), problem.0),
    }))
}

fn include_problem(status: CM_DEVNODE_STATUS_FLAGS, code: CM_PROB, include_disabled: bool) -> bool {
    status.0 & DN_HAS_PROBLEM.0 != 0
        && code.0 != 0
        && (include_disabled || code != CM_PROB_DISABLED)
}

fn hardware_ids(id: &str) -> (Option<u32>, Option<u32>) {
    // Restrict parsing to the device component. A serial number may itself
    // contain the text VEN_ or PID_, which must not override a missing ID.
    let component = id
        .split('\\')
        .nth(1)
        .unwrap_or_default()
        .to_ascii_uppercase();
    let find = |prefix: &str| {
        component.split('&').find_map(|part| {
            let value = part.strip_prefix(prefix)?;
            if value.len() != 4 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(value, 16).ok()
        })
    };
    (
        find("VEN_").or_else(|| find("VID_")),
        find("DEV_").or_else(|| find("PID_")),
    )
}

pub(crate) fn problem_symbol(code: CM_PROB) -> &'static str {
    // Keep numeric values in the SDK. Unknown future codes still retain
    // their actual number and are not misclassified as "working".
    macro_rules! symbols {
        ($($name:ident),+ $(,)?) => {
            match code { $($name => stringify!($name),)+ _ => "CM_PROB_UNKNOWN" }
        };
    }
    symbols!(
        CM_PROB_NOT_CONFIGURED,
        CM_PROB_DEVLOADER_FAILED,
        CM_PROB_OUT_OF_MEMORY,
        CM_PROB_ENTRY_IS_WRONG_TYPE,
        CM_PROB_LACKED_ARBITRATOR,
        CM_PROB_BOOT_CONFIG_CONFLICT,
        CM_PROB_FAILED_FILTER,
        CM_PROB_DEVLOADER_NOT_FOUND,
        CM_PROB_INVALID_DATA,
        CM_PROB_FAILED_START,
        CM_PROB_LIAR,
        CM_PROB_NORMAL_CONFLICT,
        CM_PROB_NOT_VERIFIED,
        CM_PROB_NEED_RESTART,
        CM_PROB_REENUMERATION,
        CM_PROB_PARTIAL_LOG_CONF,
        CM_PROB_UNKNOWN_RESOURCE,
        CM_PROB_REINSTALL,
        CM_PROB_REGISTRY,
        CM_PROB_VXDLDR,
        CM_PROB_WILL_BE_REMOVED,
        CM_PROB_DISABLED,
        CM_PROB_DEVLOADER_NOT_READY,
        CM_PROB_DEVICE_NOT_THERE,
        CM_PROB_MOVED,
        CM_PROB_TOO_EARLY,
        CM_PROB_NO_VALID_LOG_CONF,
        CM_PROB_FAILED_INSTALL,
        CM_PROB_HARDWARE_DISABLED,
        CM_PROB_CANT_SHARE_IRQ,
        CM_PROB_FAILED_ADD,
        CM_PROB_DISABLED_SERVICE,
        CM_PROB_TRANSLATION_FAILED,
        CM_PROB_NO_SOFTCONFIG,
        CM_PROB_BIOS_TABLE,
        CM_PROB_IRQ_TRANSLATION_FAILED,
        CM_PROB_FAILED_DRIVER_ENTRY,
        CM_PROB_DRIVER_FAILED_PRIOR_UNLOAD,
        CM_PROB_DRIVER_FAILED_LOAD,
        CM_PROB_DRIVER_SERVICE_KEY_INVALID,
        CM_PROB_LEGACY_SERVICE_NO_DEVICES,
        CM_PROB_DUPLICATE_DEVICE,
        CM_PROB_FAILED_POST_START,
        CM_PROB_HALTED,
        CM_PROB_PHANTOM,
        CM_PROB_SYSTEM_SHUTDOWN,
        CM_PROB_HELD_FOR_EJECT,
        CM_PROB_DRIVER_BLOCKED,
        CM_PROB_REGISTRY_TOO_LARGE,
        CM_PROB_SETPROPERTIES_FAILED,
        CM_PROB_WAITING_ON_DEPENDENCY,
        CM_PROB_UNSIGNED_DRIVER,
        CM_PROB_USED_BY_DEBUGGER,
        CM_PROB_DEVICE_RESET,
        CM_PROB_CONSOLE_LOCKED,
        CM_PROB_NEED_CLASS_CONFIG,
        CM_PROB_GUEST_ASSIGNMENT_FAILED,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problem_numbers_are_sdk_symbols() {
        for (number, expected) in [
            (10, "CM_PROB_FAILED_START"),
            (28, "CM_PROB_FAILED_INSTALL"),
            (31, "CM_PROB_FAILED_ADD"),
            (43, "CM_PROB_FAILED_POST_START"),
            (45, "CM_PROB_PHANTOM"),
            (1000, "CM_PROB_UNKNOWN"),
        ] {
            assert_eq!(problem_symbol(CM_PROB(number)), expected);
        }
    }

    #[test]
    fn only_present_problems_and_explicitly_requested_disabled_devices() {
        assert!(!include_problem(
            CM_DEVNODE_STATUS_FLAGS(0),
            CM_PROB_FAILED_ADD,
            true
        ));
        assert!(!include_problem(DN_HAS_PROBLEM, CM_PROB(0), true));
        assert!(!include_problem(DN_HAS_PROBLEM, CM_PROB_DISABLED, false));
        assert!(include_problem(DN_HAS_PROBLEM, CM_PROB_DISABLED, true));
        assert!(include_problem(
            DN_HAS_PROBLEM,
            CM_PROB_HARDWARE_DISABLED,
            false
        ));
    }

    #[test]
    fn ids_are_hex_device_tokens_not_serial_fragments() {
        assert_eq!(
            hardware_ids(r"PCI\VEN_10DE&DEV_228B&SUBSYS_AABBCCDD\1"),
            (Some(0x10de), Some(0x228b))
        );
        assert_eq!(
            hardware_ids(r"USB\vid_1234&pid_abcd&MI_00\a"),
            (Some(0x1234), Some(0xabcd))
        );
        assert_eq!(
            hardware_ids(r"PCI\VEN_124&DEV_12345\VEN_FFFF"),
            (None, None)
        );
    }
}
