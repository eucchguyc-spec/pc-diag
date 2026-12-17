use diag_model::{KernelSensorSnapshot, PawnioStatus, SnapshotDiff, SystemSnapshot};
use serde_json::{from_str, from_value, to_value};

#[test]
fn legacy_snapshots_compare_without_any_sensor_rows() {
    let old: SystemSnapshot = from_str(r#"{"schema_version":1,"captured_at_utc":"2026-01-01T00:00:00Z","lookback_days":14,"events":null}"#).unwrap();
    assert!(old.kernel_sensors.is_none());
    assert!(to_value(&old).unwrap().get("kernel_sensors").is_none());
    let mut current = old.clone();
    current.kernel_sensors = Some(KernelSensorSnapshot {
        status: PawnioStatus::ActiveAttached,
        cpu_vendor: "Intel".into(),
        cpu_package_temp_c: Some(44.25),
        ..Default::default()
    });
    assert!(
        SnapshotDiff::between(&old, &current)
            .platform_changes
            .is_none()
    );
    let value = to_value(&current).unwrap();
    assert!(value["kernel_sensors"].get("cpu_package_power_w").is_none());
    assert_eq!(from_value::<SystemSnapshot>(value).unwrap(), current);
    assert_eq!(
        from_str::<KernelSensorSnapshot>("{}").unwrap(),
        KernelSensorSnapshot::default()
    );
    assert!(!PawnioStatus::default().is_active());
}
