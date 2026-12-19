use diag_model::*;
use serde_json::{from_str, from_value, to_value};

fn tree() -> UnifiedSensorTreeReport {
    let node = |id: &str, label: &str, category, rows: &[(&str, &str, &str)]| HardwareSensorNode {
        id: format!("node.{id}"),
        name: label.into(),
        groups: vec![SensorGroup {
            category,
            rows: rows
                .iter()
                .map(|&(key, label, unit)| SensorRow {
                    id: format!("{id}.{key}"),
                    label: label.into(),
                    unit: unit.into(),
                    value: Some(48.5),
                    min: Some(35.5),
                    max: Some(51.),
                    decimals: 1,
                    ..Default::default()
                })
                .collect(),
        }],
        ..Default::default()
    };
    UnifiedSensorTreeReport {
        nodes: vec![
            node(
                "mb",
                "Test board",
                SensorCategory::Voltages,
                &[("voltage.12v", "+12V", "V")],
            ),
            node(
                "gpu.0",
                "Device A",
                SensorCategory::Temperatures,
                &[
                    ("temp.hotspot", "Hot Spot", "°C"),
                    ("temp.core", "GPU Core", "°C"),
                ],
            ),
            node(
                "gpu.1",
                "Device B",
                SensorCategory::Fans,
                &[("fan.0", "Fan #1", "RPM")],
            ),
        ],
        ..Default::default()
    }
}

#[test]
fn missing_reasons_are_optional_and_invalidated_with_their_source() {
    let mut row: SensorRow = from_str(r#"{"id":"mb.fan.sys1","source_tier":"PawnIo"}"#).unwrap();
    assert!(row.issue.is_none());
    row.issue = Some(SensorIssue::FanInput { raw_rpm: 0 });
    assert_eq!(
        from_value::<SensorRow>(to_value(&row).unwrap()).unwrap(),
        row
    );
    let mut report = tree();
    report.nodes[0].groups[0].rows = vec![row];
    report.invalidate_kernel(PawnioStatus::RequiresElevation);
    assert_eq!(
        report.nodes[0].groups[0].rows[0].issue,
        Some(SensorIssue::RequiresElevation)
    );
}

#[test]
fn legacy_snapshot_and_diff_do_not_require_a_sensor_tree() {
    let old:SystemSnapshot=from_str(r#"{"schema_version":1,"captured_at_utc":"2026-12-16T10:00:00Z","lookback_days":14,"events":null}"#).unwrap();
    assert!(old.sensor_tree.is_none());
    assert!(to_value(&old).unwrap().get("sensor_tree").is_none());
    let mut new = old.clone();
    new.sensor_tree = Some(tree());
    let diff = SnapshotDiff::between(&old, &new);
    assert!(diff.sensor_changes.is_none());
    assert_eq!(
        from_value::<SnapshotDiff>(to_value(&diff).unwrap()).unwrap(),
        diff
    );
    assert_eq!(
        from_value::<SystemSnapshot>(to_value(&new).unwrap()).unwrap(),
        new
    );
}

#[test]
fn compact_case_insensitive_search_preserves_parent_paths() {
    let report = tree();
    let hot = report.filtered("HotSpot");
    assert_eq!(hot.nodes.len(), 1);
    let node = &hot.nodes[0];
    assert_eq!(node.id, "node.gpu.0");
    assert_eq!(node.groups[0].category, SensorCategory::Temperatures);
    assert_eq!(node.groups[0].rows.len(), 1);
    assert_eq!(node.groups[0].rows[0].id, "gpu.0.temp.hotspot");
    assert_eq!(report.filtered("teMP").nodes[0].groups[0].rows.len(), 2);
    assert_eq!(report.filtered("FAN").nodes[0].name, "Device B");
    assert_eq!(report.filtered("12v").nodes[0].name, "Test board");
    assert_eq!(report.filtered("Device A").nodes[0].groups[0].rows.len(), 2);
    assert_eq!(report.filtered("  "), report);
    assert!(report.filtered("unknown sensor").nodes.is_empty());
}

#[test]
fn compare_common_identified_rows_only_even_when_reordered() {
    let mut a = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 1, None);
    a.sensor_tree = Some(tree());
    let mut b = a.clone();
    let t = b.sensor_tree.as_mut().unwrap();
    let g = &mut t.nodes[1].groups[0];
    g.rows[0].value = Some(45.);
    g.rows[0].max = Some(55.);
    g.rows[1].value = None;
    g.rows.reverse();
    t.nodes.reverse();
    let diff = SnapshotDiff::between(&a, &b).sensor_changes.unwrap();
    assert_eq!(diff.len(), 2);
    assert!(
        diff.iter()
            .all(|d| d.target == "Device A" && d.field.starts_with("gpu.0.temp.hotspot."))
    );
    b.sensor_tree.as_mut().unwrap().nodes[1].name = "replacement".into();
    assert!(
        SnapshotDiff::between(&a, &b)
            .sensor_changes
            .unwrap()
            .is_empty()
    );
}
