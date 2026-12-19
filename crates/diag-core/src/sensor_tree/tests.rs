use super::*;
use diag_model::{
    DriveMediaKind, FanReading, GpuTelemetry, NvmeSmartData, SensorRow, VoltageReading,
};

fn input<'a>(
    cpu: &'a CpuMemorySample,
    kernel: Option<&'a KernelSensorSnapshot>,
) -> SensorInputs<'a> {
    SensorInputs {
        cpu,
        board: "Board",
        dimms: 2,
        memory_name: "DDR4",
        gpus: &[],
        disks: &[],
        status: kernel.map(|k| k.status.clone()).unwrap_or_default(),
        kernel,
    }
}

fn row<'a>(report: &'a UnifiedSensorTreeReport, id: &str) -> &'a SensorRow {
    report
        .nodes
        .iter()
        .flat_map(|n| &n.groups)
        .flat_map(|g| &g.rows)
        .find(|r| r.id == id)
        .unwrap()
}

#[test]
fn three_samples_reset_then_new_extrema_start_from_visible_values() {
    let mut monitor = SensorTreeCollector::default();
    let cpu = CpuMemorySample::default();
    let mut kernel = KernelSensorSnapshot {
        status: PawnioStatus::ActiveAttached,
        ..Default::default()
    };
    let mut tick = |t, rpm| {
        kernel.cpu_package_temp_c = Some(t);
        kernel.fans = vec![FanReading {
            label: "CPU_FAN".into(),
            rpm,
        }];
        monitor.collect(input(&cpu, Some(&kernel)))
    };
    tick(65., 1450);
    tick(40., 870);
    let mut report = tick(53., 1150);
    let stats = |report: &UnifiedSensorTreeReport, id: &str| {
        let r = row(report, id);
        (r.value, r.min, r.max)
    };
    assert_eq!(
        stats(&report, "cpu.temp.package"),
        (Some(53.), Some(40.), Some(65.))
    );
    assert_eq!(
        stats(&report, "mb.fan.0"),
        (Some(1150.), Some(870.), Some(1450.))
    );
    monitor.seed(&mut report);
    assert_eq!(
        stats(&report, "cpu.temp.package"),
        (Some(53.), Some(53.), Some(53.))
    );
    assert_eq!(
        stats(&report, "mb.fan.0"),
        (Some(1150.), Some(1150.), Some(1150.))
    );
    kernel.cpu_package_temp_c = Some(127.);
    kernel.fans[0].rpm = 65535;
    report = monitor.collect(input(&cpu, Some(&kernel)));
    assert_eq!(
        stats(&report, "cpu.temp.package"),
        (None, Some(53.), Some(53.))
    );
    assert_eq!(stats(&report, "mb.fan.0"), (None, Some(1150.), Some(1150.)));
    monitor.seed(&mut report);
    assert_eq!(stats(&report, "mb.fan.0"), (None, None, None));
}

#[test]
fn filtered_rows_keep_parent_nodes_and_missing_values_are_not_zeroes() {
    let cpu = CpuMemorySample {
        performance_pct: Some(133.),
        total_pct: Some(0.),
        ..Default::default()
    };
    let mut monitor = SensorTreeCollector::default();
    let mut kernel = KernelSensorSnapshot {
        status: PawnioStatus::ActiveManaged,
        cpu_vcore_v: Some(1.1),
        ..Default::default()
    };
    let fan = |n, rpm| FanReading {
        label: format!("Fan #{n}"),
        rpm,
    };
    kernel.fans = vec![fan(1, 1300), fan(3, 1200)];
    monitor.collect(input(&cpu, Some(&kernel)));
    kernel.fans = vec![fan(3, 1000)];
    let active = monitor.collect(input(&cpu, Some(&kernel)));
    let filtered = active.filtered("Fan #3");
    assert_eq!(filtered.nodes.len(), 1);
    let mb = &filtered.nodes[0];
    assert_eq!(mb.id, "node.mb");
    assert_eq!(mb.groups.len(), 1);
    assert_eq!(mb.groups[0].rows.len(), 1);
    let f = &mb.groups[0].rows[0];
    assert_eq!((f.min, f.max), (Some(1000.), Some(1200.)));
    let mut blocked = input(&cpu, Some(&kernel));
    blocked.status = PawnioStatus::BlockedByAntiCheat {
        detected: vec!["vgk".into()],
    };
    let report = monitor.collect(blocked);
    assert_eq!(row(&report, "cpu.load.total").value, Some(0.));
    assert_eq!(row(&report, "cpu.load.performance").value, Some(133.));
    for r in report
        .nodes
        .iter()
        .flat_map(|n| &n.groups)
        .flat_map(|g| &g.rows)
        .filter(|r| r.source_tier == SensorSourceTier::PawnIo)
    {
        assert_eq!((r.value, r.min, r.max), (None, None, None));
    }
}

#[test]
fn unavailable_kernel_provider_leaves_user_mode_cpu_ram_gpu_and_smart_live() {
    let cpu = CpuMemorySample {
        total_pct: Some(43.),
        load_pct: Some(62.),
        ..Default::default()
    };
    let disk = DriveStorageReport {
        device_index: 2,
        media_kind: DriveMediaKind::Nvme,
        nvme_smart: Some(NvmeSmartData {
            temperature_c: Some(38),
            ..Default::default()
        }),
        ..Default::default()
    };
    let gpu = GpuAdapterReport {
        adapter_index: 3,
        telemetry: Some(GpuTelemetry {
            hotspot_temp_c: Some(68),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut monitor = SensorTreeCollector::default();
    for status in [
        PawnioStatus::Disabled,
        PawnioStatus::MissingPawnIoDriver,
        PawnioStatus::BundledInstallerReady,
        PawnioStatus::RequiresElevation,
        PawnioStatus::LoadFailed {
            reason: "Open failed".into(),
        },
    ] {
        let report = monitor.collect(SensorInputs {
            status,
            disks: std::slice::from_ref(&disk),
            gpus: std::slice::from_ref(&gpu),
            ..input(&cpu, None)
        });
        for (id, value) in [
            ("cpu.load.total", 43.),
            ("ram.load", 62.),
            ("gpu.3.temp.hotspot", 68.),
            ("disk.2.temp.drive", 38.),
        ] {
            assert_eq!(row(&report, id).value, Some(value), "{id}");
        }
    }
}

#[test]
fn gpu_indices_and_disk_replacement_do_not_mix_measurements() {
    let cpu = CpuMemorySample::default();
    let mut monitor = SensorTreeCollector::default();
    let mut disk = DriveStorageReport {
        serial: "private".into(),
        model: "SSD".into(),
        device_index: 2,
        media_kind: DriveMediaKind::Nvme,
        nvme_smart: Some(NvmeSmartData {
            data_units_read: 1000,
            percentage_used: Some(101),
            temperature_c: Some(42),
            ..Default::default()
        }),
        ..Default::default()
    };
    let gpu = GpuAdapterReport {
        adapter_index: 3,
        vram_current_usage_bytes: Some(80000),
        telemetry: Some(GpuTelemetry {
            hotspot_temp_c: Some(109),
            fan_rpms: vec![None, Some(1320)],
            ..Default::default()
        }),
        ..Default::default()
    };
    let report = monitor.collect(SensorInputs {
        gpus: &[gpu],
        disks: std::slice::from_ref(&disk),
        ..input(&cpu, None)
    });
    assert_eq!(row(&report, "gpu.3.fan.1.rpm").value, Some(1320.));
    assert_eq!(row(&report, "gpu.3.vram.used").value, None);
    assert!(row(&report.filtered("hotspot"), "gpu.3.temp.hotspot").is_alert);
    assert_eq!(row(&report, "disk.2.life").value, Some(0.));
    assert_eq!(row(&report, "disk.2.reads").value, Some(0.512));
    disk.serial = "replacement".into();
    disk.nvme_smart.as_mut().unwrap().temperature_c = Some(62);
    let report = monitor.collect(SensorInputs {
        disks: &[disk],
        ..input(&cpu, None)
    });
    assert_eq!(row(&report, "disk.2.temp.drive").min, Some(62.));
}

#[test]
fn untrusted_voltage_pins_and_nonfinite_values_never_pollute_history() {
    let cpu = CpuMemorySample {
        load_pct: Some(f64::NAN),
        ..Default::default()
    };
    let mut monitor = SensorTreeCollector::default();
    let mut k = KernelSensorSnapshot {
        status: PawnioStatus::ActiveAttached,
        cpu_vcore_v: Some(1.8),
        ..Default::default()
    };
    for (label, volts) in [("+12V", 13.6), ("+5V", 4.2), ("+3.3V", 0.), ("Unknown", 5.)] {
        k.voltages.push(VoltageReading {
            label: label.into(),
            volts,
        });
    }
    let report = monitor.collect(input(&cpu, Some(&k)));
    for r in &report.nodes[0].groups[0].rows {
        assert_eq!(r.min, None);
    }
    assert_eq!(row(&report, "ram.load").max, None);
    k.voltages[0].volts = 12.25;
    let report = monitor.collect(input(&cpu, Some(&k)));
    assert_eq!(row(&report, "mb.voltage.12v").min, Some(12.25));
}
