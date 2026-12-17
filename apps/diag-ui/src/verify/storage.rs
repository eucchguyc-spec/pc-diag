//! Deterministic UI-only drives. No handles, collectors or storage jobs.
use crate::{
    charts::Charts,
    state::{Job, State},
};
use diag_core::{SurfaceCell, SurfaceMap};
use diag_model::{
    BenchConfig, BenchMetric, BenchMode, BenchProfileResult, BenchProgress, CellGrade,
    DriveBenchmarkReport, DriveMediaKind, DriveStorageReport, DriveVolume, PcieLinkInfo,
    ScanStatus, SystemSnapshot,
};
use std::sync::Arc;

pub(super) fn map(index: u32) -> SurfaceMap {
    let cells = (0..120_000_u64)
        .map(|n| {
            let (grade, max_read_ms) = match n {
                90_000.. => (CellGrade::Unscanned, None),
                22_150 => (CellGrade::Damaged, None),
                38_195 | 89_814 => (CellGrade::Severe, Some(263.42)),
                5_091 | 31_701 | 44_587 | 80_495 | 89_652 => (CellGrade::Poor, Some(63.18)),
                _ if n % 5047 == 0 => (CellGrade::Normal, Some(25.03)),
                _ if n % 397 < 8 => (CellGrade::Good, Some(1.35)),
                _ => (CellGrade::Excellent, Some(0.43)),
            };
            SurfaceCell {
                first_lba: n * 65536,
                last_lba: (n + 1) * 65536 - 1,
                grade,
                max_read_ms,
                reverified: matches!(grade, CellGrade::Severe | CellGrade::Damaged),
            }
        })
        .collect::<Vec<_>>();
    SurfaceMap {
        drive_index: index,
        model: "Example NVMe 4 TB".into(),
        media_kind: DriveMediaKind::Nvme,
        elapsed_ms: 518_242,
        mode: Default::default(),
        status: ScanStatus::Scanning,
        sector_size: Some(512),
        cooling: false,
        map_version: 1,
        cells: cells.into(),
        bytes_total: 120_000 << 25,
        bytes_processed: 90_000 << 25,
        bytes_scanned: 90_000 << 25,
        speed_mbps: 5827.,
        temperature_c: Some(48),
        reverified_false_positives: 3,
        p50_ms: Some(0.35),
        p95_ms: Some(0.79),
    }
}

pub(super) fn fixture(s: &mut State, charts: &mut Charts, index: usize) {
    let mut snapshot = SystemSnapshot::new(std::time::SystemTime::now().into(), 14, None);
    let config = BenchConfig {
        mode: BenchMode::ReadWrite,
        volume_root: Some(r"C:\".into()),
        ..Default::default()
    };
    let profiles = config
        .profiles()
        .into_iter()
        .zip([
            (7192.86, 6540.17),
            (6020.28, 5119.84),
            (3584.91, 2967.16),
            (83.41, 202.07),
        ])
        .map(|(profile, (read, write))| {
            let metric = |mb_per_sec: f64| {
                let iops = mb_per_sec * 1e6 / f64::from(profile.block_bytes());
                let latency_avg_us =
                    f64::from(profile.queue_depth() * profile.threads()) * 1e6 / iops;
                BenchMetric {
                    mb_per_sec,
                    iops,
                    latency_avg_us,
                    latency_p99_us: latency_avg_us * 1.82,
                    bytes_transferred: config.size_bytes(),
                    elapsed_ms: (config.size_bytes() as f64 / mb_per_sec / 1000.) as u64,
                }
            };
            BenchProfileResult {
                profile,
                actual_threads: profile.threads(),
                read: Some(metric(read)),
                write: Some(metric(write)),
            }
        })
        .collect::<Vec<_>>();
    let mut drive = DriveStorageReport {
        model: "Example NVMe 4 TB".into(),
        serial: "QA".into(),
        media_kind: DriveMediaKind::Nvme,
        sector_size: 512,
        capacity_bytes: 120_000 << 25,
        device_path: r"\\.\PhysicalDrive0".into(),
        pcie_link: Some(PcieLinkInfo {
            current_gen: Some(4),
            max_gen: Some(4),
            current_width: Some(4),
            max_width: Some(4),
            ..Default::default()
        }),
        ..Default::default()
    };
    s.job = match index {
        0 | 1 => Some(Job::Scan),
        3 => Some(Job::Benchmark),
        _ => None,
    };
    s.bench_tab = index >= 2;
    s.drive = Some(0);
    s.volumes = Some((
        0,
        vec![DriveVolume {
            root: r"C:\".into(),
            total_bytes: 931 << 30,
            free_bytes: 686 << 30,
        }],
    ));
    s.surface = Some(Arc::new(map(0)));
    s.bench_progress = None;
    if index == 1 {
        charts.set_raw_for_probe();
    }
    if index == 3 {
        s.bench_progress = Some(Box::new(BenchProgress {
            profile: Some(profiles[2].profile),
            progress_pct: 56.34,
            mb_per_sec: 3470.56,
            temperature_c: Some(48),
            start_temp_c: Some(39),
            peak_temp_c: Some(49),
            passes: 5,
            pass: 2,
            completed: profiles[..2].to_vec(),
            ..Default::default()
        }));
    } else if index == 2 {
        drive.last_benchmark = Some(DriveBenchmarkReport {
            config,
            profiles,
            drive_model: drive.model.clone(),
            drive_serial: drive.serial.clone(),
            media_kind: drive.media_kind,
            pcie_link: drive.pcie_link.clone(),
            start_temp_c: Some(39),
            peak_temp_c: Some(52),
            ..Default::default()
        });
    }
    snapshot.storage = Some(vec![drive]);
    s.snapshot = Some(Arc::new(snapshot));
}
