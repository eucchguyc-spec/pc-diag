use diag_core::{sensor_tree_text, write_snapshot_markdown};
use diag_model::{
    HardwareNodeKind, HardwareSensorNode, PawnioStatus, SensorCategory, SensorGroup, SensorRow,
    SensorSourceTier, SystemSnapshot, UnifiedSensorTreeReport,
};

#[test]
fn clipboard_and_markdown_preserve_units_and_hide_revoked_readings() {
    let tree = UnifiedSensorTreeReport {
        pawnio_status: PawnioStatus::ActiveManaged,
        nodes: vec![HardwareSensorNode {
            id: "node.mb".into(),
            kind: HardwareNodeKind::Motherboard,
            name: "Board | <A>\nB".into(),
            groups: vec![SensorGroup {
                category: SensorCategory::Voltages,
                rows: vec![SensorRow {
                    id: "mb.voltage.12v".into(),
                    label: "+12V".into(),
                    unit: "V".into(),
                    decimals: 3,
                    source_tier: SensorSourceTier::PawnIo,
                    value: Some(12.033),
                    issue: None,
                    min: Some(11.913),
                    max: Some(12.145),
                    is_alert: false,
                }],
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    let markdown = |tree: &UnifiedSensorTreeReport| {
        let mut snapshot = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 14, None);
        snapshot.sensor_tree = Some(tree.clone());
        let mut text = Vec::new();
        write_snapshot_markdown(&mut text, &snapshot).unwrap();
        String::from_utf8(text).unwrap()
    };
    let md = markdown(&tree);
    assert!(md.contains("Board \\| &lt;A&gt; B"));
    for text in [md, sensor_tree_text(&tree)] {
        for marker in ["+12V", "12.033 V", "11.913 V", "12.145 V", "Min", "Max"] {
            assert!(text.contains(marker), "{text}");
        }
    }
    let disabled = UnifiedSensorTreeReport {
        pawnio_status: PawnioStatus::Disabled,
        ..tree
    };
    for text in [markdown(&disabled), sensor_tree_text(&disabled)] {
        assert!(text.contains("N/A (needs PawnIO)"));
        assert!(!text.contains("12.033") && !text.contains("11.913") && !text.contains("12.145"));
    }
}
