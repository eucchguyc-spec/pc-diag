//! Offline replay of older snapshots and mixed evidence from Phase 6.
use chrono::DateTime;
use diag_core::{diff_snapshots, write_snapshot_markdown};
use diag_events::{ActivityLog, build_unified_timeline};
use diag_model::{
    OverallReadiness, PlatformReport, RawEventRecord, ReadinessCheckItem, ReadinessStatus,
    SnapshotDiff, SystemSnapshot, TimelineEntry, UnifiedTimelineReport, ValorantReadinessReport,
};
use serde_json::json;

fn legacy() -> SystemSnapshot {
    // Literal pre-upgrade payload. Round-tripping a current fixture could
    // otherwise hide a newly required deserialization field.
    serde_json::from_str(
        r#"{
        "schema_version":1, "captured_at_utc":"2026-01-15T00:00:00Z", "lookback_days":14,
        "events":{"summary":{"by_category":{"GpuTdr":0},"normal_shutdown_count":1,
                  "permission_warnings":[]},"incidents":[]},
        "platform":{"flags":{"hvci_memory_integrity":false},
                    "include_disabled":true, "device_problems":[]},
        "storage":[], "warnings":[]
    }"#,
    )
    .unwrap()
}

#[test]
fn phase5_json_loads_diffs_and_round_trips_without_inventing_measurements() {
    let old = legacy();
    let original = json!(old);
    assert!(original.get("timeline").is_none());
    assert!(original["platform"].get("valorant_readiness").is_none());
    let mut new = legacy();
    new.events.as_mut().unwrap().summary.normal_shutdown_count += 1;
    let d = diff_snapshots(&old, &new);
    assert_eq!(d.normal_shutdown_delta, 1);
    assert_eq!(d.platform_changes, Some(vec![]));
    let json = json!(d);
    assert!(json.get("valorant_changes").is_none() && json.get("timeline_changes").is_none());
    assert_eq!(serde_json::from_value::<SnapshotDiff>(json).unwrap(), d);
    new.timeline = Some(Default::default());
    new.platform.as_mut().unwrap().valorant_readiness = Some(Default::default());
    assert_eq!(diff_snapshots(&old, &new), d);
    let reverse = diff_snapshots(&new, &old);
    assert!(reverse.valorant_changes.is_none() && reverse.timeline_changes.is_none());
    let mut out = vec![];
    write_snapshot_markdown(&mut out, &old).unwrap();
    let md = String::from_utf8(out).unwrap();
    assert!(!md.contains("## Timeline") && !md.contains("## Valorant"));
}

fn sample() -> SystemSnapshot {
    let mut snapshot = legacy();
    let report = ValorantReadinessReport {
        overall: OverallReadiness::NotReady,
        blocker_count: 1,
        warning_count: 1,
        checks: vec![
            ReadinessCheckItem {
                id: "secure_boot".into(),
                label: "Secure Boot".into(),
                status: ReadinessStatus::Fail,
                observed_value: "Disabled".into(),
                check_location: Some("BIOS > Security".into()),
                related_code: Some("VAN9003".into()),
                ..Default::default()
            },
            ReadinessCheckItem {
                id: "hvci".into(),
                label: "HVCI".into(),
                status: ReadinessStatus::Warn,
                observed_value: "Off".into(),
                check_location: Some("Core isolation".into()),
                related_code: Some("VAN9005".into()),
                ..Default::default()
            },
            ReadinessCheckItem {
                id: "tpm".into(),
                label: "TPM".into(),
                status: ReadinessStatus::Pass,
                observed_value: "2.0".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    snapshot.platform = Some(PlatformReport {
        valorant_readiness: Some(report),
        ..Default::default()
    });
    snapshot.timeline = Some(UnifiedTimelineReport {
        lookback_days: 14,
        ..Default::default()
    });
    snapshot
}

#[test]
fn readiness_changes_follow_ids_across_order_and_label_changes() {
    let old = sample();
    let mut new = sample();
    let r = new
        .platform
        .as_mut()
        .unwrap()
        .valorant_readiness
        .as_mut()
        .unwrap();
    r.checks.reverse();
    r.checks[0].label = "TPM 2.0".into();
    r.checks[1].check_location = Some("Core isolation > Memory integrity".into());
    assert_eq!(diff_snapshots(&old, &new).valorant_changes, Some(vec![]));
    let r = new
        .platform
        .as_mut()
        .unwrap()
        .valorant_readiness
        .as_mut()
        .unwrap();
    r.overall = OverallReadiness::Ready;
    r.blocker_count = 0;
    r.warning_count = 0;
    for (item, value) in r.checks[1..].iter_mut().zip(["Running", "Enabled"]) {
        item.observed_value = value.into();
        item.status = ReadinessStatus::Pass;
        item.related_code = None;
        item.check_location = None;
    }
    let rows = diff_snapshots(&old, &new).valorant_changes.unwrap();
    for (target, field, before, after) in [
        ("Valorant", "overall", "NotReady", "Ready"),
        ("Secure Boot", "observed_value", "Disabled", "Enabled"),
        ("HVCI", "observed_value", "Off", "Running"),
        ("HVCI", "status", "Warn", "Pass"),
    ] {
        assert!(
            rows.iter().any(|r| r.target == target
                && r.field == field
                && r.old == before
                && r.new == after),
            "{target} {field}"
        );
    }
    assert!(!rows.iter().any(|r| r.target.starts_with("TPM")));
}

#[test]
fn new_installations_exclude_backfill_starts_errors_and_package_staging() {
    let mut old = sample();
    old.timeline
        .as_mut()
        .unwrap()
        .channel_warnings
        .push("Setup:Disabled".into());
    let mut new = sample();
    new.lookback_days = 30;
    new.captured_at_utc += chrono::TimeDelta::hours(1);
    let raw = |seconds, provider: &str, event_id, key: &str, value: &str| RawEventRecord {
        channel: None,
        event_record_id: None,
        timestamp_utc: old.captured_at_utc + chrono::TimeDelta::seconds(seconds),
        provider: format!("Microsoft-Windows-{provider}"),
        event_id,
        level: 4,
        fields: [(key.into(), value.into())].into(),
        raw_xml: None,
    };
    let mut service = raw(9, "SCM", 7045, "ServiceName", "Example");
    service.provider = "Service Control Manager".into();
    let mut failed_package = raw(13, "Servicing", 2, "IntendedPackageState", "5112");
    failed_package
        .fields
        .insert("ErrorCode".into(), "0x5".into());
    let mut updated = raw(6, "Kernel-PnP", 400, "DriverName", "network.inf");
    updated.fields.insert("DeviceUpdated".into(), "true".into());
    updated.fields.insert("Status".into(), "0x00000000".into());
    let activity = ActivityLog {
        records: vec![
            raw(
                -20 * 86400,
                "WindowsUpdateClient",
                19,
                "updateTitle",
                "KB-old",
            ),
            raw(-5, "Servicing", 2, "PackageState", "Installed"),
            raw(1, "WindowsUpdateClient", 19, "updateTitle", "KB-new"),
            raw(2, "WindowsUpdateClient", 20, "updateTitle", "KB-failure"),
            raw(3, "WindowsUpdateClient", 43, "updateTitle", "KB-start"),
            raw(4, "UserPnp", 20001, "DriverName", "example.inf"),
            raw(5, "UserPnp", 20001, "InstallStatus", "0x5"),
            updated,
            raw(7, "Kernel-PnP", 410, "DriverName", "network.inf"),
            raw(8, "Servicing", 2, "IntendedPackageState", "5112"),
            service,
            raw(10, "Servicing", 2, "IntendedPackageStateTextized", "Staged"),
            raw(11, "Servicing", 2, "IntendedPackageStateTextized", "Absent"),
            raw(
                12,
                "Servicing",
                2,
                "IntendedPackageStateTextized",
                "Installed",
            ),
            failed_package,
            raw(14, "Kernel-PnP", 400, "DeviceUpdated", "false"),
            raw(15, "Kernel-PnP", 400, "Status", "0x5"),
            raw(16, "Servicing", 2, "IntendedPackageState", "0x000013F8"),
        ],
        channel_warnings: vec![],
    };
    let mut timeline = build_unified_timeline(30, &Default::default(), activity, None);
    timeline
        .entries
        .push(timeline.entries.last().unwrap().clone());
    new.timeline = Some(timeline);
    let changes = diff_snapshots(&old, &new).timeline_changes.unwrap();
    assert_eq!(
        changes
            .iter()
            .map(|c| c.target.as_str())
            .collect::<Vec<_>>(),
        [
            "WindowsUpdateClient 19",
            "UserPnp 20001",
            "Kernel-PnP 400",
            "Servicing 2",
            "SCM 7045",
            "Servicing 2",
            "Servicing 2"
        ]
    );
    assert!(changes[0].new.as_str().unwrap().contains("KB-new"));
    assert!(changes.iter().all(|c| c.old.is_null()));
    assert_eq!(diff_snapshots(&new, &new).timeline_changes, Some(vec![]));
}

#[test]
fn markdown_limits_history_and_escapes_all_rows_without_raw_details() {
    let mut snapshot = sample();
    let timeline = snapshot.timeline.as_mut().unwrap();
    for i in 0..102 {
        timeline.entries.push(TimelineEntry {
            timestamp_utc: DateTime::from_timestamp(i, 0).unwrap(),
            summary: format!("KB-{i:03} | <record>\nText"),
            details: [("Device".into(), "raw-device-id".into())].into(),
            ..Default::default()
        });
    }
    timeline.channel_warnings.push("Setup:Disabled".into());
    let mut out = vec![];
    write_snapshot_markdown(&mut out, &snapshot).unwrap();
    let md = String::from_utf8(out).unwrap();
    for text in [
        "## Valorant Readiness",
        "NotReady | 1 | 1",
        "Secure Boot | Disabled | FAIL | VAN9003 | BIOS &gt; Security",
        "Off | WARN | VAN9005 | Core isolation",
        "## Timeline",
        "102 | 100",
        r"KB-101 \| &lt;record&gt; Text",
        "Setup:Disabled",
    ] {
        assert!(md.contains(text), "{text}");
    }
    assert!(!md.contains("raw-device-id") && !md.contains("KB-001"));
    assert_eq!(md.matches("KB-").count(), 100);
    assert!(md.find("KB-002") < md.find("KB-101"));
    assert!(md.lines().all(|line| line.is_empty()
        || line.starts_with('#')
        || (line.starts_with('|') && line.ends_with('|'))));
}

#[test]
fn hvci_handbook_revision_is_not_a_setting_change() {
    use diag_model::{DiagnosticTag::HvciOff, HvciReport, HvciState};
    let mut a = sample();
    let report = a
        .platform
        .as_mut()
        .unwrap()
        .valorant_readiness
        .as_mut()
        .unwrap();
    report.checks[1].tag = Some(HvciOff);
    report.checks[1].observed_value = "Off · VBS Running · Platform Disabled".into();
    let mut b = a.clone();
    let report = b
        .platform
        .as_mut()
        .unwrap()
        .valorant_readiness
        .as_mut()
        .unwrap();
    report.checks[1].observed_value = "Off (setting) · VBS Running".into();
    report.checks[1].related_code = Some("VAN: RESTRICTION: 5".into());
    report.hvci = Some(HvciReport {
        state: HvciState::OffBySetting,
        ..Default::default()
    });
    let h = report.hvci.as_mut().unwrap();
    h.sources.scenario_enabled = Some(false);
    h.history.readable = true;
    assert_eq!(diff_snapshots(&a, &b).valorant_changes, Some(vec![]));
    assert_eq!(diff_snapshots(&b, &a).valorant_changes, Some(vec![]));
    let mut c = b.clone();
    let h = c
        .platform
        .as_mut()
        .unwrap()
        .valorant_readiness
        .as_mut()
        .unwrap()
        .hvci
        .as_mut()
        .unwrap();
    h.sources.scenario_enabled = Some(true);
    h.state = HvciState::ConfiguredNotRunning;
    h.history.events_3111 = 1;
    h.history.driver_files = vec!["sample.sys".into()];
    let rows = diff_snapshots(&b, &c).valorant_changes.unwrap();
    assert!(
        rows.iter()
            .any(|r| r.field == "scenario_enabled" && r.old == false && r.new == true)
    );
    let mut out = vec![];
    write_snapshot_markdown(&mut out, &c).unwrap();
    let md = String::from_utf8(out).unwrap();
    for term in [
        "## HVCI evidence",
        "3111 × 1",
        "sample.sys",
        "Configured on",
    ] {
        assert!(md.contains(term));
    }
    assert_eq!(
        serde_json::from_value::<SystemSnapshot>(json!(c)).unwrap(),
        c
    );
}

#[test]
fn legacy_hvci_setting_does_not_count_as_a_live_measurement() {
    let mut old = legacy();
    let mut new = old.clone();
    let flags = &mut new.platform.as_mut().unwrap().flags;
    flags.hvci_sources = Some(Default::default());
    flags.hvci_memory_integrity = Some(true);
    assert_eq!(
        diff_snapshots(&old, &new).platform_changes.unwrap()[0].field,
        "hvci_memory_integrity"
    );
    old.platform
        .as_mut()
        .unwrap()
        .warnings
        .push("HVCI:ConfigurationOnly".into());
    for (a, b) in [(&old, &new), (&new, &old)] {
        assert_eq!(diff_snapshots(a, b).platform_changes, Some(vec![]));
    }
}

#[test]
fn legacy_hvci_display_changes_preserve_live_vbs_deltas() {
    for (old_value, new_value, status) in [
        (
            "Running · VBS Running · Platform Enabled",
            "Running · VBS Running",
            ReadinessStatus::Pass,
        ),
        (
            "Off · VBS Running · Platform Disabled",
            "Configured, off · VBS Running",
            ReadinessStatus::Warn,
        ),
    ] {
        let mut old = sample();
        let r = old
            .platform
            .as_mut()
            .unwrap()
            .valorant_readiness
            .as_mut()
            .unwrap();
        r.checks[1].observed_value = old_value.into();
        r.checks[1].status = status;
        r.checks[1].related_code = None;
        let mut new = old.clone();
        let r = new
            .platform
            .as_mut()
            .unwrap()
            .valorant_readiness
            .as_mut()
            .unwrap();
        r.hvci = Some(Default::default());
        r.checks[1].observed_value = new_value.into();
        assert_eq!(diff_snapshots(&old, &new).valorant_changes, Some(vec![]));
        let r = old
            .platform
            .as_mut()
            .unwrap()
            .valorant_readiness
            .as_mut()
            .unwrap();
        r.checks[1].observed_value = old_value.replace("VBS Running", "VBS Unknown");
        let delta = diff_snapshots(&old, &new).valorant_changes.unwrap();
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0].field, "vbs_status");
        assert_eq!(delta[0].new, "Running");
    }
}
