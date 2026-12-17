use chrono::DateTime;
use diag_model::*;

#[test]
fn storage_keeps_large_counters_nullable_attributes_and_scan_results() {
    let mut snapshot = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, None);
    snapshot.storage = Some(vec![
        DriveStorageReport {
            media_kind: DriveMediaKind::Nvme,
            nvme_smart: Some(NvmeSmartData {
                data_units_read: u128::MAX,
                data_units_written: 1u128 << 72,
                ..Default::default()
            }),
            scan: Some(SurfaceScanSummary {
                bytes_total: 4_000_000_000_000,
                mode: ScanMode::AllocatedOnly,
                peak_temp_c: Some(62),
                slow_ratio: 0.125,
                status: ScanStatus::Interrupted,
                ..Default::default()
            }),
            ..Default::default()
        },
        DriveStorageReport {
            media_kind: DriveMediaKind::Hdd,
            ata_smart: Some(AtaSmartData {
                udma_crc_errors: Some(2),
                raw_attributes: [(199, 2)].into(),
                ..Default::default()
            }),
            tags: vec![DiagnosticTag::InterfaceLink],
            ..Default::default()
        },
    ]);
    let json = serde_json::to_vec(&snapshot).unwrap();
    let parsed: SystemSnapshot = serde_json::from_slice(&json).unwrap();
    assert_eq!(parsed, snapshot);
}

#[test]
fn schema_one_event_snapshots_need_no_storage_section() {
    let old = r#"{"schema_version":1,"lookback_days":14,"captured_at_utc":"2026-01-01T00:00:00Z","events":null}"#;
    let snapshot: SystemSnapshot = serde_json::from_str(old).unwrap();
    assert_eq!(snapshot.storage, None);
    assert!(
        !serde_json::to_string(&snapshot)
            .unwrap()
            .contains("storage")
    );
}
