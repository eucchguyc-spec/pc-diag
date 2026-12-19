use super::rows::Rows;
use diag_model::{
    DiagnosticTag, DriveMediaKind, DriveStorageReport, GpuAdapterReport, HardwareNodeKind,
    HardwareSensorNode, PcieLinkInfo, SensorCategory::*, SensorIssue, SensorSourceTier::UserMode,
};

fn link(info: &PcieLinkInfo) -> Option<String> {
    let current = info
        .current_gen
        .zip(info.current_width)
        .map(|(generation, width)| format!("{generation}.0 ×{width}"));
    let max = info
        .max_gen
        .zip(info.max_width)
        .map(|(generation, width)| format!("{generation}.0 ×{width}"));
    match (current, max) {
        (Some(c), Some(m)) if c != m => Some(format!("PCIe {m} @ {c}")),
        (Some(c), _) => Some(format!("PCIe {c}")),
        (None, Some(m)) => Some(format!("PCIe {m} max")),
        _ => None,
    }
}

pub(super) fn gpu(adapter: &GpuAdapterReport, key: String) -> HardwareSensorNode {
    let fallback = Default::default();
    let t = adapter.telemetry.as_ref().unwrap_or(&fallback);
    let pcie = t.nvml_pcie_link.as_ref().or(adapter.pcie_link.as_ref());
    let mut rows = Rows::new(
        key,
        HardwareNodeKind::Gpu,
        &adapter.name,
        pcie.and_then(link),
        UserMode,
    );
    let voltage = rows.push(
        Voltages,
        "voltage.core",
        "GPU Core Voltage",
        "V",
        t.core_voltage_v.filter(|v| (0.1..=2.0).contains(v)),
    );
    if voltage.value.is_none()
        && let Some(status) = t.wddm_voltage_status
    {
        voltage.issue = Some(SensorIssue::GpuVoltage {
            status,
            raw_mv: t.wddm_voltage_mv,
        });
    }
    let paired = t.hotspot_probe.as_ref().and_then(|p| p.paired_celsius());
    let core = paired.map(|p| p.0).or_else(|| t.core_temp_c.map(f64::from));
    let hot = paired
        .map(|p| p.1)
        .or_else(|| t.hotspot_temp_c.map(f64::from));
    rows.temp("temp.core", "GPU Core", core, 90.);
    let hotspot = rows.temp("temp.hotspot", "Hot Spot", hot, 105.);
    hotspot.is_alert |=
        hotspot.value.is_some() && adapter.tags.contains(&DiagnosticTag::ThermalDeltaHigh);
    let memory = rows.temp(
        "temp.memory",
        if t.provider == diag_model::GpuTelemetryProvider::Nvml {
            "GPU Memory Temperature"
        } else {
            "Memory Junction"
        },
        t.memory_junction_temp_c.map(f64::from),
        100.,
    );
    if memory.value.is_none()
        && let Some(probe) = &t.memory_temp_probe
    {
        memory.issue = Some(SensorIssue::GpuMemory {
            probe: probe.clone(),
        });
    }
    if t.provider == diag_model::GpuTelemetryProvider::Adl {
        rows.push(Powers, "power.asic", "ASIC Power", "W", t.power_watts);
    } else {
        rows.push(Powers, "power.board", "Board Power", "W", t.power_watts);
    }
    let count = t.fan_rpms.len().max(t.fan_percents.len()).max(1);
    for index in 0..count {
        let label = format!("GPU Fan #{}", index + 1);
        let value = |values: &[Option<u32>], fallback: Option<u32>| {
            if index == 0 && values.is_empty() {
                fallback
            } else {
                values.get(index).copied().flatten()
            }
        };
        let rpm = value(&t.fan_rpms, t.fan_rpm);
        let pct = value(&t.fan_percents, t.fan_percent);
        rows.push(
            Fans,
            &format!("fan.{index}.rpm"),
            &label,
            "RPM",
            rpm.map(f64::from),
        );
        let fan = rows.push(
            Fans,
            &format!("fan.{index}.pct"),
            &label,
            "%",
            pct.map(f64::from),
        );
        fan.is_alert = pct == Some(0) && adapter.tags.contains(&DiagnosticTag::FanStall);
    }
    let throttled = adapter.tags.contains(&DiagnosticTag::ThrottleActive)
        || t.throttle_reasons_raw
            .is_some_and(diag_gpu::throttle_active);
    let clock = rows.push(
        Clocks,
        "clock.graphics",
        "Graphics Clock",
        "MHz",
        t.graphics_clock_mhz.map(f64::from),
    );
    clock.is_alert = throttled;
    rows.push(
        Clocks,
        "clock.memory",
        "Memory Clock",
        "MHz",
        t.memory_clock_mhz.map(f64::from),
    );
    rows.push(
        Utilization,
        "load.core",
        "GPU Core Load",
        "%",
        t.gpu_load_pct.map(f64::from),
    );
    rows.push(
        Utilization,
        "load.controller",
        "Memory Controller",
        "%",
        t.memory_controller_pct.map(f64::from),
    );
    // DXGI's per-process budget usage is not device-wide VRAM usage.
    rows.push(
        Data,
        "vram.used",
        "VRAM Used",
        "GB",
        t.vram_used_bytes.map(|bytes| bytes as f64 / 1e9),
    );
    rows.push(
        Data,
        "pcie.generation",
        "PCIe Generation",
        "",
        pcie.and_then(|l| l.current_gen).map(f64::from),
    );
    rows.push(
        Data,
        "pcie.width",
        "PCIe Link Width",
        "lanes",
        pcie.and_then(|l| l.current_width).map(f64::from),
    );
    rows.finish()
}

pub(super) fn disk(d: &DriveStorageReport, key: String) -> HardwareSensorNode {
    let nvme = d.nvme_smart.as_ref();
    let ata = d.ata_smart.as_ref();
    let link = d
        .pcie_link
        .as_ref()
        .and_then(link)
        .map(|s| format!(" · {s}"))
        .unwrap_or_default();
    let mut rows = Rows::new(
        key,
        HardwareNodeKind::Storage,
        if d.model.is_empty() {
            "Physical disk"
        } else {
            &d.model
        },
        Some(format!("PhysicalDrive{}{link}", d.device_index)),
        UserMode,
    );
    let limit = f64::from(diag_storage::temperature_limit(d.media_kind));
    let composite = nvme.and_then(|s| s.temperature_c);
    let temp = composite.or_else(|| ata.and_then(|s| s.temperature_c));
    rows.temp(
        "temp.drive",
        "Drive Temperature",
        temp.map(f64::from),
        limit,
    );
    if d.media_kind == DriveMediaKind::Nvme || nvme.is_some() {
        rows.temp(
            "temp.composite",
            "NVMe Composite",
            composite.map(f64::from),
            limit,
        );
        for (n, temp) in [
            nvme.and_then(|s| s.temperature_sensor_1_c),
            nvme.and_then(|s| s.temperature_sensor_2_c),
        ]
        .into_iter()
        .enumerate()
        {
            let i = n + 1;
            let row = rows.temp(
                &format!("temp.sensor.{i}"),
                &format!("Sensor {i}"),
                temp.map(f64::from),
                limit,
            );
            if row.value.is_none()
                && let Some(raw) = nvme.and_then(|s| s.temperature_sensors_kelvin)
            {
                row.issue = Some(SensorIssue::NvmeProbe { raw_kelvin: raw[n] });
            }
        }
    }
    if d.media_kind != DriveMediaKind::Hdd {
        let used = nvme
            .and_then(|s| s.percentage_used)
            .or_else(|| ata.and_then(|s| s.wear_level_used_pct));
        // SMART's rated endurance is separate from projected days remaining.
        let remaining = used.map(|n| f64::from(100u8.saturating_sub(n)));
        let row = rows.push(Utilization, "life", "Remaining Life", "%", remaining);
        row.is_alert = remaining.is_some_and(|p| p <= 10.);
    }
    let health = d
        .ssd_health
        .as_ref()
        .map(|h| h.health)
        .or_else(|| d.hdd_health.as_ref().map(|h| h.health));
    let row = rows.push(Utilization, "health", "Health", "%", health.map(f64::from));
    row.is_alert = d.tags.contains(&DiagnosticTag::MediaHealth);
    // NVMe counts thousands of 512-byte data units. ATA F2 has no universal
    // unit, so do not invent a read counter from an uncalibrated raw attribute.
    let gb = |v: u128| v as f64 * 512_000. / 1e9;
    let read = nvme
        .map(|s| gb(s.data_units_read))
        .or_else(|| ata.and_then(|s| s.total_host_reads_tb).map(|v| v * 1000.));
    let written = nvme
        .map(|s| gb(s.data_units_written))
        .or_else(|| ata.and_then(|s| s.total_host_writes_tb).map(|v| v * 1000.));
    let hours = nvme
        .and_then(|s| s.power_on_hours)
        .or_else(|| ata.and_then(|s| s.power_on_hours));
    for (key, label, counter) in [
        ("reads", "Total Host Reads", read),
        ("writes", "Total Host Writes", written),
    ] {
        let row = rows.push(Data, key, label, "GB", counter);
        if counter.is_none()
            && let Some(smart) = ata
        {
            row.issue = Some(SensorIssue::AtaCounter {
                statistics_error: smart
                    .device_statistics
                    .as_ref()
                    .and_then(|s| s.error.clone()),
            });
        }
    }
    rows.push(
        Data,
        "hours",
        "Power On Hours",
        "h",
        hours.map(|h| h as f64),
    );
    rows.finish()
}
