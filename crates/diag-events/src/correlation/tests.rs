use super::*;
use IncidentCategory::*;

fn at(seconds: i64) -> Time {
    DateTime::UNIX_EPOCH + TimeDelta::seconds(seconds)
}

fn event(provider: &str, event_id: u32, seconds: i64) -> RawEventRecord {
    RawEventRecord {
        channel: None,
        event_record_id: None,
        timestamp_utc: at(seconds),
        provider: provider.into(),
        event_id,
        level: 2,
        fields: BTreeMap::new(),
        raw_xml: None,
    }
}

fn kp(seconds: i64) -> RawEventRecord {
    event("Microsoft-Windows-Kernel-Power", 41, seconds)
}

fn dump(seconds: i64, code: u32) -> MinidumpSummary {
    MinidumpSummary {
        file_name: format!("{code:x}.dmp"),
        file_path: format!(r"C:\Windows\{code:x}.dmp"),
        timestamp_utc: at(seconds),
        file_size_bytes: 8192,
        bugcheck_code: Some(code),
        bugcheck_name: None,
        params: [0; 4],
        parse_error: None,
    }
}

fn wer(seconds: i64, code: &str) -> WerReportSummary {
    WerReportSummary {
        file_path: None,
        channel: None,
        event_record_id: None,
        archive_name: format!("LiveKernelEvent_{code}"),
        timestamp_utc: at(seconds),
        event_type: "LiveKernelEvent".into(),
        code: Some(code.into()),
        params: BTreeMap::new(),
    }
}

#[test]
fn window_is_inclusive_and_does_not_expand_with_related_anchors() {
    let mut earlier = event("Display", 4101, -60);
    earlier.timestamp_utc -= TimeDelta::nanoseconds(1);
    let mut later = event("disk", 7, 10);
    later.timestamp_utc += TimeDelta::nanoseconds(1);
    let report = correlate(Evidence {
        events: vec![kp(0), earlier, later, event("BugCheck", 1001, 10)],
        wer: vec![wer(-60, "141")],
        ..Evidence::default()
    });
    let incidents = report.incidents;
    assert_eq!(
        incidents.iter().map(|i| i.category).collect::<Vec<_>>(),
        [StorageResetError, Bsod, GpuTdr]
    );
    assert_eq!(incidents[1].related_wer.len(), 1);
    assert_eq!(incidents[1].related_events.len(), 2);
}

#[test]
fn actual_minidump_beats_button_and_watchdog_does_not_count_as_a_crash_dump() {
    let mut power = kp(0);
    power
        .fields
        .insert("PowerButtonTimestamp".into(), u64::MAX.to_string());
    let report = correlate(Evidence {
        events: vec![power.clone()],
        live_dumps: vec![dump(-60, 0x141)],
        ..Evidence::default()
    });
    assert_eq!(
        report.incidents[0].tags,
        [DiagnosticTag::ForcedPowerOff, DiagnosticTag::GpuTdr]
    );
    assert_eq!(report.summary.by_category[&GpuTdr], 0);
    let report = correlate(Evidence {
        events: vec![power],
        dumps: vec![dump(10, 0x116)],
        live_dumps: vec![dump(-1, 0x141)],
        ..Evidence::default()
    });
    let incident = &report.incidents[0];
    assert_eq!(incident.category, Bsod);
    assert_eq!(incident.primary_code, "0x00000116");
    assert_eq!(incident.bugcheck_name.as_deref(), Some("VIDEO_TDR_FAILURE"));
    assert_eq!(incident.device_or_file.as_deref(), Some("116.dmp"));
    assert_eq!(incident.related_dumps.len(), 2);
}

#[test]
fn only_precursors_in_the_kp_rule_affect_classification() {
    for (offset, code, expected) in [
        (-60, "141", PowerDropGpuTimeout),
        (1, "141", SuddenPowerLoss),
        (-1, "117", SuddenPowerLoss),
        (-1, "193", SuddenPowerLoss),
    ] {
        let report = correlate(Evidence {
            events: vec![kp(0), event("Microsoft-Windows-WHEA-Logger", 18, 1)],
            wer: vec![wer(offset, code)],
            ..Evidence::default()
        });
        assert_eq!(report.incidents.len(), 1);
        assert_eq!(report.incidents[0].category, expected);
    }
}

#[test]
fn live_codes_are_hex_and_report_and_watchdog_share_one_incident() {
    for code in [0x117, 0x141, 0x193] {
        let report = correlate(Evidence {
            live_dumps: vec![dump(0, code)],
            wer: vec![wer(1, &format!("{code:x}"))],
            ..Evidence::default()
        });
        assert_eq!(report.incidents.len(), 1);
        let incident = &report.incidents[0];
        assert_eq!(incident.category, GpuTdr);
        assert_eq!(incident.primary_code, format!("LKE-{code:X}"));
        assert_eq!(incident.device_or_file, Some(format!("{code:x}.dmp")));
        assert_eq!(incident.related_wer.len(), 1);
        assert_eq!(incident.related_dumps.len(), 1);
    }
}

#[test]
fn wer_anchor_prefers_a_driver_over_an_unrelated_dump() {
    let mut driver = event("Display", 4101, -2);
    driver.fields.insert("DriverName".into(), "nvlddmkm".into());
    let report = correlate(Evidence {
        events: vec![driver],
        live_dumps: vec![dump(-1, 0x117)],
        wer: vec![wer(0, "141")],
        ..Evidence::default()
    });
    assert_eq!(
        report.incidents[0].device_or_file.as_deref(),
        Some("nvlddmkm")
    );
    assert_eq!(report.incidents[0].primary_code, "LKE-141");
}

#[test]
fn missing_record_id_does_not_shift_when_a_simultaneous_device_is_added() {
    use diag_model::{SnapshotDiff, SystemSnapshot};
    let snapshot = |devices: &[&str]| {
        let events = devices
            .iter()
            .map(|device| {
                let mut record = event("disk", 153, 0);
                record
                    .fields
                    .insert("DeviceName".into(), device.to_string());
                record
            })
            .collect();
        let report = correlate(Evidence {
            events,
            ..Evidence::default()
        });
        SystemSnapshot::new(at(1), 14, Some(report))
    };
    let old = snapshot(&["Disk2"]);
    let new = snapshot(&["Disk1", "Disk2"]);
    let diff = SnapshotDiff::between(&old, &new);
    assert_eq!(diff.new_incidents.len(), 1);
    assert_eq!(
        diff.new_incidents[0].device_or_file.as_deref(),
        Some("Disk1")
    );
}

#[test]
fn duplicate_native_record_chooses_fullest_copy_independent_of_input_order() {
    let mut old = kp(0);
    old.fields.insert("EventRecordID".into(), "48".into());
    let mut decoded = old.clone();
    decoded.fields.insert("BugcheckCode".into(), "278".into());
    let mut full = decoded.clone();
    full.raw_xml = Some("<Event/>".into());
    let mut events = vec![old, decoded, full.clone()];
    for _ in 0..2 {
        let report = correlate(Evidence {
            events: events.clone(),
            ..Evidence::default()
        });
        assert_eq!(report.incidents.len(), 1);
        assert_eq!(report.incidents[0].category, Bsod);
        assert_eq!(report.incidents[0].related_events, [full.clone()]);
        events.reverse();
    }
}

#[test]
fn overlapping_kp_windows_assign_each_record_once_to_nearest_transition() {
    let report = correlate(Evidence {
        events: vec![
            kp(0),
            kp(12),
            event("Display", 4101, 9),
            event("EventLog", 6008, 1),
        ],
        ..Evidence::default()
    });
    assert_eq!(report.incidents.len(), 2);
    assert_eq!(report.incidents[0].category, PowerDropGpuTimeout);
    assert_eq!(report.incidents[1].category, SuddenPowerLoss);
    assert!(report.incidents.iter().all(|i| i.related_events.len() == 2));
}

#[test]
fn nearest_gpu_wins_over_whea_and_the_id_ignores_evidence_and_xml() {
    let baseline = correlate(Evidence {
        events: vec![kp(0)],
        ..Evidence::default()
    });
    let mut power = kp(0);
    power.raw_xml = Some("<Event/>".into());
    let mut events = vec![
        event("Microsoft-Windows-WHEA-Logger", 18, -1),
        event("nvlddmkm", 14, -31),
        power,
        event("amdwddmg", 22, -5),
    ];
    let report = correlate(Evidence {
        events: events.clone(),
        ..Evidence::default()
    });
    events.reverse();
    assert_eq!(
        report,
        correlate(Evidence {
            events,
            ..Evidence::default()
        })
    );
    let incident = &report.incidents[0];
    assert_eq!(incident.id, baseline.incidents[0].id);
    assert_eq!(incident.category, PowerDropGpuTimeout);
    assert_eq!(incident.device_or_file.as_deref(), Some("amdwddmg"));
}

#[test]
fn simultaneous_distinct_records_survive_but_exact_duplicates_do_not() {
    let mut a = event("disk", 153, 0);
    a.fields.insert("EventRecordID".into(), "123".into());
    let mut b = a.clone();
    b.fields.insert("EventRecordID".into(), "124".into());
    let report = correlate(Evidence {
        events: vec![a.clone(), b, a, event("nvlddmkm", 153, 0)],
        ..Evidence::default()
    });
    assert_eq!(report.summary.by_category[&StorageResetError], 2);
    assert_eq!(report.summary.by_category[&GpuTdr], 1);
    assert_ne!(report.incidents[1].id, report.incidents[2].id);
}

#[test]
fn typed_native_coordinates_distinguish_equal_time_events_without_field_duplicates() {
    let mut first = event("disk", 153, 0);
    first.channel = Some("System".into());
    first.event_record_id = Some(42);
    let mut second = first.clone();
    second.event_record_id = Some(43);
    let mut other = first.clone();
    other.channel = Some("Other".into());
    let report = correlate(Evidence {
        events: vec![first.clone(), second, other, first],
        ..Default::default()
    });
    assert_eq!(report.incidents.len(), 3);
    assert!(
        report
            .incidents
            .iter()
            .any(|i| i.id.ends_with("/disk/153/42"))
    );
    assert!(
        report
            .incidents
            .iter()
            .any(|i| i.id.ends_with("/Other/disk/153/42"))
    );
    assert!(
        report
            .incidents
            .iter()
            .any(|i| i.id.ends_with("/disk/153/43"))
    );
}

#[test]
fn unmatched_evidence_and_collection_errors_remain_queryable() {
    let report = correlate(Evidence {
        events: vec![event("User32", 1074, 0), event("EventLog", 6008, 1)],
        dumps: vec![dump(0, 0x124)],
        wer: vec![wer(0, "999")],
        permission_warnings: vec!["System".into(), "System".into()],
        collection_errors: vec!["InvalidEventXml".into()],
        ..Evidence::default()
    });
    assert!(report.incidents.is_empty());
    assert_eq!(report.summary.normal_shutdown_count, 1);
    assert_eq!(report.ungrouped_events.len(), 2);
    assert_eq!(report.ungrouped_dumps.len(), 1);
    assert_eq!(report.ungrouped_wer.len(), 1);
    assert_eq!(report.summary.permission_warnings, ["System"]);
    assert_eq!(report.collection_errors, ["InvalidEventXml"]);
}
