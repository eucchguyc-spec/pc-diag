use super::*;
use diag_model::{
    DriveMediaKind, FanReading, GpuTelemetry, NvmeSmartData, SensorRow, VoltageReading,
};

#[test]
fn confirmed_sparse_memory_addresses_do_not_create_phantom_placeholders() {
    use diag_model::{DimmThermalProbe, DimmThermalStatus, TempReading};
    let cpu = CpuMemorySample::default();
    let kernel = KernelSensorSnapshot {
        status: PawnioStatus::ActiveAttached,
        dimm_temps: vec![TempReading {
            label: "DIMM #2".into(),
            celsius: 42.,
        }],
        dimm_probes: vec![DimmThermalProbe {
            index: 4,
            status: DimmThermalStatus::ReadFailed,
            ..Default::default()
        }],
        ..Default::default()
    };
    let tree = SensorTreeCollector::default().collect(input(&cpu, Some(&kernel)));
    assert!(tree.filtered("ram.temp.dimm.1").nodes.is_empty());
    assert_eq!(row(&tree, "ram.temp.dimm.2").value, Some(42.));
    assert!(matches!(
        row(&tree, "ram.temp.dimm.4").issue,
        Some(SensorIssue::Dimm { .. })
    ));
}

#[test]
fn missing_sensors_explain_the_query_without_calling_it_a_hardware_fault() {
    use diag_model::{DimmThermalProbe, DimmThermalStatus, MemoryTempProbe, WddmVoltageStatus};
    let cpu = CpuMemorySample::default();
    let kernel = KernelSensorSnapshot {
        status: PawnioStatus::ActiveAttached,
        dimm_probes: vec![DimmThermalProbe {
            index: 1,
            status: DimmThermalStatus::NotAdvertised,
            ..Default::default()
        }],
        rejected_fans: vec![FanReading {
            label: "SYS_FAN1".into(),
            rpm: 0,
        }],
        ..Default::default()
    };
    let gpu = GpuAdapterReport {
        telemetry: Some(GpuTelemetry {
            memory_temp_probe: Some(MemoryTempProbe {
                nvml_query_status: Some(0),
                nvml_field_status: Some(3),
                ..Default::default()
            }),
            wddm_voltage_status: Some(WddmVoltageStatus::ZeroReported),
            wddm_voltage_mv: Some(0),
            ..Default::default()
        }),
        ..Default::default()
    };
    let disk = DriveStorageReport {
        media_kind: DriveMediaKind::Nvme,
        nvme_smart: Some(NvmeSmartData {
            temperature_sensors_kelvin: Some([0, 65535]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let report = SensorTreeCollector::default().collect(SensorInputs {
        gpus: &[gpu],
        disks: &[disk],
        ..input(&cpu, Some(&kernel))
    });
    let text = crate::sensor_tree_text(&report);
    for (id, evidence) in [
        ("mb.fan.sys1", "Super I/O 0x0000"),
        ("ram.temp.dimm.1", "DDR4 SPD byte 14"),
        ("gpu.0.voltage.core", "0 mV"),
        ("gpu.0.temp.memory", "field 82=3 (NOT_SUPPORTED)"),
        ("disk.0.temp.sensor.1", "0 K"),
        ("disk.0.temp.sensor.2", "65535 K"),
    ] {
        let r = row(&report, id);
        assert_eq!(
            (r.min, r.value, r.max, r.is_alert),
            (None, None, None, false)
        );
        let issue = r.issue.as_ref().unwrap();
        assert!(!crate::sensor_issue_detail(issue, true).is_empty());
        assert!(text.contains(evidence), "{id} {text}");
    }
}

#[test]
fn ata_totals_use_decimal_gigabytes_and_unknown_is_not_a_zero() {
    let cpu = CpuMemorySample::default();
    let mut monitor = SensorTreeCollector::default();
    let mut drive = DriveStorageReport {
        media_kind: DriveMediaKind::Hdd,
        ata_smart: Some(diag_model::AtaSmartData {
            total_host_reads_tb: Some(2.7),
            total_host_writes_tb: Some(0.),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut sample = |disk: &DriveStorageReport| {
        monitor.collect(SensorInputs {
            disks: std::slice::from_ref(disk),
            ..input(&cpu, None)
        })
    };
    let first = sample(&drive);
    assert_eq!(row(&first, "disk.0.reads").value, Some(2700.));
    assert_eq!(row(&first, "disk.0.writes").value, Some(0.));
    drive.ata_smart.as_mut().unwrap().total_host_reads_tb = None;
    let second = sample(&drive);
    let r = row(&second, "disk.0.reads");
    assert_eq!((r.value, r.min), (None, Some(2700.)));
    assert!(matches!(r.issue, Some(SensorIssue::AtaCounter { .. })));
}

#[test]
fn reported_gpu_zero_rpm_survives_without_inferring_it_from_duty_cycle() {
    let cpu = CpuMemorySample::default();
    let mut monitor = SensorTreeCollector::default();
    let mut sample = |rpm| {
        let gpu = GpuAdapterReport {
            telemetry: Some(GpuTelemetry {
                provider: diag_model::GpuTelemetryProvider::Nvml,
                fan_rpms: vec![rpm],
                fan_percents: vec![Some(0)],
                ..Default::default()
            }),
            ..Default::default()
        };
        let tree = monitor.collect(SensorInputs {
            gpus: &[gpu],
            ..input(&cpu, None)
        });
        let rpm = row(&tree, "gpu.0.fan.0.rpm");
        (rpm.value, rpm.min, rpm.max)
    };
    assert_eq!(sample(None), (None, None, None));
    assert_eq!(sample(Some(0)), (Some(0.), Some(0.), Some(0.)));
    assert_eq!(sample(Some(944)), (Some(944.), Some(0.), Some(944.)));
    assert_eq!(sample(Some(65535)), (None, Some(0.), Some(944.)));
}

#[test]
fn single_msi_pump_header_has_one_stable_row_and_asus_keeps_its_own_header() {
    let cpu = CpuMemorySample::default();
    let mut monitor = SensorTreeCollector::default();
    let mut k = KernelSensorSnapshot {
        status: PawnioStatus::ActiveAttached,
        fans: vec![FanReading {
            label: "PUMP_FAN".into(),
            rpm: 2056,
        }],
        ..Default::default()
    };
    let report = monitor.collect(SensorInputs {
        board: "PRO B660M-A WIFI DDR4 (MS-7D43)",
        ..input(&cpu, Some(&k))
    });
    assert_eq!(row(&report, "mb.fan.input.PUMP_FAN").value, Some(2056.));
    assert!(report.filtered("AIO_PUMP").nodes.is_empty());
    k.fans[0].label = "AIO_PUMP".into();
    assert_eq!(
        row(&monitor.collect(input(&cpu, Some(&k))), "mb.fan.pump").value,
        Some(2056.)
    );
}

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
