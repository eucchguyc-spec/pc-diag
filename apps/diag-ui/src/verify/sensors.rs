//! In-memory render fixtures only. No service, device, or collection calls.
use crate::state::State;
use diag_model::{
    BaseboardInfo, BiosInfo, DisplayOutputReport, DriveStorageReport, EventsReport, FanReading,
    GpuAdapterReport, GpuAndDisplayReport, KernelSensorSnapshot, MemoryTopologyReport,
    PawnioStatus, PlatformReport, SystemSnapshot, TempReading,
};
use std::sync::Arc;

pub(super) fn fixture(s: &mut State, index: usize) {
    let mut snap = SystemSnapshot::new(
        std::time::SystemTime::now().into(),
        14,
        Some(EventsReport::default()),
    );
    snap.platform = Some(PlatformReport {
        baseboard: Some(BaseboardInfo {
            manufacturer: "pc-diag".into(),
            product: "Example mainboard".into(),
            version: "1.0".into(),
        }),
        bios: Some(BiosInfo {
            vendor: "Example UEFI".into(),
            version: "F.16".into(),
            release_date: "2026-01-01".into(),
        }),
        memory: MemoryTopologyReport {
            total_slots: 4,
            populated_slots: 2,
            total_capacity_bytes: 32 << 30,
            ..Default::default()
        },
        ..Default::default()
    });
    snap.storage = Some(vec![DriveStorageReport {
        model: "Example NVMe 4 TB".into(),
        capacity_bytes: 4_000_000_000_000,
        media_kind: diag_model::DriveMediaKind::Nvme,
        ..Default::default()
    }]);
    snap.gpu = Some(GpuAndDisplayReport {
        adapters: vec![GpuAdapterReport {
            name: "Example GPU".into(),
            ..Default::default()
        }],
        displays: vec![DisplayOutputReport {
            monitor_name: Some("Example display".into()),
            is_primary: true,
            width: 2560,
            height: 1440,
            current_refresh_hz: 144.,
            ..Default::default()
        }],
        ..Default::default()
    });
    let status = match index {
        0 | 2 => PawnioStatus::ActiveManaged,
        1 => PawnioStatus::ActiveAttached,
        _ => PawnioStatus::Disabled,
    };
    s.sensors.transition(status.clone(), &mut s.snapshot);
    s.sensors.advisory.detected_anti_cheats = if index == 2 {
        vec!["vgk".into(), "vgc".into()]
    } else {
        vec![]
    };
    if status.is_active() {
        let temp = |label: &str, celsius| TempReading {
            label: label.into(),
            celsius,
        };
        let sample = KernelSensorSnapshot {
            sampled_at_utc: snap.captured_at_utc,
            status,
            cpu_vendor: "Intel".into(),
            cpu_package_temp_c: Some(51.),
            cpu_max_core_temp_c: Some(53.),
            cpu_package_power_w: Some(38.6),
            cpu_vcore_v: Some(1.143),
            cpu_core_temps: [48., 51., 50., 53., 46., 48., 47., 48.]
                .into_iter()
                .enumerate()
                .map(|(i, t)| temp(&format!("Core #{i}"), t))
                .collect(),
            superio_chip: Some("Nuvoton NCT6798D".into()),
            board_temps: vec![
                temp("Motherboard", 38.),
                temp("VRM MOS", 47.),
                temp("Chipset", 45.),
            ],
            dimm_temps: vec![temp("DIMM #1", 40.5), temp("DIMM #2", 41.3)],
            fans: [
                ("CPU_FAN", 1250),
                ("AIO_PUMP", 1780),
                ("SYS_FAN1", 980),
                ("SYS_FAN2", 1050),
                ("SYS_FAN3", 783),
            ]
            .into_iter()
            .map(|(label, rpm)| FanReading {
                label: label.into(),
                rpm,
            })
            .collect(),
            ..Default::default()
        };
        s.sensors.accept(Box::new(sample));
    }
    s.snapshot = Some(Arc::new(snap));
}
