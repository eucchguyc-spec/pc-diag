//! Device Guard configuration may differ from live state until a reboot.
use diag_model::{HvciSources, PlatformReport};
use windows::Win32::{
    Foundation::{ERROR_INVALID_DATA, ERROR_NOT_FOUND, RPC_E_CHANGED_MODE},
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
        },
        Ole::{
            SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize, SafeArrayGetLBound,
            SafeArrayGetUBound,
        },
        Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
        Variant::{VARIANT, VT_ARRAY, VT_I4, VT_UI4},
        Wmi::{
            IWbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY,
            WBEM_FLAG_RETURN_IMMEDIATELY, WbemLocator,
        },
    },
};
use windows::core::{BSTR, PCWSTR, Result, w};

use super::{boolean_dword, registry_dword, warn};

const GUARD: &str = r"SYSTEM\CurrentControlSet\Control\DeviceGuard";
const SCENARIO: &str =
    r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity";
const CI_STATE: &str = r"SYSTEM\CurrentControlSet\Control\CI\State";
const POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\DeviceGuard";
// Device CSP area VirtualizationBasedTechnology, current cache only. A default
// policy definition is not evidence of an applied policy or MDM enrollment.
const MDM: &str = r"SOFTWARE\Microsoft\PolicyManager\current\device\VirtualizationBasedTechnology";
const POLICY_NAME: &str = "HypervisorEnforcedCodeIntegrity";

pub(crate) fn collect(report: &mut PlatformReport) {
    apply_sources(report, runtime_status(), registry_dword, scenario_key_utc());
}

// This is metadata of the entire key. It cannot date a change to Enabled
// or identify the writer. Open only the existing HVCI scenario key.
fn scenario_key_utc() -> Result<Option<String>> {
    use windows::{
        Win32::{
            Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, FILETIME},
            System::Registry::{
                HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, RegOpenKeyExW, RegQueryInfoKeyW,
            },
        },
        core::{HSTRING, Owned},
    };
    let mut key = HKEY::default();
    // SAFETY: fixed nonempty subkey, NUL-terminated string and writable HKEY.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(SCENARIO),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
        return Ok(None);
    }
    status.ok()?;
    if key.is_invalid() {
        return Err(ERROR_INVALID_DATA.into());
    }
    // SAFETY: the nonempty path yielded an independently owned handle,
    // released by RegCloseKey on every exit.
    let key = unsafe { Owned::new(key) };
    let mut time = FILETIME::default();
    // SAFETY: key is live, the sole requested output points to an aligned
    // FILETIME and all other output and reserved pointers are null.
    unsafe {
        RegQueryInfoKeyW(
            *key,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&mut time),
        )
    }
    .ok()?;
    let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    filetime_utc(ticks).map(Some)
}

fn filetime_utc(ticks: u64) -> Result<String> {
    use chrono::{DateTime, Datelike, SecondsFormat, Utc};
    // FILETIME has 100 ns resolution and starts on 1601-01-01 UTC.
    let seconds = (ticks / 10_000_000) as i64 - 11_644_473_600;
    let nanos = (ticks % 10_000_000) as u32 * 100;
    let time = DateTime::<Utc>::from_timestamp(seconds, nanos)
        .filter(|v| (1970..=9999).contains(&v.year()))
        .ok_or(ERROR_INVALID_DATA)?;
    Ok(time.to_rfc3339_opts(SecondsFormat::AutoSi, true))
}

// Preserve errors inside the HVCI evidence as well as the platform report.
// The focused readiness command only receives PlatformFlags.
fn observe<T>(
    report: &mut PlatformReport,
    warnings: &mut Vec<String>,
    source: &str,
    result: Result<T>,
) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            warnings.push(format!("{source}:0x{:08X}", error.code().0));
            warn(report, source, error);
            None
        }
    }
}

fn apply_sources(
    report: &mut PlatformReport,
    runtime: Result<Runtime>,
    read: impl Fn(&str, &str) -> Result<Option<u32>>,
    key_utc: Result<Option<String>>,
) {
    let mut warnings = Vec::new();
    let mut sources = HvciSources {
        scenario_key_utc: observe(
            report,
            &mut warnings,
            "HVCI:Scenario.LastWriteTime",
            key_utc,
        )
        .flatten(),
        ..Default::default()
    };
    let runtime = observe(report, &mut warnings, "Win32_DeviceGuard", runtime);
    let status = runtime.and_then(|r| {
        sources.wmi_configured = observe(
            report,
            &mut warnings,
            "Win32_DeviceGuard.SecurityServicesConfigured",
            r.configured,
        );
        sources.wmi_running = observe(
            report,
            &mut warnings,
            "Win32_DeviceGuard.SecurityServicesRunning",
            r.running,
        );
        observe(
            report,
            &mut warnings,
            "Win32_DeviceGuard.VirtualizationBasedSecurityStatus",
            r.vbs,
        )
    });
    let mut flag = |key, name, source| {
        observe(
            report,
            &mut warnings,
            source,
            read(key, name).and_then(boolean_dword),
        )
        .flatten()
    };
    sources.scenario_enabled = flag(SCENARIO, "Enabled", "HVCI:Scenario.Enabled");
    sources.volatile_enabled = flag(CI_STATE, "HVCIEnabled", "HVCI:CI.State.HVCIEnabled");
    if status.is_none()
        && let Some(enabled) = flag(
            GUARD,
            "EnableVirtualizationBasedSecurity",
            "VBS:EnableVirtualizationBasedSecurity",
        )
    {
        report.warnings.push(format!("VBS:Configured={enabled}"));
    }
    // Keep the raw policy values, including 2 (enabled without UEFI lock in
    // the CSP) and unrecognized values. No inferred policy precedence here.
    sources.policy = observe(
        report,
        &mut warnings,
        "HVCI:GroupPolicy",
        read(POLICY, POLICY_NAME),
    )
    .flatten();
    sources.mdm_policy = observe(
        report,
        &mut warnings,
        "HVCI:PolicyManager",
        read(MDM, POLICY_NAME),
    )
    .flatten();
    let mut note = |message: String| {
        report.warnings.push(message.clone());
        warnings.push(message);
    };
    let live = match (sources.wmi_running, sources.volatile_enabled) {
        (Some(wmi), Some(volatile)) if wmi != volatile => {
            note(format!(
                "HVCI:RuntimeConflict:WMI={wmi}:Volatile={volatile}"
            ));
            None
        }
        (None, None) => {
            if sources.wmi_configured.is_some()
                || sources.scenario_enabled.is_some()
                || sources.policy.is_some()
                || sources.mdm_policy.is_some()
            {
                note("HVCI:ConfigurationOnly".into());
            }
            None
        }
        (wmi, volatile) => wmi.or(volatile),
    };
    report.flags.hvci_memory_integrity = live;
    report.flags.vbs_status = vbs_status(status, live).into();
    sources.warnings = warnings;
    report.flags.hvci_sources = Some(sources);
}

fn vbs_status(status: Option<u32>, live_hvci: Option<bool>) -> &'static str {
    match status {
        Some(0) => "Disabled",
        Some(1) => "EnabledNotRunning",
        Some(2) => "Running",
        _ if live_hvci == Some(true) => "Running",
        _ => "Unknown",
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: one successful CoInitializeEx on this thread. All local
        // COM interfaces go out of scope before this guard.
        unsafe { CoUninitialize() };
    }
}

struct Runtime {
    vbs: Result<u32>,
    configured: Result<bool>,
    running: Result<bool>,
}

fn runtime_status() -> Result<Runtime> {
    // SAFETY: thread-local initialization with the reserved parameter null.
    // If the caller already owns an STA, reuse it without uninitializing it.
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _apartment = if init == RPC_E_CHANGED_MODE {
        None
    } else {
        init.ok()?;
        Some(Apartment)
    };
    // SAFETY: active COM apartment; no aggregation, binding requests IWbemLocator.
    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)? };
    let empty = BSTR::new();
    // SAFETY: live BSTR arguments, local machine, current identity. Explicitly
    // bound the connection wait; do not change process-wide COM security.
    let services = unsafe {
        locator.ConnectServer(
            &BSTR::from(r"ROOT\Microsoft\Windows\DeviceGuard"),
            &empty,
            &empty,
            &empty,
            WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
            &empty,
            None,
        )?
    };
    // SAFETY: use only the local WMI proxy and current credentials.
    unsafe {
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
    }
    // SAFETY: local read-only WQL, with both strings live for the call.
    let results = unsafe {
        services.ExecQuery(
            &BSTR::from("WQL"),
            // Read the instance first. An older provider lacking one property
            // must still return its other properties.
            &BSTR::from("SELECT * FROM Win32_DeviceGuard"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?
    };
    let mut rows = [None];
    let mut count = 0;
    // SAFETY: the binding derives the capacity from rows; timeout is in ms.
    unsafe { results.Next(3_000, &mut rows, &mut count) }.ok()?;
    let row = rows[0]
        .as_ref()
        .filter(|_| count == 1)
        .ok_or(ERROR_NOT_FOUND)?;
    let property = |name: PCWSTR| -> Result<VARIANT> {
        let mut value = VARIANT::default();
        // SAFETY: static wide property name and initialized empty VARIANT,
        // including any returned SAFEARRAY cleared on drop by windows-rs.
        unsafe { row.Get(name, 0, &mut value, None, None)? };
        Ok(value)
    };
    Ok(decode_runtime(
        property(w!("VirtualizationBasedSecurityStatus")),
        property(w!("SecurityServicesConfigured")),
        property(w!("SecurityServicesRunning")),
    ))
}

// A missing or malformed property cannot invalidate its siblings.
fn decode_runtime(
    vbs: Result<VARIANT>,
    configured: Result<VARIANT>,
    running: Result<VARIANT>,
) -> Runtime {
    let vbs = vbs.and_then(|value| {
        if !matches!(value.vt(), VT_I4 | VT_UI4) {
            return Err(ERROR_INVALID_DATA.into());
        }
        match u32::try_from(&value)? {
            status @ 0..=2 => Ok(status),
            _ => Err(ERROR_INVALID_DATA.into()),
        }
    });
    Runtime {
        vbs,
        configured: configured.and_then(|value| contains_hvci(&value)),
        running: running.and_then(|value| contains_hvci(&value)),
    }
}

fn contains_hvci(value: &VARIANT) -> Result<bool> {
    // CIM uint32 arrays may be marshalled as signed Automation integers.
    // Require an owned array, excluding VT_BYREF and variant arrays.
    if ![VT_ARRAY | VT_I4, VT_ARRAY | VT_UI4].contains(&value.vt()) {
        return Err(ERROR_INVALID_DATA.into());
    }
    // SAFETY: the discriminant identifies parray. Its owning VARIANT is
    // borrowed throughout the calls and no pointer escapes this function.
    let array = unsafe { value.Anonymous.Anonymous.Anonymous.parray };
    if array.is_null() {
        return Err(ERROR_INVALID_DATA.into());
    }
    // SAFETY: valid SAFEARRAY from WMI. Require exactly one dimension and
    // four-byte elements before reading bounds and copying into a u32.
    let (lower, upper) = unsafe {
        if SafeArrayGetDim(array) != 1 || SafeArrayGetElemsize(array) != size_of::<u32>() as u32 {
            return Err(ERROR_INVALID_DATA.into());
        }
        (SafeArrayGetLBound(array, 1)?, SafeArrayGetUBound(array, 1)?)
    };
    let count = i64::from(upper) - i64::from(lower) + 1;
    if !(0..=1024).contains(&count) {
        return Err(ERROR_INVALID_DATA.into());
    }
    let mut found = false;
    for index in lower..=upper {
        let mut service = 0u32;
        // SAFETY: one in-bounds index, one verified DWORD output. OleAut
        // locks and unlocks the array around the element copy.
        unsafe { SafeArrayGetElement(array, &index, (&raw mut service).cast())? };
        // Service ID 0 is the explicit "no services" sentinel. Keep new
        // positive service IDs forward compatible without treating them as 2.
        if (service == 0 && count > 1)
            || (value.vt() == (VT_ARRAY | VT_I4) && service > i32::MAX as u32)
        {
            return Err(ERROR_INVALID_DATA.into());
        }
        found |= service == 2;
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::ManuallyDrop;
    use windows::Win32::System::{
        Ole::{SafeArrayCreateVector, SafeArrayPutElement},
        Variant::{VARENUM, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0},
    };

    fn services(kind: VARENUM, lower: i32, ids: &[u32]) -> VARIANT {
        assert!(matches!(kind, VT_I4 | VT_UI4));
        // SAFETY: create an in-memory DWORD vector and immediately transfer
        // sole ownership to the matching VARIANT for automatic destruction.
        let array = unsafe { SafeArrayCreateVector(kind, lower, ids.len() as u32) };
        assert!(!array.is_null());
        let value = VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_ARRAY | kind,
                    Anonymous: VARIANT_0_0_0 { parray: array },
                    ..Default::default()
                }),
            },
        };
        for (offset, id) in ids.iter().enumerate() {
            let index = lower + offset as i32;
            // SAFETY: one index per allocated element, matching DWORD type.
            unsafe { SafeArrayPutElement(array, &index, std::ptr::from_ref(id).cast()) }.unwrap();
        }
        value
    }

    fn runtime(configured: bool, running: bool) -> Runtime {
        Runtime {
            vbs: Ok(2),
            configured: Ok(configured),
            running: Ok(running),
        }
    }

    fn capture(
        runtime: Result<Runtime>,
        read: impl Fn(&str, &str) -> Result<Option<u32>>,
    ) -> PlatformReport {
        let mut report = PlatformReport::default();
        apply_sources(&mut report, runtime, read, Ok(None));
        report
    }

    #[test]
    fn key_timestamp_retains_filetime_precision_and_is_independent_of_state() {
        assert!(filetime_utc(0).is_err());
        assert!(filetime_utc(u64::MAX).is_err());
        let utc = filetime_utc(133_485_408_001_234_567).unwrap();
        assert_eq!(utc, "2024-01-01T00:00:00.123456700Z");
        let mut report = PlatformReport::default();
        apply_sources(
            &mut report,
            Ok(runtime(false, false)),
            |_, _| Ok(None),
            Ok(Some(utc.clone())),
        );
        let sources = report.flags.hvci_sources.unwrap();
        assert_eq!(sources.scenario_key_utc, Some(utc));
        assert_eq!(sources.scenario_enabled, None);
        assert_eq!(sources.wmi_running, Some(false));

        let mut report = PlatformReport::default();
        apply_sources(
            &mut report,
            Ok(runtime(true, true)),
            |_, _| Ok(None),
            Err(windows::Win32::Foundation::ERROR_ACCESS_DENIED.into()),
        );
        let sources = report.flags.hvci_sources.unwrap();
        assert_eq!(sources.scenario_key_utc, None);
        assert_eq!(sources.wmi_running, Some(true));
        assert_eq!(sources.warnings, ["HVCI:Scenario.LastWriteTime:0x80070005"]);
    }

    #[test]
    fn configured_and_running_decode_independently_of_vbs_and_each_other() {
        let pending = decode_runtime(
            Ok(VARIANT::from(2i32)),
            Ok(services(VT_UI4, -2, &[1, 2])),
            Ok(services(VT_I4, 1, &[1])),
        );
        let report = capture(Ok(pending), |_, _| Ok(None));
        let sources = report.flags.hvci_sources.unwrap();
        assert_eq!(report.flags.vbs_status, "Running");
        assert_eq!(sources.wmi_configured, Some(true));
        assert_eq!(sources.wmi_running, Some(false));
        assert_eq!(report.flags.hvci_memory_integrity, Some(false));
        assert!(sources.warnings.is_empty());

        let incomplete = decode_runtime(
            Ok(VARIANT::from(9u32)),
            Err(ERROR_NOT_FOUND.into()),
            Ok(services(VT_I4, 4, &[3, 7])),
        );
        let report = capture(Ok(incomplete), |_, _| Ok(None));
        let sources = report.flags.hvci_sources.unwrap();
        assert_eq!(report.flags.vbs_status, "Unknown");
        assert_eq!(sources.wmi_configured, None);
        assert_eq!(sources.wmi_running, Some(false));
        assert_eq!(sources.warnings.len(), 2);
        assert!(
            sources
                .warnings
                .iter()
                .any(|w| w.starts_with("Win32_DeviceGuard.VirtualizationBasedSecurityStatus:"))
        );
    }

    #[test]
    fn live_service_array_wins_even_when_policy_differs() {
        for (kind, lower, ids, expected) in [
            (VT_I4, 0, &[0][..], false),
            (VT_UI4, -3, &[1, 3, 2], true),
            (VT_I4, 5, &[1, 3, 7], false),
        ] {
            let live = contains_hvci(&services(kind, lower, ids)).unwrap();
            assert_eq!(live, expected);
            let report = capture(Ok(runtime(!expected, live)), |key, _| {
                Ok((key == SCENARIO).then_some(u32::from(!expected)))
            });
            let sources = report.flags.hvci_sources.unwrap();
            assert_eq!(sources.wmi_running, Some(expected));
            assert_eq!(sources.wmi_configured, Some(!expected));
            assert_eq!(sources.scenario_enabled, Some(!expected));
            assert_eq!(sources.volatile_enabled, None);
            assert_eq!(report.flags.vbs_status, "Running");
            assert_eq!(report.flags.hvci_memory_integrity, Some(expected));
            assert!(report.warnings.is_empty());
        }
    }

    #[test]
    fn missing_or_invalid_service_array_keeps_vbs_and_marks_policy_fallback() {
        assert!(contains_hvci(&VARIANT::default()).is_err());
        assert!(contains_hvci(&VARIANT::from(2u32)).is_err());
        assert!(contains_hvci(&services(VT_I4, 0, &[2, 0])).is_err());
        assert!(contains_hvci(&services(VT_I4, 0, &[u32::MAX])).is_err());
        assert!(contains_hvci(&services(VT_I4, 0, &[2; 1025])).is_err());
        for enabled in [true, false] {
            let report = capture(
                Ok(Runtime {
                    running: Err(ERROR_NOT_FOUND.into()),
                    ..runtime(enabled, false)
                }),
                |key, _| Ok((key == SCENARIO).then_some(u32::from(enabled))),
            );
            let sources = report.flags.hvci_sources.unwrap();
            assert_eq!(report.flags.vbs_status, "Running");
            assert_eq!(report.flags.hvci_memory_integrity, None);
            assert_eq!(sources.wmi_running, None);
            assert_eq!(sources.wmi_configured, Some(enabled));
            assert_eq!(sources.scenario_enabled, Some(enabled));
            assert!(
                sources
                    .warnings
                    .iter()
                    .any(|s| s.starts_with("Win32_DeviceGuard.SecurityServicesRunning:"))
            );
            assert!(
                sources
                    .warnings
                    .contains(&"HVCI:ConfigurationOnly".to_string())
            );
            assert_eq!(sources.warnings, report.warnings);
        }
    }

    #[test]
    fn unavailable_wmi_preserves_volatile_state_and_distinguishes_denial() {
        use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
        for volatile in [None, Some(false), Some(true)] {
            let report = capture(Err(ERROR_ACCESS_DENIED.into()), |key, name| {
                match (key, name) {
                    (CI_STATE, "HVCIEnabled") => Ok(volatile.map(u32::from)),
                    (GUARD, "EnableVirtualizationBasedSecurity") => Ok(Some(1)),
                    (SCENARIO, "Enabled") => Ok(Some(1)),
                    (POLICY, POLICY_NAME) => Err(ERROR_ACCESS_DENIED.into()),
                    (MDM, POLICY_NAME) => Ok(None),
                    _ => panic!("unexpected registry read"),
                }
            });
            let sources = report.flags.hvci_sources.unwrap();
            assert_eq!(sources.wmi_configured, None);
            assert_eq!(sources.wmi_running, None);
            assert_eq!(sources.volatile_enabled, volatile);
            assert_eq!(sources.policy, None);
            assert_eq!(sources.mdm_policy, None);
            assert_eq!(report.flags.hvci_memory_integrity, volatile);
            assert_eq!(
                report.flags.vbs_status,
                if volatile == Some(true) {
                    "Running"
                } else {
                    "Unknown"
                }
            );
            assert_eq!(
                report.permission_warnings,
                [
                    "Win32_DeviceGuard:0x80070005",
                    "HVCI:GroupPolicy:0x80070005"
                ]
            );
            assert!(
                report
                    .permission_warnings
                    .iter()
                    .all(|w| sources.warnings.contains(w))
            );
            assert_eq!(
                sources
                    .warnings
                    .iter()
                    .any(|w| w == "HVCI:ConfigurationOnly"),
                volatile.is_none()
            );
        }
    }

    #[test]
    fn contradictory_runtime_sources_retain_both_without_picking_a_winner() {
        for running in [true, false] {
            let report = capture(Ok(runtime(true, running)), |key, _| {
                Ok((key == CI_STATE).then_some(u32::from(!running)))
            });
            let sources = report.flags.hvci_sources.unwrap();
            assert_eq!(report.flags.hvci_memory_integrity, None);
            assert_eq!(sources.wmi_running, Some(running));
            assert_eq!(sources.volatile_enabled, Some(!running));
            assert_eq!(sources.warnings.len(), 1);
            assert!(sources.warnings[0].starts_with("HVCI:RuntimeConflict:"));
            assert_eq!(sources.warnings, report.warnings);
        }
    }

    #[test]
    fn policy_values_are_raw_and_configuration_errors_leave_live_sources_intact() {
        for (policy, mdm) in [(0, 1), (2, 0), (1, 2), (99, 100)] {
            let report = capture(
                Ok(Runtime {
                    configured: Err(ERROR_INVALID_DATA.into()),
                    ..runtime(false, false)
                }),
                |key, name| match (key, name) {
                    (CI_STATE, "HVCIEnabled") => Ok(Some(0)),
                    (SCENARIO, "Enabled") => Ok(Some(2)),
                    (POLICY, POLICY_NAME) => Ok(Some(policy)),
                    (MDM, POLICY_NAME) => Ok(Some(mdm)),
                    _ => panic!("unexpected registry read"),
                },
            );
            let sources = report.flags.hvci_sources.unwrap();
            assert_eq!(sources.policy, Some(policy));
            assert_eq!(sources.mdm_policy, Some(mdm));
            assert_eq!(sources.scenario_enabled, None);
            assert_eq!(sources.wmi_configured, None);
            assert_eq!(sources.volatile_enabled, Some(false));
            assert_eq!(sources.wmi_running, Some(false));
            assert_eq!(report.flags.hvci_memory_integrity, Some(false));
            assert_eq!(
                sources.warnings,
                [
                    "Win32_DeviceGuard.SecurityServicesConfigured:0x8007000D",
                    "HVCI:Scenario.Enabled:0x8007000D"
                ]
            );
        }
    }

    #[test]
    fn runtime_values_are_not_guessed_from_configuration() {
        assert_eq!(vbs_status(Some(0), None), "Disabled");
        assert_eq!(vbs_status(Some(1), Some(false)), "EnabledNotRunning");
        assert_eq!(vbs_status(Some(2), Some(false)), "Running");
        assert_eq!(vbs_status(None, Some(true)), "Running");
        assert_eq!(vbs_status(None, Some(false)), "Unknown");
        assert_eq!(vbs_status(Some(42), None), "Unknown");
    }
}
