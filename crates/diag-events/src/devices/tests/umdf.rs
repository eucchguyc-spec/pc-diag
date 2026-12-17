use super::*;
use crate::{ActivityLog, build_unified_timeline};
use diag_model::{TimelineKind, TimelineLane};

fn sample() -> Vec<RawEventRecord> {
    // Deliberately in reverse delivery order. 10118 has no instance ID.
    [
        ("Microsoft-Windows-Kernel-PnP",219,353,3,"43.6465914",r#"<Data Name="DriverName">ROOT\DISPLAY\0000</Data><Data Name="FailureName">\Driver\WUDFRd</Data><Data Name="Status">3221226341</Data>"#),
        ("Microsoft-Windows-DriverFrameworks-UserMode",10118,352,4,"43.6441724",""),
        ("Microsoft-Windows-Kernel-General",12,330,4,"42.0770749",""),
    ].into_iter().map(|(provider,id,record,level,t,fields)| {
        crate::eventlog::decode_channel_xml(&format!(r#"<Event><System>
            <Provider Name="{provider}"/><EventID>{id}</EventID><Level>{level}</Level>
            <TimeCreated SystemTime="2025-03-04T04:12:{t}Z"/>
            <EventRecordID>{record}</EventRecordID><Execution ProcessID="4" ThreadID="520"/>
            <Channel>System</Channel></System><EventData>{fields}</EventData></Event>"#)).unwrap()
    }).collect()
}

fn capture(rows: Vec<RawEventRecord>) -> UsbPnpEvidence {
    let now = rows[0].timestamp_utc + TimeDelta::hours(1);
    analyze_records(rows, now)
}

#[test]
fn keep_ordinary_warnings_when_attribution_is_ambiguous() {
    for case in 0..15 {
        let mut rows = sample();
        match case {
            0 => {
                rows.remove(2);
            }
            1 => {
                rows.remove(1);
            }
            2 => rows[1].provider = "Unrelated".into(),
            3 => rows[1].channel = Some("Application".into()),
            4 => rows[1].timestamp_utc += TimeDelta::seconds(1),
            5 => rows[2].timestamp_utc -= TimeDelta::seconds(60),
            6 => {
                rows[1].fields.insert(crate::umdf::TID.into(), "521".into());
            }
            7 => {
                rows[0].fields.insert(crate::umdf::PID.into(), "8".into());
            }
            8 => {
                rows[0]
                    .fields
                    .insert("FailureName".into(), r"\Driver\Different".into());
            }
            9 => {
                rows[0].fields.insert("Status".into(), "0xC0000005".into());
            }
            10 => {
                rows[0].fields.remove("DriverName");
            }
            11 => {
                rows[1].event_record_id = None;
            }
            12 => {
                rows[1].timestamp_utc -= TimeDelta::seconds(1);
            }
            13 | 14 => {
                let mut boundary = rows[2].clone();
                boundary.event_id = if case == 13 { 13 } else { 12 };
                boundary.timestamp_utc = rows[0].timestamp_utc - TimeDelta::milliseconds(1);
                rows.push(boundary);
            }
            _ => unreachable!(),
        }
        let out = capture(rows);
        assert_eq!(out.events.len(), 1, "case {case}");
        assert!(out.events[0].umdf_boot.is_none(), "case {case}");
        assert_eq!(out.events[0].kind, "DriverLoadFailed219");
    }
}

#[test]
fn a_second_219_cannot_reuse_one_retry_and_payload_cannot_supply_execution() {
    let mut rows = sample();
    let mut later = rows[0].clone();
    later.timestamp_utc += TimeDelta::milliseconds(1);
    later.event_record_id = Some(354);
    rows.push(later);
    let out = capture(rows);
    assert_eq!(out.events.len(), 2);
    assert!(out.events[0].umdf_boot.is_none());
    assert!(out.events[1].umdf_boot.is_some());
    let forged = crate::eventlog::decode_channel_xml(
        r#"<Event><System>
        <Provider Name="Microsoft-Windows-DriverFrameworks-UserMode"/><EventID>10118</EventID>
        <TimeCreated SystemTime="2025-03-04T04:12:43.6441724Z"/>
        <EventRecordID>352</EventRecordID><Level>4</Level><Channel>System</Channel></System>
        <EventData><Data Name="System.Execution.ProcessID">4</Data>
        <Data Name="System.Execution.ThreadID">520</Data></EventData></Event>"#,
    )
    .unwrap();
    let mut rows = sample();
    rows[1] = forged;
    assert!(capture(rows).events[0].umdf_boot.is_none());
}

#[test]
fn exact_inclusive_time_limits_with_hex_status() {
    let mut rows = sample();
    rows[0].fields.insert("Status".into(), "0xc0000365".into());
    rows[1].timestamp_utc = rows[0].timestamp_utc - TimeDelta::seconds(1);
    rows[2].timestamp_utc = rows[0].timestamp_utc - TimeDelta::seconds(60);
    assert!(capture(rows.clone()).events[0].umdf_boot.is_some());
    rows[1].timestamp_utc -= TimeDelta::nanoseconds(100);
    assert!(capture(rows).events[0].umdf_boot.is_none());
}

#[test]
fn same_execution_near_boot_is_timing_evidence_not_proof_of_recovery() {
    let out = capture(sample());
    assert!(out.disconnect_counts.is_empty());
    assert_eq!(out.events.len(), 1);
    let event = &out.events[0];
    assert_eq!(event.kind, "DriverLoadFailed219");
    assert_eq!(event.event_record_id, Some(353));
    let m = event
        .umdf_boot
        .as_ref()
        .expect("missing evidence of the SCM retry");
    assert_eq!((m.boot_record_id, m.retry_record_id), (330, 352));
    assert_eq!((m.process_id, m.thread_id), (4, 520));
    assert_eq!((m.after_boot_ms, m.after_retry_us), (1569, 2419));
    assert_eq!(m.current_status, None);
    assert!(event.summary.contains("0xC0000365"));
    assert!(event.summary.contains("10118"));
}

#[test]
fn timeline_retains_warning_with_boot_and_retry_anchors() {
    let report = build_unified_timeline(
        7,
        &Default::default(),
        ActivityLog {
            records: sample(),
            ..Default::default()
        },
        None,
    );
    let rows = &report.entries;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].event_record_id, Some(352));
    assert_eq!(rows[1].kind, TimelineKind::Activity);
    let e = &rows[2];
    assert_eq!(e.kind, TimelineKind::Warning);
    assert_eq!(e.lane, TimelineLane::DriverService);
    assert_eq!(e.details["UMDF.RetryRecordID"], "352");
    assert_eq!(e.details["UMDF.BootRecordID"], "330");
    assert_eq!(e.details["Status"], "3221226341");
    assert_eq!(e.event_record_id, Some(353));
    assert!(e.summary.contains("10118"));
}
