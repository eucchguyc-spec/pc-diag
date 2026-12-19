use std::collections::BTreeMap;

use chrono::DateTime;
use diag_model::{
    EventsReport, Incident, IncidentCategory, MinidumpSummary, RawEventRecord, Severity,
    SnapshotDiff, SystemSnapshot, WerReportSummary,
};

fn incident(id: &str, category: IncidentCategory) -> Incident {
    Incident {
        id: id.into(),
        timestamp_utc: DateTime::UNIX_EPOCH,
        category,
        severity: Severity::Fail,
        tags: vec![category.into()],
        primary_code: "KP41".into(),
        bugcheck_name: None,
        device_or_file: None,
        related_events: vec![],
        related_dumps: vec![],
        related_wer: vec![],
    }
}

fn snapshot(incidents: Vec<Incident>, shutdowns: u32) -> SystemSnapshot {
    let mut report = EventsReport {
        incidents,
        ..Default::default()
    };
    report.summary.normal_shutdown_count = shutdowns;
    for item in &report.incidents {
        *report.summary.by_category.entry(item.category).or_default() += 1;
    }
    SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, Some(report))
}

#[test]
fn snapshot_round_trips_all_evidence_and_omits_unused_sections() {
    let mut bsod = incident("event-41", IncidentCategory::Bsod);
    bsod.bugcheck_name = Some("VIDEO_TDR_FAILURE".into());
    bsod.primary_code = "0x00000116".into();
    bsod.related_events.push(RawEventRecord {
        channel: Some("System".into()),
        event_record_id: Some(89),
        timestamp_utc: "2026-01-01T00:00:00.1234567Z".parse().unwrap(),
        provider: "Microsoft-Windows-Kernel-Power".into(),
        event_id: 41,
        level: 1,
        fields: BTreeMap::from([("BugcheckCode".into(), "278".into())]),
        raw_xml: Some("<Event/>".into()),
    });
    bsod.related_dumps.push(MinidumpSummary {
        file_name: "測試.dmp".into(),
        file_path: r"C:\Windows\Minidump\測試.dmp".into(),
        timestamp_utc: bsod.timestamp_utc,
        file_size_bytes: 4096,
        bugcheck_code: Some(0x116),
        bugcheck_name: bsod.bugcheck_name.clone(),
        params: [0, 1, 2, u64::MAX],
        parse_error: None,
    });
    bsod.related_wer.push(WerReportSummary {
        file_path: Some(r"C:\WER\BlueScreen_116\Report.wer".into()),
        channel: None,
        event_record_id: None,
        archive_name: "BlueScreen_116".into(),
        timestamp_utc: bsod.timestamp_utc,
        event_type: "BlueScreen".into(),
        code: Some("116".into()),
        params: BTreeMap::from([("P1".into(), "0".into())]),
    });
    let original = snapshot(vec![bsod], 2);
    let json = serde_json::to_value(&original).unwrap();
    assert_eq!(json["schema_version"], 1);
    for field in ["storage", "gpu", "platform", "session"] {
        assert!(json.get(field).is_none());
    }
    assert_eq!(
        serde_json::from_value::<SystemSnapshot>(json).unwrap(),
        original
    );
}

#[test]
fn pre_jump_snapshot_does_not_promote_legacy_field_strings_to_native_targets() {
    let json = r#"{
        "schema_version":1,"captured_at_utc":"2026-02-02T01:02:03Z","lookback_days":14,
        "events":{"summary":{"by_category":{},"normal_shutdown_count":0,"permission_warnings":[]},
            "incidents":[],"ungrouped_events":[{
                "timestamp_utc":"2026-02-01T01:00:00Z","provider":"disk","event_id":153,
                "level":3,"fields":{"EventRecordID":"22","Channel":"System"}
            }],
            "ungrouped_wer":[{
                "archive_name":"Application:1001:75","timestamp_utc":"2026-02-01T00:00:00Z",
                "event_type":"LiveKernelEvent","code":"141","params":{}
            }]},
        "timeline":{"entries":[{"id":"e1","source":"disk 153",
            "details":{"System.Channel":"System","EventRecordID":"22"}}]},
        "correlations":{"drives":[{"device_index":1,"disk_153":1}],"gpus":[{"display_4101":1}]}
    }"#;
    let old: SystemSnapshot = serde_json::from_str(json).unwrap();
    let events = old.events.as_ref().unwrap();
    let raw = &events.ungrouped_events[0];
    let wer = &events.ungrouped_wer[0];
    let row = &old.timeline.as_ref().unwrap().entries[0];
    assert_eq!(raw.fields["EventRecordID"], "22");
    assert!(raw.channel.is_none() && raw.event_record_id.is_none());
    assert!(wer.channel.is_none() && wer.event_record_id.is_none() && wer.file_path.is_none());
    assert!(row.channel.is_none() && row.event_record_id.is_none());
    let summary = old.correlations.as_ref().unwrap();
    assert!(summary.drives[0].event_locations.is_empty());
    assert!(summary.gpus[0].event_locations.is_empty() && summary.gpus[0].wer_paths.is_empty());
    let serialized = serde_json::to_value(&old).unwrap();
    for row in [
        &serialized["events"]["ungrouped_events"][0],
        &serialized["timeline"]["entries"][0],
        &serialized["events"]["ungrouped_wer"][0],
    ] {
        assert!(row.get("channel").is_none() && row.get("event_record_id").is_none());
    }
}

#[test]
fn event_scope_exposes_different_windows_and_partial_sources_without_changing_ids() {
    let mut a = snapshot(vec![], 0);
    let mut b = snapshot(vec![incident("older", IncidentCategory::Bsod)], 0);
    a.lookback_days = 7;
    b.lookback_days = 30;
    a.events
        .as_mut()
        .unwrap()
        .collection_errors
        .push("test".into());
    let d = SnapshotDiff::between(&a, &b);
    let scope = d.event_scope.as_ref().unwrap();
    assert_eq!((scope.old_days, scope.new_days), (7, 30));
    assert!(scope.old_partial && !scope.new_partial);
    assert_eq!(d.new_incidents[0].id, "older");
    let mut legacy = serde_json::to_value(&d).unwrap();
    legacy.as_object_mut().unwrap().remove("event_scope");
    assert!(
        serde_json::from_value::<SnapshotDiff>(legacy)
            .unwrap()
            .event_scope
            .is_none()
    );
    b.events = None;
    assert!(SnapshotDiff::between(&a, &b).event_scope.is_none());
}

#[test]
fn diff_returns_signed_changes_and_only_unseen_ids() {
    let common = incident("existing", IncidentCategory::ForcedPowerOff);
    let old = snapshot(
        vec![common.clone(), incident("expired", IncidentCategory::Bsod)],
        u32::MAX,
    );
    let added = incident("new", IncidentCategory::SuddenPowerLoss);
    let new = snapshot(vec![added.clone(), common], 1);
    let diff = SnapshotDiff::between(&old, &new);
    assert_eq!(diff.normal_shutdown_delta, 1 - i64::from(u32::MAX));
    assert_eq!(diff.by_category_delta[&IncidentCategory::ForcedPowerOff], 0);
    assert_eq!(diff.by_category_delta[&IncidentCategory::Bsod], -1);
    assert_eq!(
        diff.by_category_delta[&IncidentCategory::SuddenPowerLoss],
        1
    );
    assert_eq!(diff.new_incidents, [added]);
}

#[test]
fn diff_preserves_missing_report_and_permission_warnings() {
    let old = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, None);
    let mut report = EventsReport::default();
    report.summary.permission_warnings.push("Minidump".into());
    let new = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, Some(report));
    let diff = SnapshotDiff::between(&old, &new);
    assert!(diff.old_summary.is_none());
    assert_eq!(diff.new_summary.unwrap().permission_warnings, ["Minidump"]);
    assert_eq!(diff.by_category_delta.len(), 7);
    assert!(diff.by_category_delta.values().all(|count| *count == 0));
    assert!(diff.new_incidents.is_empty());
}

#[test]
fn matching_id_does_not_hide_changed_tags_or_expired_evidence() {
    let original = incident("same", IncidentCategory::ForcedPowerOff);
    let mut changed = original.clone();
    changed.tags.push(diag_model::DiagnosticTag::GpuTdr);
    let old = snapshot(
        vec![original, incident("expired", IncidentCategory::Bsod)],
        0,
    );
    let new = snapshot(vec![changed], 0);
    let diff = SnapshotDiff::between(&old, &new);
    assert!(diff.new_incidents.is_empty());
    let delta = diff.event_changes.unwrap();
    assert!(
        delta
            .iter()
            .any(|d| d.target == "same" && d.field == "tag" && d.new == "GpuTdr")
    );
    assert!(
        delta
            .iter()
            .any(|d| d.target == "expired" && d.field == "incident" && d.new.is_null())
    );
}
