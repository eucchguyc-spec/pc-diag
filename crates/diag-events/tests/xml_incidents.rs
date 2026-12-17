//! Exercise the actual XML decoder, grouping and summary together.
use chrono::{DateTime, TimeDelta, Utc};
use diag_events::{Evidence, correlate, parse_event_xml};
use diag_model::{DiagnosticTag, EventsReport, IncidentCategory::*, RawEventRecord};

const POWER: &str = "Microsoft-Windows-Kernel-Power";
const WHEA: &str = "Microsoft-Windows-WHEA-Logger";
const WER: &str = "Microsoft-Windows-WER-SystemErrorReporting";

fn event(offset: i64, provider: &str, id: u32, data: &str) -> RawEventRecord {
    let time = DateTime::<Utc>::UNIX_EPOCH + TimeDelta::seconds(offset);
    let xml = format!(
        r#"<Event xmlns="http://schemas.microsoft.com/win/2004/08/events/event">
        <System><Provider Name="{provider}"/><EventID>{id}</EventID><Level>2</Level>
        <TimeCreated SystemTime="{}"/></System>
        <EventData>{data}</EventData></Event>"#,
        time.to_rfc3339()
    );
    parse_event_xml(&xml, false).unwrap()
}

fn power(code: u32, button: u64) -> RawEventRecord {
    event(
        0,
        POWER,
        41,
        &format!(
            r#"<Data Name="BugcheckCode">{code}</Data>
        <Data Name="SleepInProgress">0</Data>
        <Data Name="PowerButtonTimestamp">{button}</Data>"#
        ),
    )
}

fn report(events: Vec<RawEventRecord>) -> EventsReport {
    correlate(Evidence {
        events,
        ..Evidence::default()
    })
}

#[test]
fn kp41_priority_matrix_and_time_boundaries() {
    let display = |time| event(time, "Display", 4101, "<Data>nvlddmkm</Data>");
    let whea18 = || event(-10, WHEA, 18, "<Data Name='ApicId'>3</Data>");
    let bug = || {
        event(
            10,
            WER,
            1001,
            r#"<Data Name="param1">0x00000116 (0x1, 0x2, 0x3, 0x4)</Data><Data Name="param2">C:\Windows\Minidump\test.dmp</Data>"#,
        )
    };
    let cases = [
        (vec![power(0, 0)], SuddenPowerLoss),
        (vec![power(0, 0), display(1)], SuddenPowerLoss),
        (vec![power(0, 0), display(-60)], PowerDropGpuTimeout),
        (vec![power(0, 0), whea18()], WheaHardwareError),
        (
            vec![power(0, 0), whea18(), display(-5)],
            PowerDropGpuTimeout,
        ),
        (
            vec![power(0, 0), event(-1, WHEA, 17, "")],
            PowerDropGpuTimeout,
        ),
        (vec![power(0, 1)], ForcedPowerOff),
        (vec![power(0, u64::MAX), display(-60)], ForcedPowerOff),
        (vec![power(0x116, 1), display(-1)], Bsod),
        (vec![power(0, 1), bug()], Bsod),
    ];
    for (events, expected) in cases {
        let count = events.len();
        let has_driver = events.iter().any(|event| event.event_id == 4101);
        let report = report(events);
        assert_eq!(report.incidents.len(), 1, "{expected:?}");
        let incident = &report.incidents[0];
        assert_eq!(incident.category, expected);
        assert_eq!(incident.related_events.len(), count);
        assert_eq!(report.summary.by_category[&expected], 1);
        assert!(incident.tags.contains(&expected.into()));
        if expected == ForcedPowerOff {
            assert_eq!(incident.tags.contains(&DiagnosticTag::GpuTdr), has_driver);
        }
        if expected == Bsod {
            assert_eq!(incident.primary_code, "0x00000116");
            assert_eq!(incident.bugcheck_name.as_deref(), Some("VIDEO_TDR_FAILURE"));
        }
    }
}

#[test]
fn standalone_sources_and_device_fields() {
    let cases = [
        ("Display", 4101, "<Data>nvlddmkm</Data>", GpuTdr, "nvlddmkm"),
        ("nvlddmkm", 0, "", GpuTdr, "nvlddmkm"),
        (
            "nvlddmkm",
            153,
            r"<Data>\Device\Video6</Data>",
            GpuTdr,
            r"\Device\Video6",
        ),
        (
            "amdwddmg",
            122,
            r"<Data>\DEVICE\Video2</Data>",
            GpuTdr,
            r"\DEVICE\Video2",
        ),
        ("amdwddmg", 301, "", GpuTdr, "amdwddmg"),
        (
            WHEA,
            17,
            "<Data Name='VendorID'>8086</Data><Data Name='DeviceID'>1234</Data>",
            WheaHardwareError,
            "8086",
        ),
        (
            WHEA,
            18,
            "<Data Name='ApicId'>52</Data>",
            WheaHardwareError,
            "52",
        ),
        (
            WHEA,
            19,
            "<Data Name='ApicId'>31</Data>",
            WheaHardwareError,
            "31",
        ),
        (
            "stornvme",
            129,
            r"<Data>\Device\RaidPort1</Data>",
            StorageResetError,
            "RaidPort1",
        ),
        (
            "disk",
            153,
            r"<Data Name='DeviceName'>\Device\Harddisk0</Data>",
            StorageResetError,
            "Harddisk0",
        ),
        ("Ntfs", 55, "<Data>C:</Data>", StorageResetError, "C:"),
    ];
    for (provider, id, data, expected, device) in cases {
        let report = report(vec![event(0, provider, id, data)]);
        assert_eq!(report.incidents.len(), 1, "{provider}/{id}");
        let incident = &report.incidents[0];
        assert_eq!(incident.category, expected);
        assert!(incident.device_or_file.as_deref().unwrap().contains(device));
    }
}

#[test]
fn normal_shutdown_never_counts_as_an_incident_even_inside_a_window() {
    let shutdown = event(
        -1,
        "User32",
        1074,
        "<Data Name='param1'>shutdown.exe</Data><Data Name='param4'>0x80020010</Data><Data Name='param5'>restart</Data>",
    );
    assert!(report(vec![shutdown.clone()]).incidents.is_empty());
    let report = report(vec![
        shutdown,
        power(0, 0),
        event(0, "EventLog", 6008, "<Data>03:30</Data>"),
    ]);
    assert_eq!(report.summary.normal_shutdown_count, 1);
    assert_eq!(report.incidents.len(), 1);
    assert_eq!(report.incidents[0].category, SuddenPowerLoss);
    assert_eq!(
        report.ungrouped_events[0].fields["ProcessName"],
        "shutdown.exe"
    );
}

#[test]
fn adjacent_windows_do_not_grow_and_incidents_are_newest_first() {
    let report = report(vec![
        event(-61, "Display", 4101, ""),
        event(-60, "Display", 4101, ""),
        power(0, 0),
        event(11, "BugCheck", 1001, "<Data>0x124</Data>"),
    ]);
    let categories: Vec<_> = report.incidents.iter().map(|i| i.category).collect();
    assert_eq!(categories, [Bsod, PowerDropGpuTimeout, GpuTdr]);
}
