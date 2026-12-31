//! No live hardware, volume, event log, or ETW calls.
use chrono::{DateTime, Utc};
use diag_core::{
    PortablePaths, VolumeMap, correlate, diff_snapshots, export_snapshot_json,
    export_snapshot_markdown, write_snapshot_markdown,
};
use diag_events::Evidence;
use diag_model::{
    DiagnosticTag, DriveMediaKind, DriveStorageReport, GpuAdapterReport, GpuAndDisplayReport,
    NvmeSmartData, PlatformReport, RawEventRecord, SessionReport, SystemSnapshot, WerReportSummary,
};
use std::{fs, path::PathBuf};

fn event(at: i64, provider: &str, event_id: u32, fields: &[(&str, &str)]) -> RawEventRecord {
    RawEventRecord {
        channel: Some("System".into()),
        event_record_id: Some(at.unsigned_abs() + 1000),
        timestamp_utc: DateTime::from_timestamp(at, 0).unwrap(),
        provider: provider.into(),
        level: 2,
        event_id,
        raw_xml: None,
        fields: fields
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    }
}

fn live(code: &str) -> WerReportSummary {
    WerReportSummary {
        file_path: None,
        channel: None,
        event_record_id: None,
        archive_name: format!("Kernel_LiveKernelEvent_{code}"),
        timestamp_utc: DateTime::from_timestamp(7, 0).unwrap(),
        event_type: "LiveKernelEvent".into(),
        code: Some(code.to_owned()),
        params: Default::default(),
    }
}

fn inventory(evidence: Evidence) -> SystemSnapshot {
    let mut snapshot = SystemSnapshot::new(
        DateTime::<Utc>::UNIX_EPOCH,
        14,
        Some(diag_events::correlate(evidence)),
    );
    snapshot.storage = Some(vec![
        DriveStorageReport {
            device_index: 4,
            media_kind: DriveMediaKind::Hdd,
            ..Default::default()
        },
        DriveStorageReport {
            device_index: 1,
            model: "SSD 1".into(),
            serial: "ABC001".into(),
            device_path: r"\\.\PhysicalDrive1".into(),
            media_kind: DriveMediaKind::Nvme,
            controller_vendor_id: Some(0x144d),
            controller_device_id: Some(0xa80a),
            nvme_smart: Some(NvmeSmartData {
                unsafe_shutdowns: Some(12),
                ..Default::default()
            }),
            ..Default::default()
        },
    ]);
    snapshot.gpu = Some(GpuAndDisplayReport {
        adapters: vec![
            GpuAdapterReport {
                adapter_index: 0,
                vendor_id: 0x8086,
                ..Default::default()
            },
            GpuAdapterReport {
                adapter_index: 2,
                name: "RTX".into(),
                vendor_id: 0x10de,
                device_id: 0x2803,
                is_discrete: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    });
    snapshot
}

#[test]
fn binds_disk_whea_gpu_tdr_and_power_counts_without_using_vector_indices() {
    let mut snapshot = inventory(Evidence {
        events: vec![
            event(1, "disk", 153, &[("DeviceName", r"\Device\Harddisk1\DR1")]),
            event(
                2,
                "Microsoft-Windows-WHEA-Logger",
                17,
                &[(
                    "PrimaryDeviceName",
                    r"PCI\VEN_10DE&DEV_2803&SUBSYS_00000000",
                )],
            ),
            event(
                3,
                "Microsoft-Windows-WHEA-Logger",
                17,
                &[("VendorId", "0x144d"), ("DeviceId", "0xA80A")],
            ),
            event(4, "Display", 4101, &[("DriverName", "nvlddmkm.sys")]),
            event(5, "nvlddmkm", 153, &[]),
            event(6, "amdwddmg", 14, &[]),
            event(8, "Microsoft-Windows-Kernel-Power", 41, &[]),
            event(300, "Microsoft-Windows-Kernel-Power", 41, &[]),
        ],
        wer: vec![live("141"), live("116")],
        ..Default::default()
    });
    correlate(&mut snapshot, &VolumeMap::default());
    let bindings = snapshot.correlations.as_ref().unwrap();
    assert_eq!(bindings.drives[0].disk_153, 0);
    let disk = &bindings.drives[1];
    assert_eq!((disk.device_index, disk.disk_153, disk.whea_17), (1, 1, 1));
    assert_eq!(disk.smart_unsafe_shutdowns, Some(12));
    assert_eq!(disk.system_kp41_count, 2);
    assert_eq!(disk.latest_event_utc.unwrap().timestamp(), 3);
    let ids = |records: &[diag_model::EventLocation]| {
        records
            .iter()
            .map(|r| r.event_record_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&disk.event_locations), [1300, 1008, 1003, 1001]);
    assert_eq!(ids(&bindings.drives[0].event_locations), [1300, 1008]);
    let inventory = &snapshot.storage.as_ref().unwrap()[1];
    assert_eq!(inventory.linked_event_counts.as_ref(), Some(disk));
    assert!(inventory.tags.contains(&DiagnosticTag::InterfaceLink));
    assert_eq!(bindings.gpus[0].tdr_141_117_193, 0);
    let gpu = &bindings.gpus[1];
    assert_eq!(ids(&gpu.event_locations), [1005, 1004, 1002]);
    assert_eq!(gpu.event_locations[0].provider, "nvlddmkm");
    assert_eq!(gpu.event_locations[0].event_id, 153);
    assert!(gpu.event_locations.iter().all(|e| e.channel == "System"));
    assert!(bindings.gpus[0].event_locations.is_empty());
    assert_eq!((gpu.adapter_index, gpu.whea_17_matched), (2, 1));
    assert_eq!(
        (gpu.tdr_141_117_193, gpu.display_4101, gpu.driver_errors),
        (1, 1, 1)
    );
    let graphics = snapshot.gpu.as_ref().unwrap();
    assert!(graphics.tags.contains(&DiagnosticTag::InterfaceLink));
    assert!(
        graphics.adapters[1]
            .tags
            .contains(&DiagnosticTag::InterfaceLink)
    );
    let before = snapshot.clone();
    correlate(&mut snapshot, &VolumeMap::default());
    assert_eq!(snapshot, before);
}

#[test]
fn gpu_wer_and_disk_jump_coordinates_require_real_source_data() {
    let mut app = live("141");
    app.channel = Some("Application".into());
    app.event_record_id = Some(413);
    app.file_path = Some(r"C:\WER\Example\Report.wer".into());
    let mut old = event(1, "disk", 7, &[("DiskNumber", "1"), ("EventRecordID", "9")]);
    old.event_record_id = None;
    let mut snapshot = inventory(Evidence {
        events: vec![
            old,
            event(2, "stornvme", 129, &[("DeviceName", r"\Device\RaidPort1")]),
        ],
        wer: vec![app],
        ..Default::default()
    });
    correlate(&mut snapshot, &VolumeMap::default());
    let summary = snapshot.correlations.unwrap();
    let gpu = &summary.gpus[1];
    assert_eq!(gpu.tdr_141_117_193, 1);
    assert_eq!(gpu.wer_paths, [r"C:\WER\Example\Report.wer"]);
    assert_eq!(gpu.event_locations.len(), 1);
    let e = &gpu.event_locations[0];
    assert_eq!(
        (e.channel.as_str(), e.event_record_id),
        ("Application", 413)
    );
    assert_eq!(e.event_id, 1001);
    assert_eq!(e.code.as_deref(), Some("141"));
    assert_eq!(summary.drives[1].disk_7, 1);
    assert!(summary.drives.iter().all(|d| d.event_locations.is_empty()));
}

#[test]
fn only_disk_linked_incidents_affect_the_ssd_and_survive_export() {
    let mut snapshot = inventory(Evidence {
        events: vec![
            event(1, "stornvme", 129, &[("DiskNumber", "1")]),
            event(2, "stornvme", 129, &[("DiskNumber", "1")]),
            event(3, "stornvme", 129, &[("DiskNumber", "1")]),
            event(4, "stornvme", 129, &[("DeviceName", r"\Device\RaidPort1")]),
            event(5, "Microsoft-Windows-Kernel-Power", 41, &[]),
            event(900, "Microsoft-Windows-Kernel-Power", 41, &[]),
        ],
        ..Default::default()
    });
    let d = &mut snapshot.storage.as_mut().unwrap()[1];
    d.nvme_smart = Some(NvmeSmartData {
        percentage_used: Some(0),
        temperature_c: Some(44),
        available_spare_pct: Some(100),
        available_spare_threshold_pct: Some(10),
        ..Default::default()
    });
    correlate(&mut snapshot, &VolumeMap::default());
    let drives = &snapshot.correlations.as_ref().unwrap().drives;
    assert_eq!(drives[0].correlated_kp41, 0);
    assert_eq!(drives[1].system_kp41_count, 2);
    assert_eq!(drives[1].correlated_kp41, 1);
    let disk = &snapshot.storage.as_ref().unwrap()[1];
    assert_eq!(disk.smart_health_score, 100);
    assert_eq!(disk.event_stability_penalty, 30);
    assert_eq!(disk.ssd_health.as_ref().unwrap().health, 70);
    let json = serde_json::to_value(disk).unwrap();
    assert_eq!(json["event_stability_penalty"], 30);
    let mut report = Vec::new();
    write_snapshot_markdown(&mut report, &snapshot).unwrap();
    let text = String::from_utf8(report).unwrap();
    assert!(text.contains("SMART baseline") && text.contains("stornvme 129 ×3 -25"));
    let legacy: DriveStorageReport =
        serde_json::from_str(r#"{"media_kind":"Nvme","ssd_health":{"health":17}}"#).unwrap();
    assert!(!legacy.smart_score_available && legacy.score_breakdown.is_empty());
    assert_eq!(legacy.ssd_health.unwrap().health, 17);
    snapshot.events = None;
    correlate(&mut snapshot, &VolumeMap::default());
    let disk = &snapshot.storage.as_ref().unwrap()[1];
    assert_eq!(disk.ssd_health.as_ref().unwrap().health, 100);
    assert_eq!(disk.event_stability_penalty, 0);
}

#[test]
fn resolves_volume_aliases_rejects_raidport_conflicting_and_ambiguous_identifiers() {
    let mut volumes = VolumeMap::default();
    volumes.insert("E:", 1);
    volumes.insert(r"\Device\HarddiskVolume8", 4);
    volumes.insert(r"\\?\Volume{abcd}\", 4);
    volumes.insert("C:", 4);
    volumes.insert("C:", 1);
    let mut snapshot = inventory(Evidence::default());
    let events = snapshot.events.as_mut().unwrap();
    events.ungrouped_events = vec![
        event(1, "disk", 7, &[("DeviceName", r"\Device\Harddisk1\DR9")]),
        event(2, "disk", 11, &[("DiskNumber", "1")]),
        event(3, "disk", 51, &[("DeviceName", r"\\.\PhysicalDrive1")]),
        event(4, "stornvme", 129, &[("DeviceName", r"\Device\RaidPort1")]),
        event(
            5,
            "stornvme",
            129,
            &[("DeviceName", r"\Device\Harddisk1\DR1")],
        ),
        event(6, "Microsoft-Windows-Ntfs", 55, &[("DeviceName", r"e:\")]),
        event(
            7,
            "Ntfs",
            137,
            &[("DeviceName", r"\Device\HarddiskVolume8")],
        ),
        event(8, "Ntfs", 55, &[("VolumeId", r"\??\Volume{ABCD}")]),
        event(9, "Ntfs", 55, &[("DeviceName", "C:")]),
        event(
            10,
            "disk",
            153,
            &[("DeviceName", r"\\.\PhysicalDrive1"), ("DiskNumber", "4")],
        ),
        event(
            11,
            "stornvme",
            129,
            &[("DeviceName", r"\Device\Harddisk11\DR1")],
        ),
    ];
    correlate(&mut snapshot, &volumes);
    let disks = &snapshot.correlations.as_ref().unwrap().drives;
    assert_eq!(disks[0].ntfs_55_137, 2);
    assert_eq!(disks[1].ntfs_55_137, 1);
    assert_eq!(disks[1].disk_7_11_51, 3);
    assert_eq!(disks[1].stornvme_129, 1);
    assert!(disks.iter().all(|disk| disk.disk_153 == 0));
}

#[test]
fn pci_match_requires_a_unique_endpoint_and_never_assigns_anonymous_tdr_twice() {
    let mut snapshot = inventory(Evidence::default());
    let events = snapshot.events.as_mut().unwrap();
    events.ungrouped_events = vec![
        event(
            1,
            "WHEA-Logger",
            17,
            &[("VendorID", "10DE"), ("DeviceID", "2803")],
        ),
        event(
            2,
            "WHEA-Logger",
            17,
            &[("VendorID", "4318"), ("DeviceID", "10243")],
        ),
        event(
            3,
            "WHEA-Logger",
            17,
            &[("VendorID", "10DE"), ("DeviceID", "2804")],
        ),
    ];
    events.ungrouped_wer = vec![live("0x117"), live("193")];
    let adapters = &mut snapshot.gpu.as_mut().unwrap().adapters;
    adapters.push(GpuAdapterReport {
        adapter_index: 3,
        ..adapters[1].clone()
    });
    correlate(&mut snapshot, &VolumeMap::default());
    assert!(
        snapshot
            .correlations
            .as_ref()
            .unwrap()
            .gpus
            .iter()
            .all(|g| g.whea_17_matched == 0 && g.tdr_141_117_193 == 0)
    );
    snapshot.gpu.as_mut().unwrap().adapters.pop();
    correlate(&mut snapshot, &VolumeMap::default());
    let binding = &snapshot.correlations.as_ref().unwrap().gpus[1];
    assert_eq!((binding.whea_17_matched, binding.tdr_141_117_193), (2, 2));
}

#[test]
fn numeric_pci_ids_and_driver_names_separate_discrete_adapters() {
    let mut snapshot = inventory(Evidence::default());
    snapshot
        .gpu
        .as_mut()
        .unwrap()
        .adapters
        .push(GpuAdapterReport {
            adapter_index: 8,
            vendor_id: 0x1002,
            device_id: 0x6800,
            is_discrete: true,
            ..Default::default()
        });
    let events = snapshot.events.as_mut().unwrap();
    events.ungrouped_events = vec![
        event(
            1,
            "WHEA-Logger",
            17,
            &[("VendorID", "1002"), ("DeviceID", "6800")],
        ),
        event(2, "Display", 4101, &[("VendorID", "0x1002")]),
        event(3, "Display", 4101, &[("DriverName", "nvlddmkm")]),
        event(4, "Display", 4101, &[("DriverName", "igfx")]),
        event(5, "amdwddmg", 14, &[]),
        event(6, "nvlddmkm", 14, &[("VendorID", "0x1002")]),
    ];
    let mut wer = live("141");
    wer.params.insert("driver".into(), "amdkmdag.sys".into());
    events.ungrouped_wer = vec![wer, live("117")];
    correlate(&mut snapshot, &VolumeMap::default());
    let gpus = &snapshot.correlations.as_ref().unwrap().gpus;
    let counts = |gpu: &diag_model::GpuEventBinding| {
        (
            gpu.whea_17_matched,
            gpu.display_4101,
            gpu.driver_errors,
            gpu.tdr_141_117_193,
        )
    };
    assert_eq!(counts(&gpus[0]), (0, 0, 0, 0));
    assert_eq!(counts(&gpus[1]), (0, 1, 0, 0));
    assert_eq!(counts(&gpus[2]), (1, 1, 1, 1));
}

#[test]
fn atomic_exports_round_trip_and_markdown_is_data_tables_only() {
    let mut snapshot = inventory(Evidence::default());
    snapshot.platform = Some(PlatformReport::default());
    snapshot.session = Some(SessionReport::default());
    snapshot.storage.as_mut().unwrap()[1].model = "磁碟|1\n<script>".into();
    correlate(&mut snapshot, &VolumeMap::default());
    let mut out = Vec::new();
    write_snapshot_markdown(&mut out, &snapshot).unwrap();
    let md = String::from_utf8(out).unwrap();
    assert!(md.lines().all(|line| line.is_empty()
        || line.starts_with('#')
        || (line.starts_with('|') && line.ends_with('|'))));
    for phrase in ["建議", "應該", "recommend", "should", "<script>"] {
        assert!(!md.contains(phrase), "{phrase}");
    }
    for data in [
        r"磁碟\|1 &lt;script&gt;",
        "## Events",
        "## Storage",
        "## GPU",
        "## Platform",
        "## Session",
        "## Drive events",
        "## GPU events",
        "Unsafe shutdowns",
        "KP41",
    ] {
        assert!(md.contains(data), "{data}");
    }
    let dir = PathBuf::from(format!("core-replay-{}", std::process::id()));
    let root = PortablePaths::current().unwrap().base().join(&dir);
    let file = root.join("snapshot.json");
    let markdown = root.join("snapshot.md");
    export_snapshot_json(&snapshot, &dir.join("snapshot.json")).unwrap();
    export_snapshot_markdown(&snapshot, &markdown).unwrap();
    let replay: SystemSnapshot = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(replay, snapshot);
    assert!(diff_snapshots(&snapshot, &replay).new_incidents.is_empty());
    assert_eq!(fs::read_to_string(&markdown).unwrap(), md);
    fs::remove_file(file).unwrap();
    fs::remove_file(markdown).unwrap();
    fs::remove_dir(root).unwrap();
}
