//! Synthetic tree fixtures and an explicit, offline user-mode recording mode.
use super::sensors;
use crate::state::State;
use diag_core::{CoreSample, CpuMemorySample, SensorInputs, SensorTreeCollector};
use diag_model::{
    DriveMediaKind, DriveStorageReport, GpuAdapterReport, GpuTelemetry, NvmeSmartData,
    PawnioStatus, PcieLinkInfo, VoltageReading,
};

pub(super) fn fixture(state: &mut State, index: usize, recorded: bool) {
    if recorded {
        state.sensors.live = false;
        match diag_core::load_sensor_preview() {
            Ok(report) => {
                state.snapshot = Some(std::sync::Arc::new(diag_model::SystemSnapshot::new(
                    report.sampled_at_utc,
                    14,
                    None,
                )));
                state.monitor.preview(report, "", index == 1, true);
            }
            Err(e) => state.error = Some(format!("Preview: {e}")),
        }
        return;
    }
    let enabled = index < 2;
    sensors::fixture(state, if enabled { 0 } else { 3 });
    let mut kernel = state.sensors.reading().cloned();
    let status = if enabled {
        PawnioStatus::ActiveManaged
    } else {
        PawnioStatus::Disabled
    };
    let cpu = CpuMemorySample {
        name: "Example CPU · 8 cores".into(),
        total_pct: Some(23.6),
        performance_pct: Some(120.4),
        effective_mhz: Some(4334.),
        load_pct: Some(47.),
        used_bytes: Some(16_200_000_000),
        available_bytes: Some(18_159_738_368),
        cores: (0..8)
            .map(|i| CoreSample {
                index: i,
                load_pct: Some(11.4 + 3.5 * f64::from(i)),
                clock_mhz: Some(4100. + 100. * f64::from(i)),
            })
            .collect(),
    };
    if let Some(k) = kernel.as_mut() {
        k.voltages = [("+12V", 12.072), ("+5V", 5.054), ("+3.3V", 3.308)]
            .into_iter()
            .map(|(label, volts)| VoltageReading {
                label: label.into(),
                volts,
            })
            .collect();
    }
    let gpu = GpuAdapterReport {
        name: "Example GPU · 8 GB".into(),
        pcie_link: Some(PcieLinkInfo {
            current_gen: Some(4),
            current_width: Some(8),
            ..Default::default()
        }),
        telemetry: Some(GpuTelemetry {
            core_voltage_v: Some(0.995),
            core_temp_c: Some(62),
            hotspot_temp_c: Some(76),
            memory_junction_temp_c: Some(70),
            power_watts: Some(129.4),
            fan_rpm: Some(1450),
            fan_percent: Some(51),
            graphics_clock_mhz: Some(2670),
            memory_clock_mhz: Some(9001),
            gpu_load_pct: Some(62),
            memory_controller_pct: Some(37),
            vram_used_bytes: Some(3_650_000_000),
            ..Default::default()
        }),
        ..Default::default()
    };
    let disk = DriveStorageReport {
        model: "Example NVMe · 4 TB".into(),
        media_kind: DriveMediaKind::Nvme,
        nvme_smart: Some(NvmeSmartData {
            temperature_c: Some(44),
            temperature_sensor_1_c: Some(44),
            temperature_sensor_2_c: Some(52),
            percentage_used: Some(3),
            data_units_read: 43_500_000,
            data_units_written: 31_050_000,
            power_on_hours: Some(3619),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut report = SensorTreeCollector::default().collect(SensorInputs {
        cpu: &cpu,
        board: "Example mainboard",
        memory_name: "Example DDR4 · 32 GiB",
        dimms: 2,
        gpus: &[gpu],
        disks: &[disk],
        status,
        kernel: kernel.as_ref(),
    });
    for r in report.rows_mut() {
        if let Some(v) = r.value {
            let spread = match r.unit.as_str() {
                "V" => 0.016,
                "RPM" => 120.,
                "°C" => 6.,
                "MHz" => 200.,
                "%" => 4.,
                "W" => 15.,
                _ => 0.,
            };
            r.min = Some(v - spread);
            r.max = Some(v + spread * 1.5);
        }
    }
    state.monitor.preview(
        report,
        if index == 1 { "fan" } else { "" },
        index == 2,
        false,
    );
}
