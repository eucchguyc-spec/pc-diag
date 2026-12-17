use chrono::DateTime;
use diag_model::*;
use serde_json::json;

fn snapshot() -> SystemSnapshot {
    let mut s = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, None);
    s.storage = Some(vec![
        DriveStorageReport {
            serial: "A1".into(),
            model: "disk".into(),
            ata_smart: Some(AtaSmartData {
                pending_sectors: Some(0),
                ..Default::default()
            }),
            tags: vec![DiagnosticTag::InterfaceLink],
            ..Default::default()
        },
        DriveStorageReport {
            device_index: 1,
            serial: "B2".into(),
            model: "NVMe".into(),
            nvme_smart: Some(Default::default()),
            pcie_link: Some(PcieLinkInfo {
                current_gen: Some(3),
                ..Default::default()
            }),
            ..Default::default()
        },
    ]);
    s.platform = Some(PlatformReport {
        bios: Some(BiosInfo {
            version: "01".into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    s.gpu = Some(GpuAndDisplayReport {
        adapters: vec![GpuAdapterReport {
            name: "GPU".into(),
            driver_version: Some("1".into()),
            ..Default::default()
        }],
        displays: vec![DisplayOutputReport {
            display_name: "A".into(),
            current_refresh_hz: 60.,
            ..Default::default()
        }],
        ..Default::default()
    });
    s.session = Some(SessionReport::default());
    s.correlations = Some(CrossCorrelationSummary::default());
    s
}

#[test]
fn summaries_hardware_and_tags_are_compared_by_identity() {
    let a = snapshot();
    let mut b = a.clone();
    let disks = b.storage.as_mut().unwrap();
    disks[0].ata_smart.as_mut().unwrap().pending_sectors = Some(9);
    disks[0].tags = vec![DiagnosticTag::MediaHealth];
    disks[1].nvme_smart.as_mut().unwrap().data_units_written = u128::MAX;
    disks[1].pcie_link.as_mut().unwrap().current_gen = Some(4);
    disks.reverse();
    b.platform.as_mut().unwrap().bios.as_mut().unwrap().version = "02".into();
    let gpu = b.gpu.as_mut().unwrap();
    gpu.adapters[0].driver_version = Some("2".into());
    gpu.displays[0].current_refresh_hz = 120.;
    let summary = &mut b.session.as_mut().unwrap().summary;
    summary.fps_1_percent_low = Some(79.);
    summary.tag_counts.insert(DiagnosticTag::DpcSpike, 1);
    b.correlations
        .as_mut()
        .unwrap()
        .gpus
        .push(Default::default());
    let d = SnapshotDiff::between(&a, &b);
    let drives = d.storage_changes.unwrap();
    assert!(
        drives
            .iter()
            .any(|c| c.field == "pending_sectors" && c.old == json!(0) && c.new == json!(9))
    );
    assert!(
        drives
            .iter()
            .any(|c| c.field == "pcie_link" && c.new["current_gen"] == json!(4))
    );
    assert!(
        drives
            .iter()
            .any(|c| c.field == "data_units_written" && c.new == u128::MAX.to_string())
    );
    assert!(
        drives
            .iter()
            .any(|c| c.field == "tag" && c.old == "InterfaceLink" && c.new.is_null())
    );
    assert!(
        drives
            .iter()
            .any(|c| c.field == "tag" && c.new == "MediaHealth" && c.old.is_null())
    );
    assert!(!drives.iter().any(|c| c.field == "drive"));
    assert_eq!(d.gpu_changes.unwrap()[0].field, "driver_version");
    assert_eq!(d.display_changes.unwrap()[0].field, "current_refresh_hz");
    assert_eq!(d.platform_changes.unwrap()[0].target, "bios");
    let session = d.session_changes.unwrap();
    assert!(session.iter().any(|c| c.field == "fps_1_percent_low"));
    assert!(
        session
            .iter()
            .any(|c| c.field == "tag" && c.new == "DpcSpike")
    );
    assert_eq!(d.correlation_changes.unwrap()[0].field, "gpus");
}

#[test]
fn benchmark_diffs_match_profile_not_row_and_skip_unmeasured_results() {
    let mut a = snapshot();
    let mut report = DriveBenchmarkReport::default();
    report.config.mode = BenchMode::ReadWrite;
    report.config.volume_root = Some("C:\\".into());
    for profile in report.config.profiles() {
        let metric = BenchMetric {
            mb_per_sec: 501.5,
            latency_avg_us: 21.,
            latency_p99_us: 43.,
            ..Default::default()
        };
        report.profiles.push(BenchProfileResult {
            profile,
            actual_threads: profile.threads(),
            read: Some(metric.clone()),
            write: Some(metric),
        });
    }
    a.storage.as_mut().unwrap()[0].last_benchmark = Some(report.clone());
    let mut b = snapshot();
    assert!(
        SnapshotDiff::between(&a, &b)
            .storage_changes
            .unwrap()
            .is_empty()
    );
    report.profiles.reverse();
    for row in &mut report.profiles {
        for metric in [&mut row.read, &mut row.write].into_iter().flatten() {
            metric.mb_per_sec = 720.;
            metric.latency_avg_us = 14.;
            metric.latency_p99_us = 27.;
        }
    }
    b.storage.as_mut().unwrap()[0].last_benchmark = Some(report.clone());
    let changes = SnapshotDiff::between(&a, &b).storage_changes.unwrap();
    assert_eq!(changes.len(), 12);
    for kind in report.config.profiles() {
        for op in ["read", "write"] {
            let field = format!("benchmark.{}.{op}.mb_per_sec", kind.label());
            assert!(
                changes
                    .iter()
                    .any(|c| c.field == field && c.old == json!(501.5) && c.new == json!(720.))
            );
        }
    }
    assert!(
        changes
            .iter()
            .any(|c| c.field.ends_with("RND4K Q1T1.read.latency_avg_us")
                && c.old == json!(21.)
                && c.new == json!(14.))
    );
    report.profiles.truncate(1);
    report.profiles[0].write = None;
    b.storage.as_mut().unwrap()[0].last_benchmark = Some(report);
    let changes = SnapshotDiff::between(&a, &b).storage_changes.unwrap();
    assert_eq!(changes.len(), 3);
    assert!(changes.iter().all(|c| c.field.contains("RND4K Q1T1.read")));
}

#[test]
fn replacing_a_disk_does_not_transfer_smart_history() {
    let a = snapshot();
    let mut b = a.clone();
    let d = &mut b.storage.as_mut().unwrap()[0];
    d.serial = "replacement".into();
    d.ata_smart.as_mut().unwrap().pending_sectors = Some(7);
    let changes = SnapshotDiff::between(&a, &b).storage_changes.unwrap();
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|c| c.field == "drive"));
    let partial = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, None);
    assert!(
        SnapshotDiff::between(&a, &partial)
            .storage_changes
            .is_none()
    );
}
