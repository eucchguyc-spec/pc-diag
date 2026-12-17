use super::*;
use crate::{Evidence, correlate, eventlog::decode_channel_xml, parse_event_xml};
use chrono::TimeDelta;
use diag_model::{MinidumpSummary, RawEventRecord, Severity, ShutdownOrigin::*, WerReportSummary};

fn at(ms: i64) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
        .unwrap()
        .to_utc()
        + TimeDelta::milliseconds(ms)
}

fn xml(provider: &str, id: u32, level: u8, record_id: u64, ms: i64, values: &str) -> String {
    format!(
        r#"<Event><System><Provider Name="{provider}"/><EventID>{id}</EventID><Level>{level}</Level><EventRecordID>{record_id}</EventRecordID><TimeCreated SystemTime="{}"/></System><EventData>{values}</EventData></Event>"#,
        at(ms).to_rfc3339()
    )
}

fn record(provider: &str, id: u32, ms: i64, values: &str) -> RawEventRecord {
    decode_channel_xml(&xml(provider, id, 4, ms.unsigned_abs(), ms, values)).unwrap()
}

fn build(records: Vec<RawEventRecord>, events: Option<&EventsReport>) -> UnifiedTimelineReport {
    build_unified_timeline(
        14,
        &TimelineConfig::default(),
        ActivityLog {
            records,
            ..Default::default()
        },
        events,
    )
}

#[test]
fn native_record_coordinates_reach_incidents_and_all_activity_channels() {
    let native = |provider: &str, event_id: u32, channel: &str| {
        xml(
            provider,
            event_id,
            2,
            4_294_967_303,
            0,
            "<Data Name='Channel'>wrong</Data>",
        )
        .replace(
            "</System>",
            &format!("<Channel>{channel}</Channel></System>"),
        )
    };
    let kp = native("Microsoft-Windows-Kernel-Power", 41, "System");
    let incident = correlate(Evidence {
        events: vec![parse_event_xml(&kp, false).unwrap()],
        ..Default::default()
    });
    let raw = &incident.incidents[0].related_events[0];
    assert_eq!(raw.channel.as_deref(), Some("System"));
    assert_eq!(raw.event_record_id, Some(4_294_967_303));
    assert!(raw.raw_xml.is_none());
    let logs = [
        ("Application Error", 1000, "Application"),
        ("Microsoft-Windows-Servicing", 2, "Setup"),
        (
            "Microsoft-Windows-Kernel-PnP",
            411,
            "Microsoft-Windows-Kernel-PnP/Configuration",
        ),
    ];
    let activity = logs
        .map(|(provider, id, channel)| decode_channel_xml(&native(provider, id, channel)).unwrap());
    let rows = build(activity.into(), Some(&incident)).entries;
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows[0].incident_id.as_deref(),
        Some(incident.incidents[0].id.as_str())
    );
    for (row, channel) in rows
        .iter()
        .zip(std::iter::once("System").chain(logs.map(|(_, _, c)| c)))
    {
        assert_eq!(row.event_record_id, Some(4_294_967_303));
        assert_eq!(row.channel.as_deref(), Some(channel));
        assert_eq!(row.details["System.Channel"], channel);
    }
}

#[test]
fn application_wer_retains_record_coordinates_without_fabricating_a_file() {
    let events = EventsReport {
        ungrouped_wer: vec![WerReportSummary {
            archive_name: "Application:1001:91".into(),
            file_path: None,
            channel: Some("Application".into()),
            event_record_id: Some(91),
            timestamp_utc: at(0),
            event_type: "LiveKernelEvent".into(),
            code: Some("117".into()),
            params: BTreeMap::from([("FilePath".into(), "bogus.dmp".into())]),
        }],
        ..Default::default()
    };
    let report = build(Vec::new(), Some(&events));
    let row = &report.entries[0];
    assert_eq!(row.channel.as_deref(), Some("Application"));
    assert_eq!(row.event_record_id, Some(91));
    assert_eq!(row.details["System.EventID"], "1001");
    assert!(!row.details.contains_key("FilePath"));
}

#[test]
fn user32_origin_uses_exact_filename_or_explicit_reason_codes() {
    for (name, kind) in [
        (
            r#"C:\Windows\System32\MoUsoCoreWorker.exe (HOST)"#,
            WindowsUpdate,
        ),
        (r#""C:\Windows\WinSxS\TiWorker.Exe" (主機)"#, WindowsUpdate),
        ("TrustedInstaller.EXE", WindowsUpdate),
        ("MusNotificationUx.exe", WindowsUpdate),
        ("wuauclt.exe", WindowsUpdate),
        ("Explorer.EXE", UserInitiated),
        ("RuntimeBroker.exe", UserInitiated),
        ("StartMenuExperienceHost.exe", UserInitiated),
        ("Winlogon.EXE", UserInitiated),
        ("msiexec.exe", InstallerOrApp),
        ("client.exe", InstallerOrApp),
        (r"C:\TiWorker.exe\not-TiWorker.exe", InstallerOrApp),
        ("svchost.exe", SystemOrUnknown),
        ("", SystemOrUnknown),
    ] {
        assert_eq!(classify_shutdown_origin(name, None), kind, "{name}");
    }
    for reason in [
        0x80020003, 0x80020010, 0x80020011, 0x80020012, 0x00020003, 0x00020010,
    ] {
        assert_eq!(
            classify_shutdown_origin("explorer.exe", Some(reason)),
            WindowsUpdate
        );
    }
    assert_eq!(
        classify_shutdown_origin("svchost.exe", Some(0x80040003)),
        SystemOrUnknown
    );
    assert_eq!(
        classify_shutdown_origin("svchost.exe", Some(0x00020011)),
        SystemOrUnknown
    );
}

#[test]
fn overlapping_shutdown_queries_keep_one_native_record_and_all_fields() {
    let source = xml(
        "User32",
        1074,
        4,
        12,
        0,
        r#"<Data Name="Param1">C:\Windows\svchost.exe (PC)</Data>
    <Data Name="Param3">系統升級</Data><Data Name="Param4">0x80020003</Data>
    <Data Name="Param5">重新啟動</Data><Data Name="Param7">SYSTEM</Data>"#,
    );
    let parsed = parse_event_xml(&source, true).unwrap();
    let events = correlate(Evidence {
        events: vec![parsed],
        ..Default::default()
    });
    let report = build(vec![decode_channel_xml(&source).unwrap()], Some(&events));
    assert_eq!(events.summary.normal_shutdown_count, 1);
    assert_eq!(report.entries.len(), 1);
    let e = &report.entries[0];
    assert_eq!(e.kind, TimelineKind::Activity);
    assert_eq!(e.details["ProcessImage"], "svchost.exe");
    assert_eq!(e.details["ShutdownOrigin"], "WindowsUpdate");
    assert_eq!(e.details["ReasonText"], "系統升級");
    assert_eq!(e.details["ReasonCode"], "0x80020003");
    assert_eq!(e.details["ShutdownType"], "重新啟動");
    assert_eq!(e.details["User"], "SYSTEM");
    assert_eq!(e.details["Param5"], "重新啟動");
    assert_eq!(e.code.as_deref(), Some("User32 1074"));
    assert!(e.summary.contains("svchost.exe") && e.summary.contains("0x80020003"));
}

#[test]
fn boot_sleep_and_wake_keep_unknown_and_localized_source() {
    for (raw, mode) in [
        ("0x0", "ColdBoot"),
        ("1", "FastStartup"),
        ("0X2", "HibernateResume"),
        ("3", "Unknown"),
        ("", "Unknown"),
    ] {
        let e = record(
            "Microsoft-Windows-Kernel-Boot",
            27,
            0,
            &format!("<Data Name='BootType'>{raw}</Data>"),
        );
        assert_eq!(build(vec![e], None).entries[0].details["BootMode"], mode);
    }
    let mut events = Vec::new();
    for id in [12, 13] {
        events.push(record(
            "Microsoft-Windows-Kernel-General",
            id,
            i64::from(id),
            "",
        ));
    }
    for id in [42, 506] {
        events.push(record(
            "Microsoft-Windows-Kernel-Power",
            id,
            i64::from(id),
            "<Data Name='Reason'>Power Button</Data>",
        ));
    }
    for (provider, id) in [
        ("Microsoft-Windows-Kernel-Power", 107),
        ("Microsoft-Windows-Kernel-Power", 507),
        ("Microsoft-Windows-Power-Troubleshooter", 1),
    ] {
        events.push(record(
            provider,
            id,
            i64::from(id),
            "<Data Name='WakeSourceType'>5</Data><Data Name='WakeSourceText'>USB 裝置</Data>",
        ));
    }
    let report = build(events, None);
    assert_eq!(report.lane_counts[&TimelineLane::BootPower], 7);
    assert_eq!(
        report
            .entries
            .iter()
            .filter(|e| e.summary.contains("USB 裝置") && e.details["WakeSourceType"] == "5")
            .count(),
        3
    );
    assert_eq!(
        report
            .entries
            .iter()
            .filter(|e| e.summary.contains("Power Button"))
            .count(),
        2
    );
}

#[test]
fn multichannel_midnight_order_deltas_and_clusters_keep_boundary_ticks() {
    let old = record(
        "Microsoft-Windows-Servicing",
        2,
        -3400,
        "<Data Name='identifier'>KB1</Data><Data Name='targetPackageStateTextized'>Installed</Data>",
    );
    let center = record(
        "Microsoft-Windows-WindowsUpdateClient",
        19,
        0,
        "<Data Name='updateTitle'>KB1</Data>",
    );
    let next = record("Application Error", 1000, 4800, "<Data>client.exe</Data>");
    let report = build(vec![next, old, center], None);
    let rows = &report.entries;
    assert_eq!(rows[0].details["System.Channel"], "Setup");
    assert_eq!(rows[0].details["PackageName"], "KB1");
    assert_eq!(rows[0].details["PackageState"], "Installed");
    assert_eq!(rows[1].details["System.Channel"], "System");
    assert_eq!(rows[2].details["System.Channel"], "Application");
    assert_eq!(
        compute_anchor_deltas(rows, &rows[1].id),
        ["T-3.4s", "T0", "T+4.8s"]
    );
    assert!(compute_anchor_deltas(rows, "absent").is_empty());
    assert_eq!(format_delta_ms(1001), "T+1.001s");
    assert_eq!(format_delta_ms(-1), "T-1ms");
    assert_eq!(format_delta_ms(i64::MIN), "T-9223372036854775.808s");
    assert_eq!(report.clusters[0].error_count, 1);
    let mut all = rows.clone();
    all.push(TimelineEntry {
        timestamp_utc: at(304800),
        ..Default::default()
    });
    all.push(TimelineEntry {
        timestamp_utc: at(604800) + TimeDelta::nanoseconds(100),
        ..Default::default()
    });
    let groups = compute_clusters(&all, 300);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].index, 0);
    assert_eq!(groups[0].entry_count, 4);
    assert_eq!(groups[0].end_utc, at(304800));
    assert_eq!(groups[1].start_utc, all[4].timestamp_utc);
    assert_eq!(groups[1].index, 1);
    assert_eq!(compute_clusters(&all, u64::MAX).len(), 1);
    assert!(compute_clusters(&[], 0).is_empty());
}

#[test]
fn update_driver_service_crash_and_hang_preserve_provider_specific_fields() {
    let records = vec![
        record(
            "Microsoft-Windows-WindowsUpdateClient",
            20,
            1,
            "<Data>0x80240001</Data><Data>KB5048667</Data>",
        ),
        record(
            "Microsoft-Windows-UserPnp",
            20001,
            2,
            "<Data>display.inf</Data><Data>32.1</Data><Data>Vendor</Data><Data>PCI\\ABC\\DEF</Data>",
        ),
        record(
            "Microsoft-Windows-Kernel-PnP",
            400,
            3,
            "<Data Name='DeviceInstanceID'>USB\\A\\1</Data><Data Name='DriverName'>usb.inf</Data><Data Name='DriverVersion'>1.2</Data>",
        ),
        record(
            "Service Control Manager",
            7045,
            4,
            "<Data>vgc</Data><Data>app.exe</Data><Data>user</Data><Data>auto</Data>",
        ),
        record(
            "Application Error",
            1000,
            5,
            "<Data>app.exe</Data><Data>1</Data><Data>2</Data><Data>mod.dll</Data><Data>3</Data><Data>4</Data><Data>c0000005</Data>",
        ),
        record(
            "Application Hang",
            1002,
            6,
            "<Data>app.exe</Data><Data>1</Data><Data>2</Data><Data>3500</Data>",
        ),
        record(
            "Microsoft-Windows-Servicing",
            4,
            7,
            "<Data Name='identifier'>KB2</Data><Data Name='targetPackageState'>12</Data>",
        ),
        record(
            "Microsoft-Windows-WindowsUpdateClient",
            43,
            8,
            "<Data Name='updateTitle'>Display driver</Data>",
        ),
    ];
    let entries = build(records, None).entries;
    assert_eq!(entries[0].kind, TimelineKind::Error);
    assert!(entries[0].summary.contains("KB5048667") && entries[0].summary.contains("0x80240001"));
    assert_eq!(entries[1].details["DriverName"], "display.inf");
    assert_eq!(entries[1].details["DriverVersion"], "32.1");
    assert_eq!(entries[1].details["DeviceInstanceId"], "PCI\\ABC\\DEF");
    assert_eq!(entries[2].details["DeviceInstanceId"], "USB\\A\\1");
    assert_eq!(entries[2].details["DriverVersion"], "1.2");
    assert_eq!(entries[3].details["ServiceName"], "vgc");
    assert_eq!(entries[3].details["ImagePath"], "app.exe");
    assert_eq!(entries[3].details["ServiceType"], "user");
    assert_eq!(entries[3].details["StartType"], "auto");
    assert_eq!(entries[4].details["FaultingModuleName"], "mod.dll");
    assert_eq!(entries[4].details["ExceptionCode"], "c0000005");
    assert_eq!(entries[5].details["AppName"], "app.exe");
    assert!(!entries[5].details.contains_key("FaultingModuleName"));
    assert_eq!(entries[6].details["PackageState"], "12");
    assert!(entries[7].summary.contains("Display driver"));
}

#[test]
fn pnp_fields_keep_the_driver_and_instance_separate_across_template_variants() {
    let named = r"<Data Name='DriverName'>\Driver\WUDFRd</Data><Data Name='DeviceInstance'>ROOT\DISPLAY\5</Data><Data Name='ProblemStatus'>0xc0000365</Data>";
    let positional = r"<Data>USB\VID_046D&amp;PID_C52B\XYZ</Data><Data>\Driver\Test</Data>";
    let provider = "Microsoft-Windows-Kernel-PnP";
    let report = build(
        vec![
            record(provider, 219, 1, named),
            record(provider, 219, 2, positional),
            record(
                provider,
                219,
                3,
                r"<Data Name='DriverName'>\Driver\WUDFRd</Data>",
            ),
        ],
        None,
    );
    let rows = report.entries;
    assert_eq!(rows[0].details["DeviceInstanceId"], r"ROOT\DISPLAY\5");
    assert_eq!(rows[0].details["FailureName"], r"\Driver\WUDFRd");
    assert!(rows[0].summary.contains("0xc0000365"));
    assert_eq!(
        rows[1].details["DeviceInstanceId"],
        r"USB\VID_046D&PID_C52B\XYZ"
    );
    assert_eq!(rows[1].details["FailureName"], r"\Driver\Test");
    assert!(!rows[2].details.contains_key("DeviceInstanceId"));
    assert!(rows[2].summary.contains(r"Driver: \Driver\WUDFRd"));
}

#[test]
fn restart_links_do_not_cross_boot_or_failed_start_boundaries() {
    let provider = "Microsoft-Windows-Kernel-PnP";
    let id = r"<Data Name='DeviceInstance'>USB\VID_046D&amp;PID_C52B\A</Data>";
    let failed = format!("{id}<Data Name='Status'>1</Data>");
    let mut wrong_log = record(provider, 410, 7, id);
    wrong_log.channel = Some("Application".into());
    let rows = build(
        vec![
            record(provider, 420, 1, id),
            record("Microsoft-Windows-Kernel-General", 12, 2, ""),
            record(provider, 410, 3, id),
            record(provider, 411, 4, id),
            record(provider, 410, 5, &failed),
            wrong_log,
        ],
        None,
    )
    .entries;
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[4].kind, TimelineKind::Error);
    assert!(
        rows.iter()
            .all(|e| !e.details.contains_key("RestartEventId"))
    );
    assert_eq!(rows[2].lane, TimelineLane::DriverService);
    assert_eq!(rows[4].lane, TimelineLane::DriverService);
}

#[test]
fn churn_pairs_one_later_start_on_matching_instance_and_flags_gate_only_selected_data() {
    let dev = r"<Data Name='DeviceInstanceId'>USB\VID\A</Data>";
    let config = TimelineConfig {
        include_app_crashes: false,
        include_usb_churn: false,
        ..Default::default()
    };
    let input = vec![
        record("Microsoft-Windows-Kernel-PnP", 420, 1, dev),
        record(
            "Microsoft-Windows-Kernel-PnP",
            410,
            2,
            r"<Data Name='DeviceInstanceId'>usb\vid\a</Data>",
        ),
        record("Microsoft-Windows-Kernel-PnP", 410, 3, dev),
        record(
            "Microsoft-Windows-Kernel-PnP",
            410,
            4,
            r"<Data Name='DeviceInstanceId'>USB\VID\B</Data>",
        ),
        record("Application Hang", 1002, 5, ""),
        record("Other", 410, 6, dev),
    ];
    let report = build(input.clone(), None);
    assert_eq!(report.entries.len(), 5);
    assert_eq!(
        report.entries[0].details["RestartEventId"],
        report.entries[1].id
    );
    assert_eq!(report.entries[1].lane, TimelineLane::UsbPnp);
    assert_eq!(report.lane_counts[&TimelineLane::UsbPnp], 2);
    assert_eq!(report.lane_counts[&TimelineLane::DriverService], 2);
    let filtered = build_unified_timeline(
        7,
        &config,
        ActivityLog {
            records: input,
            channel_warnings: vec!["Setup:Disabled".into()],
        },
        None,
    );
    assert_eq!(filtered.channel_warnings, ["Setup:Disabled"]);
    assert_eq!(filtered.entries.len(), 3);
    assert!(
        filtered
            .entries
            .iter()
            .all(|e| e.lane == TimelineLane::DriverService)
    );
}

#[test]
fn disk_retry_flood_keeps_device_boundaries_hard_errors_and_native_evidence() {
    let mut events = vec![];
    for (name, count, level) in [("A", 11, 3), ("B", 10, 3), ("", 12, 3), ("C", 11, 2)] {
        for i in 0..count {
            let id = events.len() as u64;
            events.push(
                parse_event_xml(
                    &xml(
                        "disk",
                        153,
                        level,
                        id,
                        i * 500,
                        &format!("<Data Name='DeviceName'>{name}</Data>"),
                    ),
                    false,
                )
                .unwrap(),
            );
        }
    }
    let evidence = correlate(Evidence {
        events,
        ..Default::default()
    });
    let report = build(vec![], Some(&evidence));
    assert_eq!(evidence.incidents.len(), 44);
    assert_eq!(report.entries.len(), 35);
    let ends: Vec<_> = report
        .entries
        .iter()
        .filter(|e| e.details["DeviceName"] == "A")
        .collect();
    assert_eq!(ends.len(), 2);
    assert_eq!(ends[0].details["BurstCount"], "11");
    assert_eq!(ends[0].details["BurstPosition"], "First");
    assert_eq!(ends[1].details["BurstPosition"], "Last");
    assert_eq!(ends[1].timestamp_utc, at(5000));
    assert_eq!(report.clusters[0].error_count, 11);
    assert!(ends.iter().all(|e| e.incident_id.is_some()));
}

#[test]
fn incident_and_loose_artifacts_keep_native_timestamps_codes_and_parameters() {
    let power = xml(
        "Microsoft-Windows-Kernel-Power",
        41,
        1,
        1,
        0,
        "<Data Name='BugcheckCode'>292</Data><Data Name='SleepInProgress'>0</Data><Data Name='PowerButtonTimestamp'>0</Data>",
    );
    let event = parse_event_xml(&power, true).unwrap();
    let dump = MinidumpSummary {
        file_name: "TEST.dmp".into(),
        file_path: "C:\\TEST.dmp".into(),
        timestamp_utc: at(-500),
        file_size_bytes: 200,
        bugcheck_code: Some(0x124),
        bugcheck_name: None,
        params: [4, 2, 3, 4],
        parse_error: None,
    };
    let wer = WerReportSummary {
        file_path: Some(r"C:\WER\Report-1\Report.wer".into()),
        channel: None,
        event_record_id: None,
        archive_name: "Report-1".into(),
        timestamp_utc: at(120_000),
        event_type: "LiveKernelEvent".into(),
        code: Some("141".into()),
        params: BTreeMap::from([("P1".into(), "21".into())]),
    };
    let old = correlate(Evidence {
        events: vec![event],
        dumps: vec![dump],
        wer: vec![wer],
        ..Default::default()
    });
    let entries = build(vec![], Some(&old)).entries;
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].timestamp_utc, at(-500));
    assert_eq!(entries[0].code.as_deref(), Some("0x00000124"));
    assert_eq!(entries[0].details["P1"], "0x0000000000000004");
    assert_eq!(entries[0].incident_id, entries[1].incident_id);
    assert_eq!(entries[1].code.as_deref(), Some("KP41"));
    assert_eq!(entries[1].details["BugcheckCode"], "292");
    assert_eq!(entries[1].severity, Severity::Fail);
    assert_eq!(entries[2].code.as_deref(), Some("LKE 0x141"));
    assert_eq!(entries[2].details["P1"], "21");
    assert_eq!(
        entries[2].details["FilePath"],
        r"C:\WER\Report-1\Report.wer"
    );
    assert!(entries[0].channel.is_none() && entries[2].event_record_id.is_none());
    assert_eq!(entries[2].lane, TimelineLane::GpuDisplay);
    assert_ne!(entries[2].incident_id, entries[0].incident_id);
}

#[test]
fn stable_sort_and_identity_ignore_xml_and_keep_distinct_records_with_equal_time() {
    let e = |id| xml("disk", 7, 2, id, 0, r"<Data>\\Device\\Harddisk0</Data>");
    let rows = |raw| {
        let old = correlate(Evidence {
            events: vec![
                parse_event_xml(&e(3), raw).unwrap(),
                parse_event_xml(&e(4), raw).unwrap(),
            ],
            ..Default::default()
        });
        build(vec![], Some(&old))
    };
    let report = rows(false);
    assert_eq!(report, rows(true));
    assert_eq!(report.entries.len(), 2);
    assert_ne!(report.entries[0].id, report.entries[1].id);
    assert_eq!(report.entries[0].details["EventRecordID"], "3");
}

#[test]
fn setup_native_state_kept_without_duplicate_case_keys() {
    let r = build(
        vec![record(
            "Microsoft-Windows-Servicing",
            2,
            1,
            "<Data Name='PackageIdentifier'>KB1</Data><Data Name='ErrorCode'>0x0</Data><Data Name='IntendedPackageState'>5064</Data><Data Name='IntendedPackageStateTextized'>Staged</Data>",
        )],
        None,
    );
    let e = &r.entries[0];
    assert_eq!(e.details["PackageState"], "Staged");
    assert!(e.summary.contains("State: Staged"));
    assert_eq!(
        e.details
            .keys()
            .filter(|k| k.eq_ignore_ascii_case("ErrorCode"))
            .count(),
        1
    );
    assert_eq!(e.details["ErrorCode"], "0x0");
}
