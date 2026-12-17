//! Phase 1 evidence and linkage. A record attached to an incident keeps its
//! own UTC time and severity, even when the anchor belongs to another lane.
use super::{
    identity,
    records::{self, alias, number, severity, summary},
};
use TimelineKind::{Error, Warning};
use TimelineLane::*;
use diag_model::{
    EventsReport, MinidumpSummary, RawEventRecord, TimelineConfig, TimelineEntry, TimelineKind,
    TimelineLane, WerReportSummary,
};

type Fault = (TimelineLane, TimelineKind, String, Option<String>, String);

pub(super) fn fault(record: &mut RawEventRecord) -> Option<Fault> {
    let id = record.event_id;
    let provider = record.provider.as_str();
    let is = |s: &str| provider.eq_ignore_ascii_case(s);
    let fields = &mut record.fields;
    let kind = if record.level >= 3 { Warning } else { Error };
    let (lane, kind, name, keys) = match id {
        41 if is("Microsoft-Windows-Kernel-Power") => {
            alias(fields, "BugcheckCode", &["param1"]);
            alias(fields, "PowerButtonTimestamp", &["param7"]);
            alias(fields, "SleepInProgress", &["param6"]);
            let text = summary(
                "Unexpected restart",
                fields,
                &[
                    ("BugcheckCode", "Bugcheck"),
                    ("PowerButtonTimestamp", "PowerButtonTimestamp"),
                    ("SleepInProgress", "Sleep"),
                ],
            );
            return Some((
                BootPower,
                Error,
                "Kernel-Power 41".into(),
                Some("KP41".into()),
                text,
            ));
        }
        6008 if is("EventLog") => (
            BootPower,
            Error,
            "EventLog",
            &[
                ("UnexpectedShutdownDate", "Date"),
                ("UnexpectedShutdownTime", "Time"),
            ][..],
        ),
        1001 if is("BugCheck") || is("Microsoft-Windows-WER-SystemErrorReporting") => {
            alias(fields, "BugcheckCode", &[]);
            for i in 1..=4 {
                alias(
                    fields,
                    &format!("P{i}"),
                    &[&format!("Parameter{i}"), &format!("BugcheckParameter{i}")],
                );
            }
            let code = fields
                .get("BugcheckCode")
                .and_then(|s| number(s))
                .filter(|v| *v != 0)
                .map(|v| format!("0x{v:08X}"));
            let text = summary(
                code.as_deref().unwrap_or("BugCheck"),
                fields,
                &[("DumpFile", "Dump")],
            );
            return Some((BsodKernel, Error, "BugCheck 1001".into(), code, text));
        }
        17..=19 if is("Microsoft-Windows-WHEA-Logger") => (
            WheaPcie,
            if id == 18 { Error } else { kind },
            "WHEA",
            &[
                ("ApicId", "APIC"),
                ("MCABank", "Bank"),
                ("VendorId", "VEN"),
                ("DeviceId", "DEV"),
                ("PrimaryDeviceName", "Device"),
            ][..],
        ),
        4101 if is("Display") => (GpuDisplay, kind, "Display", &[("DriverName", "Driver")][..]),
        0 | 13 | 14 | 153 if is("nvlddmkm") => (
            GpuDisplay,
            kind,
            "nvlddmkm",
            &[("DeviceName", "Device"), ("param2", "Data")][..],
        ),
        _ if is("amdwddmg") => (
            GpuDisplay,
            kind,
            "amdwddmg",
            &[("DeviceName", "Device"), ("param2", "Data")][..],
        ),
        129 if is("stornvme") => (StorageIo, kind, "stornvme", &[("DeviceName", "Device")][..]),
        7 | 11 | 51 | 153 if is("disk") => (
            StorageIo,
            kind,
            "disk",
            &[
                ("DeviceName", "Device"),
                ("DiskNumber", "Disk"),
                ("LogicalBlockAddress", "LBA"),
            ][..],
        ),
        55 | 137 if is("Ntfs") || is("Microsoft-Windows-Ntfs") => {
            (StorageIo, kind, "NTFS", &[("DeviceName", "Volume")][..])
        }
        _ => return None,
    };
    let source = format!("{name} {id}");
    let code = if name == "amdwddmg" {
        name.to_owned()
    } else {
        source.clone()
    };
    let text = summary(&source, fields, keys);
    Some((lane, kind, source, Some(code), text))
}

fn artifact(live: bool, code: Option<u32>) -> (TimelineLane, Option<String>) {
    let code = code.filter(|v| *v != 0);
    if live {
        let lane = match code {
            Some(0x117 | 0x141 | 0x193 | 0x1A8 | 0x1B8) => GpuDisplay,
            Some(0x144) => UsbPnp,
            _ => BsodKernel,
        };
        (lane, code.map(|n| format!("LKE 0x{n:X}")))
    } else {
        (BsodKernel, code.map(|n| format!("0x{n:08X}")))
    }
}

fn dump(d: &MinidumpSummary, incident_id: Option<&str>) -> TimelineEntry {
    let path = d.file_path.replace('/', "\\").to_ascii_lowercase();
    let live = path.contains("\\livekernelreports\\")
        || d.file_name.to_ascii_uppercase().starts_with("WATCHDOG");
    let (lane, code) = artifact(live, d.bugcheck_code);
    let mut details = records::Fields::from([
        ("FileName".into(), d.file_name.clone()),
        ("FilePath".into(), d.file_path.clone()),
        ("FileSizeBytes".into(), d.file_size_bytes.to_string()),
    ]);
    if let Some(n) = d.bugcheck_code {
        details.insert("BugcheckCode".into(), format!("0x{n:08X}"));
    }
    if let Some(name) = &d.bugcheck_name {
        details.insert("BugcheckName".into(), name.clone());
    }
    if let Some(error) = &d.parse_error {
        details.insert("ParseError".into(), error.clone());
    } else {
        for (i, value) in d.params.iter().enumerate() {
            details.insert(format!("P{}", i + 1), format!("0x{value:016X}"));
        }
    }
    let kind = if live { Warning } else { Error };
    TimelineEntry {
        id: identity(
            'd',
            d.timestamp_utc,
            [d.file_path.as_str(), d.file_name.as_str()],
        ),
        timestamp_utc: d.timestamp_utc,
        channel: None,
        event_record_id: None,
        lane,
        kind,
        severity: severity(kind),
        source: if live { "WATCHDOG" } else { "Minidump" }.into(),
        summary: summary(
            code.as_deref().unwrap_or_default(),
            &details,
            &[("FileName", ""), ("ParseError", "Parse")],
        ),
        code,
        details,
        incident_id: incident_id.map(str::to_owned),
    }
}

fn wer(w: &WerReportSummary, incident_id: Option<&str>) -> TimelineEntry {
    let live = w.event_type.eq_ignore_ascii_case("LiveKernelEvent");
    let value = w.code.as_deref().and_then(|s| {
        let s = s.trim();
        u32::from_str_radix(
            s.strip_prefix("0x")
                .or_else(|| s.strip_prefix("0X"))
                .unwrap_or(s),
            16,
        )
        .ok()
    });
    let (lane, code) = artifact(live, value);
    let mut details = w.params.clone();
    // Never trust a parameter named FilePath as an archive location.
    details.remove("FilePath");
    if let Some(path) = &w.file_path {
        details.insert("FilePath".into(), path.clone());
    }
    if let Some(channel) = &w.channel {
        details.insert("System.Channel".into(), channel.clone());
        details.insert("System.Provider".into(), "Windows Error Reporting".into());
        details.insert("System.EventID".into(), "1001".into());
    }
    if let Some(id) = w.event_record_id {
        details.insert("EventRecordID".into(), id.to_string());
    }
    details.insert("ArchiveName".into(), w.archive_name.clone());
    details.insert("EventType".into(), w.event_type.clone());
    if let Some(c) = &w.code {
        details.insert("Code".into(), c.clone());
    }
    let kind = if live { Warning } else { Error };
    TimelineEntry {
        id: identity(
            'w',
            w.timestamp_utc,
            [w.archive_name.as_str(), w.event_type.as_str()],
        ),
        timestamp_utc: w.timestamp_utc,
        channel: w.channel.clone(),
        event_record_id: w.event_record_id,
        lane,
        kind,
        severity: severity(kind),
        source: if live {
            code.clone().unwrap_or_else(|| "LiveKernelEvent".into())
        } else {
            "WER BlueScreen".into()
        },
        summary: summary(
            code.as_deref().unwrap_or_default(),
            &details,
            &[("ArchiveName", "Archive")],
        ),
        code,
        details,
        incident_id: incident_id.map(str::to_owned),
    }
}

pub(super) fn append(report: &EventsReport, out: &mut Vec<TimelineEntry>, config: &TimelineConfig) {
    let groups = report
        .incidents
        .iter()
        .map(|incident| {
            (
                Some(incident.id.as_str()),
                &incident.related_events,
                &incident.related_dumps,
                &incident.related_wer,
            )
        })
        .chain([(
            None,
            &report.ungrouped_events,
            &report.ungrouped_dumps,
            &report.ungrouped_wer,
        )]);
    for (id, events, dumps, reports) in groups {
        out.extend(events.iter().filter_map(|e| {
            let raw = RawEventRecord {
                timestamp_utc: e.timestamp_utc,
                provider: e.provider.clone(),
                event_id: e.event_id,
                channel: e.channel.clone(),
                event_record_id: e.event_record_id,
                level: e.level,
                fields: e.fields.clone(),
                raw_xml: None,
            };
            records::entry(raw, config, id)
        }));
        out.extend(dumps.iter().map(|d| dump(d, id)));
        out.extend(reports.iter().map(|w| wer(w, id)));
    }
}
