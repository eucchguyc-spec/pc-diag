use chrono::DateTime;
use diag_model::*;
use serde_json::{Value, json};

fn snap() -> SystemSnapshot {
    let mut s = SystemSnapshot::new(DateTime::UNIX_EPOCH, 1, None);
    s.gpu = Some(GpuAndDisplayReport {
        adapters: vec![GpuAdapterReport {
            instance_id: Some("PCI\\A".into()),
            luid: "01".into(),
            name: "A".into(),
            device_id: 0x1234,
            driver_version: Some("1.0".into()),
            tags: vec![DiagnosticTag::FanStall],
            pcie_link: Some(PcieLinkInfo {
                current_gen: Some(1),
                current_width: Some(16),
                max_gen: Some(4),
                max_width: Some(16),
                is_downgraded: true,
            }),
            ..Default::default()
        }],
        displays: vec![DisplayOutputReport {
            monitor_name: Some("panel".into()),
            display_name: "DISPLAY1".into(),
            is_primary: true,
            adapter_luid: "01".into(),
            adapter_name: "A".into(),
            current_refresh_hz: 60.0,
            ..Default::default()
        }],
        ..Default::default()
    });
    s.platform = Some(PlatformReport {
        bios: Some(BiosInfo {
            version: "v1".into(),
            ..Default::default()
        }),
        memory: MemoryTopologyReport {
            dimms: vec![MemoryDimmInfo {
                populated: true,
                slot_locator: "A2".into(),
                configured_speed_mts: Some(4800),
                ..Default::default()
            }],
            ..Default::default()
        },
        flags: PlatformFlags {
            resizable_bar: Some(false),
            ..Default::default()
        },
        device_problems: vec![problem("usb\\one", 10), problem("usb\\two", 28)],
        ..Default::default()
    });
    s
}

fn problem(id: &str, code: u32) -> DeviceProblemEntry {
    DeviceProblemEntry {
        instance_id: id.into(),
        problem_code: code,
        ..Default::default()
    }
}

fn change(rows: &[HardwareChange], field: &str, old: Value, new: Value) {
    assert!(
        rows.iter()
            .any(|r| r.field == field && r.old == old && r.new == new),
        "{field} {old} -> {new} in {rows:#?}"
    );
}

#[test]
fn gpu_probe_data_is_optional_and_preserves_explicit_zero() {
    let mut t: GpuTelemetry =
        serde_json::from_value(json!({"provider":"Nvml","fan_rpm":0})).unwrap();
    assert_eq!(t.memory_temp_probe, None);
    assert_eq!(t.wddm_voltage_status, None);
    assert_eq!(t.wddm_voltage_mv, None);
    assert_eq!(t.fan_rpm, Some(0));

    t.wddm_voltage_mv = Some(0);
    t.wddm_voltage_status = Some(WddmVoltageStatus::ZeroReported);
    t.memory_temp_probe = Some(MemoryTempProbe {
        nvml_query_status: Some(0),
        nvml_field_status: Some(3),
        nvml_thermal_status: Some(0),
        thermal_targets: vec![1],
        ..Default::default()
    });
    let bytes = serde_json::to_vec(&t).unwrap();
    assert_eq!(serde_json::from_slice::<GpuTelemetry>(&bytes).unwrap(), t);
}

#[test]
fn driver_link_and_tags_are_separate_from_live_readings() {
    let old = snap();
    let mut new = old.clone();
    let a = &mut new.gpu.as_mut().unwrap().adapters[0];
    a.driver_version = Some("1.1".into());
    a.tags = vec![DiagnosticTag::ThrottleActive];
    a.pcie_link.as_mut().unwrap().current_gen = Some(4);
    a.vram_current_usage_bytes = Some(1024);
    let gpu = SnapshotDiff::between(&old, &new).gpu_changes.unwrap();
    change(&gpu, "driver_version", json!("1.0"), json!("1.1"));
    change(&gpu, "tag", json!("FanStall"), Value::Null);
    change(&gpu, "tag", Value::Null, json!("ThrottleActive"));
    assert!(
        gpu.iter().any(|r| r.field == "pcie_link"
            && r.old["current_gen"] == 1
            && r.new["current_gen"] == 4)
    );
    assert_eq!(gpu.len(), 4);
}

#[test]
fn refreshed_luid_display_number_and_dimm_order_are_not_configuration_changes() {
    let mut old = snap();
    old.platform
        .as_mut()
        .unwrap()
        .memory
        .dimms
        .push(MemoryDimmInfo {
            slot_locator: "B2".into(),
            ..Default::default()
        });
    let mut new = old.clone();
    let r = new.gpu.as_mut().unwrap();
    r.adapters[0].luid = "02".into();
    r.adapters[0].instance_id = Some("pci\\a".into());
    r.displays[0].adapter_luid = "02".into();
    r.displays[0].display_name = "DISPLAY2".into();
    new.platform.as_mut().unwrap().memory.dimms.reverse();
    let diff = SnapshotDiff::between(&old, &new);
    assert_eq!(diff.gpu_changes, Some(vec![]));
    assert_eq!(diff.display_changes, Some(vec![]));
    assert_eq!(diff.platform_changes, Some(vec![]));
}

#[test]
fn monitor_can_move_to_another_adapter_and_change_refresh_rate() {
    let old = snap();
    let mut new = old.clone();
    let d = &mut new.gpu.as_mut().unwrap().displays[0];
    d.adapter_luid = "03".into();
    d.adapter_name = "B".into();
    d.current_refresh_hz = 180.0;
    let display = SnapshotDiff::between(&old, &new).display_changes.unwrap();
    change(&display, "current_refresh_hz", json!(60.0), json!(180.0));
    change(
        &display,
        "adapter",
        json!({"luid":"01","name":"A","instance_id":"PCI\\A"}),
        json!({"luid":"03","name":"B"}),
    );
}

#[test]
fn platform_firmware_clocks_flags_and_problems_include_additions_removals_and_changes() {
    let old = snap();
    let mut new = old.clone();
    let p = new.platform.as_mut().unwrap();
    p.bios.as_mut().unwrap().version = "v2".into();
    p.memory.dimms[0].configured_speed_mts = Some(5600);
    p.memory.total_capacity_bytes = 1 << 34;
    p.flags.resizable_bar = Some(true);
    p.flags.vbs_status = "Running".into();
    p.flags.fast_startup_enabled = Some(false);
    p.flags.active_power_plan_guid = Some("ABCD".into());
    p.device_problems = vec![problem("USB\\TWO", 31), problem("USB\\three", 43)];
    let changes = SnapshotDiff::between(&old, &new).platform_changes.unwrap();
    for (field, a, b) in [
        ("version", json!("v1"), json!("v2")),
        ("configured_speed_mts", json!(4800), json!(5600)),
        ("total_capacity_bytes", json!(0), json!(1_u64 << 34)),
        ("resizable_bar", json!(false), json!(true)),
        ("vbs_status", json!("Unknown"), json!("Running")),
        ("fast_startup_enabled", Value::Null, json!(false)),
        ("active_power_plan_guid", Value::Null, json!("ABCD")),
        ("problem_code", json!(10), Value::Null),
        ("problem_code", json!(28), json!(31)),
        ("problem_code", Value::Null, json!(43)),
    ] {
        change(&changes, field, a, b);
    }
    assert_eq!(changes.len(), 10);
}

#[test]
fn missing_modules_skip_comparisons_and_legacy_snapshots_still_round_trip() {
    let old:SystemSnapshot=serde_json::from_value(json!({"schema_version":1,"captured_at_utc":"1970-01-01T00:00:00Z","lookback_days":14,"events":null})).unwrap();
    let s = snap();
    assert_eq!(
        serde_json::from_value::<SystemSnapshot>(json!(s)).unwrap(),
        s
    );
    let diff = SnapshotDiff::between(&s, &old);
    let v = json!(diff);
    assert!(
        v.get("gpu_changes").is_none()
            && v.get("display_changes").is_none()
            && v.get("platform_changes").is_none()
    );
    assert_eq!(serde_json::from_value::<SnapshotDiff>(v).unwrap(), diff);
}

#[test]
fn permission_failure_is_not_a_removed_device_or_ram_change() {
    let old = snap();
    let mut partial = old.clone();
    partial.gpu = Some(GpuAndDisplayReport {
        adapters_complete: Some(false),
        displays_complete: Some(false),
        ..Default::default()
    });
    let p = partial.platform.as_mut().unwrap();
    p.smbios_available = Some(false);
    p.device_scan_complete = Some(false);
    p.device_problems.clear();
    p.bios = None;
    p.memory = Default::default();
    let diff = SnapshotDiff::between(&old, &partial);
    let fields = |v: Option<Vec<HardwareChange>>| {
        v.unwrap().into_iter().map(|c| c.field).collect::<Vec<_>>()
    };
    assert_eq!(fields(diff.gpu_changes), ["adapters_complete"]);
    assert_eq!(fields(diff.display_changes), ["displays_complete"]);
    assert_eq!(
        fields(diff.platform_changes),
        ["smbios_available", "device_scan_complete"]
    );
}

#[test]
fn filter_change_does_not_report_a_disabled_device_as_resolved() {
    let new = snap();
    let mut old = new.clone();
    let p = old.platform.as_mut().unwrap();
    p.include_disabled = true;
    p.device_problems.push(problem("DISABLED", 22));
    let rows = SnapshotDiff::between(&old, &new).platform_changes.unwrap();
    assert_eq!(rows.len(), 1);
    change(&rows, "include_disabled", json!(true), json!(false));
}

#[test]
fn indirect_luid_keeps_primary_on_same_physical_card() {
    let old = snap();
    let mut new = old.clone();
    let g = new.gpu.as_mut().unwrap();
    g.adapters[0].alias_luids.push("aabb".into());
    g.displays[0].adapter_luid = "AABB".into();
    assert_eq!(
        SnapshotDiff::between(&old, &new).display_changes,
        Some(vec![])
    );
}

#[test]
fn incomplete_adapter_query_keeps_independent_refresh_changes() {
    let mut old = snap();
    old.gpu.as_mut().unwrap().displays[0].tags = vec![DiagnosticTag::OutputOnIgpu];
    let mut new = old.clone();
    let gpu = new.gpu.as_mut().unwrap();
    gpu.adapters.clear();
    gpu.adapters_complete = Some(false);
    gpu.displays[0].tags = vec![DiagnosticTag::RefreshRateMismatch];
    let rows = SnapshotDiff::between(&old, &new).display_changes.unwrap();
    assert_eq!(rows.len(), 1);
    change(&rows, "tag", Value::Null, json!("RefreshRateMismatch"));
}

#[test]
fn real_transition_from_disabled_to_failed_is_visible_even_when_filter_changes() {
    let mut old = snap();
    let p = old.platform.as_mut().unwrap();
    p.include_disabled = true;
    p.device_problems = vec![problem("PCI-A", 22)];
    let mut new = old.clone();
    let p = new.platform.as_mut().unwrap();
    p.include_disabled = false;
    p.device_problems = vec![problem("PCI-A", 43)];
    let rows = SnapshotDiff::between(&old, &new).platform_changes.unwrap();
    change(&rows, "problem_code", json!(22), json!(43));
}

#[test]
fn distinct_devices_can_share_a_model_and_reuse_a_luid_after_reboot() {
    let old = snap();
    let mut new = old.clone();
    new.gpu.as_mut().unwrap().adapters[0].instance_id = Some("PCI\\B".into());
    let diff = SnapshotDiff::between(&old, &new);
    change(
        &diff.gpu_changes.unwrap(),
        "adapter",
        json!("PCI\\A"),
        json!("PCI\\B"),
    );
    let displays = diff.display_changes.unwrap();
    assert_eq!(displays.len(), 1);
    assert_eq!(displays[0].target, "primary");
    assert_eq!(displays[0].new["instance_id"], "PCI\\B");
}
