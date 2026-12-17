//! Provider-specific aliases. Keep original insertion strings, including
//! localized text, beside stable keys for offline inspection and code lookup.
use super::{activity, evidence, identity};
use diag_model::{
    BootMode, RawEventRecord, Severity, ShutdownOrigin, TimelineConfig, TimelineEntry,
    TimelineKind, TimelineLane,
};
use std::collections::BTreeMap;

pub(super) type Fields = BTreeMap<String, String>;
use TimelineKind::{Activity, Error, Warning};
use TimelineLane::*;

pub(super) fn number(s: &str) -> Option<u32> {
    let s = s.trim();
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => s.parse().ok(),
    }
}

fn process_image(s: &str) -> &str {
    // Classic 1074 includes "path\process.exe (HOST)". Use the terminal
    // filename, without testing arbitrary substrings in a directory name.
    let s = s.trim();
    let path = s
        .rsplit_once(" (")
        .filter(|_| s.ends_with(')'))
        .map_or(s, |(path, _)| path);
    path.trim()
        .trim_matches('"')
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
}

/// Deterministic origin from the 1074 executable or an exact OS reason.
/// Localized ReasonText never participates in the decision.
pub fn classify_shutdown_origin(process: &str, reason_code: Option<u32>) -> ShutdownOrigin {
    use ShutdownOrigin::*;
    let image = process_image(process).to_ascii_lowercase();
    if matches!(
        reason_code,
        Some(0x80020003 | 0x80020010 | 0x80020011 | 0x80020012 | 0x00020003 | 0x00020010)
    ) {
        return WindowsUpdate;
    }
    match image.as_str() {
        "mousocoreworker.exe"
        | "tiworker.exe"
        | "trustedinstaller.exe"
        | "musnotificationux.exe"
        | "wuauclt.exe" => WindowsUpdate,
        "explorer.exe" | "runtimebroker.exe" | "startmenuexperiencehost.exe" | "winlogon.exe" => {
            UserInitiated
        }
        "svchost.exe" | "services.exe" | "lsass.exe" | "csrss.exe" | "wininit.exe"
        | "shutdown.exe" | "smss.exe" | "dllhost.exe" | "taskhostw.exe" | "rundll32.exe"
        | "sihost.exe" | "wmiprvse.exe" => SystemOrUnknown,
        name if name.ends_with(".exe") => InstallerOrApp,
        _ => SystemOrUnknown,
    }
}

pub(super) fn alias(fields: &mut Fields, key: &str, names: &[&str]) {
    if fields.get(key).is_some_and(|s| !s.trim().is_empty()) {
        return;
    }
    if let Some(value) = std::iter::once(key)
        .chain(names.iter().copied())
        .find_map(|name| {
            fields
                .iter()
                .find(|(k, v)| k.eq_ignore_ascii_case(name) && !v.trim().is_empty())
                .map(|(_, v)| v.clone())
        })
    {
        fields.insert(key.into(), value);
    }
}

pub(super) fn summary(title: &str, fields: &Fields, keys: &[(&str, &str)]) -> String {
    let mut line = title.to_string();
    for &(key, label) in keys {
        let Some(value) = fields.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            continue;
        };
        if !line.is_empty() {
            line.push_str(" | ");
        }
        if !label.is_empty() {
            line.push_str(label);
            line.push_str(": ");
        }
        // The full value is retained in details. Do not propagate control
        // sequences from a process, service or path into a terminal row.
        let mut chars = value.chars();
        line.extend(
            chars
                .by_ref()
                .take(180)
                .map(|c| if c.is_control() { ' ' } else { c }),
        );
        if chars.next().is_some() {
            line.push('…');
        }
    }
    line
}

pub(super) fn severity(kind: TimelineKind) -> Severity {
    match kind {
        Error => Severity::Fail,
        Warning => Severity::Warn,
        Activity => Severity::Info,
    }
}

fn shutdown(fields: &mut Fields) -> String {
    for (key, param) in [
        ("ProcessName", "param1"),
        ("ReasonText", "param3"),
        ("ReasonCode", "param4"),
        ("ShutdownType", "param5"),
        ("User", "param7"),
    ] {
        alias(fields, key, &[param]);
    }
    let process = fields
        .get("ProcessName")
        .map(|s| process_image(s))
        .unwrap_or_default();
    let reason = fields.get("ReasonCode").and_then(|s| number(s));
    let origin = classify_shutdown_origin(process, reason);
    if !process.is_empty() {
        fields.insert("ProcessImage".into(), process.into());
    }
    fields.insert("ShutdownOrigin".into(), format!("{origin:?}"));
    summary(
        &format!("{origin:?}"),
        fields,
        &[
            ("ShutdownType", "Type"),
            ("ProcessImage", "Proc"),
            ("ReasonCode", "Code"),
        ],
    )
}

fn boot(fields: &mut Fields) -> String {
    alias(fields, "BootType", &["param1"]);
    let mode = match fields.get("BootType").and_then(|s| number(s)) {
        Some(0) => BootMode::ColdBoot,
        Some(1) => BootMode::FastStartup,
        Some(2) => BootMode::HibernateResume,
        _ => BootMode::Unknown,
    };
    fields.insert("BootMode".into(), format!("{mode:?}"));
    summary(&format!("{mode:?}"), fields, &[("BootType", "BootType")])
}

fn wake(fields: &mut Fields) -> String {
    alias(fields, "WakeSourceType", &["WakeType"]);
    alias(fields, "WakeSourceText", &["WakeSource", "WakeSourceName"]);
    alias(fields, "Reason", &["ExitReason"]);
    // Some Kernel-Power variants omit the wake device entirely. Do not
    // infer a source from adjacent events or from a zero-valued placeholder.
    summary(
        "Wake",
        fields,
        &[
            ("WakeSourceType", "Type"),
            ("WakeSourceText", "Source"),
            ("WakeTimerOwner", "Timer"),
            ("Reason", "Reason"),
        ],
    )
}

fn driver(fields: &mut Fields, id: u32) -> String {
    if id == 20001 {
        alias(
            fields,
            "DriverName",
            &["InfName", "DriverInfPath", "param1"],
        );
        alias(fields, "DriverVersion", &["Version", "param2"]);
        alias(
            fields,
            "DeviceInstanceId",
            &["DeviceInstancePath", "DeviceId", "param4"],
        );
        alias(fields, "InstallStatus", &["param9"]);
    } else {
        alias(
            fields,
            "DeviceInstanceId",
            &[
                "DeviceInstance",
                "DeviceInstancePath",
                "InstanceId",
                "DeviceId",
                "DeviceInstanceName",
                "param1",
            ],
        );
        alias(
            fields,
            "DriverName",
            &["InfName", "DriverInfPath", "param2"],
        );
        alias(fields, "DriverVersion", &["Version"]);
        alias(fields, "InstallStatus", &["Status"]);
    }
    let title = match id {
        20001 => "Driver installation",
        400 => "Device configured",
        _ => "Device started",
    };
    summary(
        title,
        fields,
        &[
            ("DriverName", "INF"),
            ("DriverVersion", "Version"),
            ("DeviceInstanceId", "Device"),
            ("InstallStatus", "Status"),
        ],
    )
}

fn churn(fields: &mut Fields, id: u32) -> String {
    if let Some(instance) = crate::pnp::instance(fields).map(str::to_owned) {
        fields.insert("DeviceInstanceId".into(), instance);
    }
    if id == 219
        && let Some(driver) = crate::pnp::driver(fields).map(str::to_owned)
    {
        fields.insert("FailureName".into(), driver);
    }
    alias(fields, "Problem", &["ProblemCode"]);
    alias(fields, "Status", &["ProblemStatus", "NTStatus"]);
    summary(
        "PnP",
        fields,
        &[
            ("DeviceInstanceId", "Device"),
            ("FailureName", "Driver"),
            ("Problem", "Problem"),
            ("Status", "Status"),
        ],
    )
}

fn update(fields: &mut Fields, id: u32) -> String {
    if id == 20 {
        alias(fields, "errorCode", &["param1"]);
        alias(fields, "updateTitle", &["param2"]);
    } else {
        alias(fields, "updateTitle", &["param1"]);
    }
    let result = match id {
        19 => "Installed",
        20 => "Installation failed",
        _ => "Installation started",
    };
    summary(
        result,
        fields,
        &[("updateTitle", ""), ("errorCode", "Error")],
    )
}

fn package(fields: &mut Fields) -> String {
    alias(
        fields,
        "PackageName",
        &[
            "identifier",
            "PackageIdentifier",
            "PackageIdentity",
            "packageAssembly",
            "param1",
        ],
    );
    alias(
        fields,
        "PackageState",
        &[
            "IntendedPackageStateTextized",
            "targetPackageStateTextized",
            "IntendedPackageState",
            "targetPackageState",
            "State",
            "Status",
            "param3",
            "param2",
        ],
    );
    // Modern Setup records use ErrorCode. Keep the original key spelling
    // and avoid case-only duplicates in PowerShell JSON consumers.
    let error = if fields.contains_key("errorCode") {
        "errorCode"
    } else {
        "ErrorCode"
    };
    alias(fields, error, &["param4"]);
    summary(
        "Servicing",
        fields,
        &[
            ("PackageName", ""),
            ("PackageState", "State"),
            (error, "Error"),
        ],
    )
}

fn service(fields: &mut Fields) -> String {
    for (key, param) in [
        ("ServiceName", "param1"),
        ("ImagePath", "param2"),
        ("ServiceType", "param3"),
        ("StartType", "param4"),
    ] {
        alias(fields, key, &[param]);
    }
    summary(
        "Service installed",
        fields,
        &[
            ("ServiceName", ""),
            ("ImagePath", "Image"),
            ("ServiceType", "Type"),
            ("StartType", "Start"),
        ],
    )
}

fn crash(fields: &mut Fields, id: u32) -> String {
    alias(
        fields,
        "AppName",
        &["ApplicationName", "ExeFileName", "param1"],
    );
    alias(fields, "AppVersion", &["ApplicationVersion", "param2"]);
    // In a hang record param4 can be a process ID, not a fault module.
    if id == 1000 {
        alias(fields, "FaultingModuleName", &["ModuleName", "param4"]);
        alias(fields, "ExceptionCode", &["param7"]);
    } else {
        alias(fields, "FaultingModuleName", &["ModuleName"]);
        alias(fields, "ExceptionCode", &[]);
    }
    summary(
        if id == 1000 { "Crash" } else { "Hang" },
        fields,
        &[
            ("AppName", ""),
            ("AppVersion", "Version"),
            ("FaultingModuleName", "Module"),
            ("ExceptionCode", "Exception"),
        ],
    )
}

fn activity_row(
    source: &str,
    id: u32,
    level: u8,
    fields: &mut Fields,
) -> (TimelineLane, TimelineKind, String) {
    let (lane, kind, summary) = match (source, id) {
        ("User32", 1074) => (BootPower, Activity, shutdown(fields)),
        ("Kernel-General", 12) => (BootPower, Activity, "OS start".into()),
        ("Kernel-General", 13) => (BootPower, Activity, "OS shutdown".into()),
        ("Kernel-Boot", 27) => (BootPower, Activity, boot(fields)),
        ("Kernel-Power", 42 | 506) => {
            alias(fields, "Reason", &["SleepReason", "EntryReason"]);
            (
                BootPower,
                Activity,
                summary(
                    if id == 42 { "Sleep" } else { "Modern Standby" },
                    fields,
                    &[("Reason", "Reason")],
                ),
            )
        }
        ("Kernel-Power", 107 | 507) | ("Power-Troubleshooter", 1) => {
            (BootPower, Activity, wake(fields))
        }
        ("WindowsUpdateClient", _) => (
            UpdateServicing,
            if id == 20 { Error } else { Activity },
            update(fields, id),
        ),
        ("Servicing", _) => (UpdateServicing, Activity, package(fields)),
        ("UserPnp", _) | ("Kernel-PnP", 400 | 410) => {
            let text = driver(fields, id);
            let failed = fields
                .get("InstallStatus")
                .and_then(|s| number(s))
                .is_some_and(|v| v != 0);
            (DriverService, if failed { Error } else { Activity }, text)
        }
        ("SCM", _) => (DriverService, Activity, service(fields)),
        ("UMDF", 10118) => (
            DriverService,
            Activity,
            "UMDF reflector waiting for Service Control Manager · retry scheduled".into(),
        ),
        ("Kernel-PnP", 219) => (DriverService, Warning, churn(fields, id)),
        ("AppError" | "AppHang", _) => (AppCrash, Error, crash(fields, id)),
        _ => (
            UsbPnp,
            if source == "Kernel-PnP" && id == 420 {
                Activity
            } else {
                Warning
            },
            churn(fields, id),
        ),
    };
    let kind = match level {
        1 | 2 => Error,
        3 if kind == Activity => Warning,
        _ => kind,
    };
    (lane, kind, summary)
}

pub(super) fn entry(
    mut event: RawEventRecord,
    config: &TimelineConfig,
    incident_id: Option<&str>,
) -> Option<TimelineEntry> {
    let id = event.event_id;
    let level = event.level;
    let at = event.timestamp_utc;
    let (channel, lane, kind, source, code, summary) =
        if let Some(s) = activity::selector(&event, config) {
            let (lane, kind, text) = activity_row(s.source, id, level, &mut event.fields);
            let source = format!("{} {id}", s.source);
            let code = if s.source == "USBHUB3" {
                s.source.to_owned()
            } else {
                source.clone()
            };
            (s.channel, lane, kind, source, Some(code), text)
        } else {
            let (lane, kind, source, code, text) = evidence::fault(&mut event)?;
            ("System", lane, kind, source, code, text)
        };
    let mut details = event.fields;
    let id_text = id.to_string();
    // Older reports still have a display channel inferred by the selector.
    // Only the actual native values supply the optional jump coordinates.
    let channel = event.channel.as_deref().unwrap_or(channel);
    let key = [channel, event.provider.as_str(), id_text.as_str()];
    if let Some(record_id) = event.event_record_id {
        details.insert("EventRecordID".into(), record_id.to_string());
    }
    let uid = if let Some(record) = details.get("EventRecordID").filter(|s| !s.is_empty()) {
        identity('e', at, key.into_iter().chain([record.as_str()]))
    } else {
        let level_text = level.to_string();
        identity(
            'e',
            at,
            key.into_iter()
                .chain([level_text.as_str()])
                .chain(details.iter().flat_map(|(k, v)| [k.as_str(), v.as_str()])),
        )
    };
    details.insert("System.Channel".into(), channel.into());
    details.insert("System.Provider".into(), event.provider);
    details.insert("System.EventID".into(), id_text);
    details.insert("System.Level".into(), level.to_string());
    Some(TimelineEntry {
        id: uid,
        channel: event.channel,
        event_record_id: event.event_record_id,
        timestamp_utc: at,
        lane,
        kind,
        severity: severity(kind),
        source,
        code,
        summary,
        details,
        incident_id: incident_id.map(str::to_owned),
    })
}
