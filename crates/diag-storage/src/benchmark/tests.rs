use super::*;
use diag_model::{BenchDataPattern, BenchPreset, BenchProfileKind::*};
use std::{collections::BTreeMap, path::PathBuf};

const SMALL: u64 = 16 << 20;

fn disposable(name: &str) -> PathBuf {
    // The exclusive CREATE_NEW in Target::create also guards against collisions.
    std::env::temp_dir().join(format!(".pc-diag-bench-{}-{name}.tmp", std::process::id()))
}

fn random_pass() -> Pass {
    Pass {
        profile: Rnd4KQ32T16,
        writing: true,
        bytes: SMALL,
        pattern: BenchDataPattern::RandomIncompressible,
        seed: 19,
        threads: thread::available_parallelism().map_or(1, |n| n.get().min(16) as u32),
        cancel_on_full_queue: false,
    }
}

#[test]
fn xorshift_is_nonzero_uniform_and_workers_cover_independent_aligned_ranges() {
    let mut random = Random::new(0, 0);
    let mut data = vec![0; 4 << 20];
    random.fill(&mut data);
    let mut histogram = [0usize; 256];
    for byte in data {
        histogram[usize::from(byte)] += 1;
    }
    assert!(histogram.iter().all(|n| (15500..=17300).contains(n)));
    let mut pass = random_pass();
    pass.threads = 7;
    let mut seen = 0;
    let mut starts = std::collections::HashSet::new();
    for worker in 0..pass.threads {
        let offsets = pass.offsets(worker).collect::<Vec<_>>();
        assert!(starts.insert(offsets[0]));
        assert!(
            offsets
                .iter()
                .all(|offset| offset.is_multiple_of(4096) && *offset < SMALL)
        );
        assert!(offsets.iter().any(|offset| *offset < SMALL / 10));
        assert!(offsets.iter().any(|offset| *offset > SMALL * 9 / 10));
        seen += offsets.len();
    }
    assert_eq!(seen as u64 * 4096, SMALL);
}

#[test]
fn read_only_target_never_creates_a_file_and_checks_capacity() {
    let cancel = AtomicBool::new(false);
    let path = disposable("ro");
    let config = BenchConfig {
        drive_index: u32::MAX,
        mode: BenchMode::ReadOnlyRaw,
        volume_root: Some(path.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let mut drive = DriveStorageReport {
        device_index: u32::MAX,
        capacity_bytes: config.size_bytes(),
        sector_size: 4096,
        ..Default::default()
    };
    assert!(matches!(
        open_target(&config, &drive, &cancel),
        Ok(Target::Raw(u32::MAX))
    ));
    assert!(!path.exists());
    drive.capacity_bytes -= 1;
    assert!(open_target(&config, &drive, &cancel).is_err());
    drive.capacity_bytes += 1;
    drive.sector_size = 8192;
    assert!(open_target(&config, &drive, &cancel).is_err());
    drive.sector_size = 512;
    drive.device_index -= 1;
    assert!(open_target(&config, &drive, &cancel).is_err());
}

#[test]
fn iocp_three_real_passes_keep_fastest_complete_metric_and_delete_file() {
    let path = disposable("passes");
    let target = Target::create(&path).unwrap();
    assert!(path.is_file());
    assert!(Target::create(&path).is_err());
    let config = BenchConfig {
        test_size_mib: 16,
        passes: 3,
        mode: BenchMode::ReadWrite,
        ..Default::default()
    };
    let mut rates = BTreeMap::new();
    let mut pct = 0.;
    let mut sensor = 30;
    let mut inspected = false;
    let report = run_on(
        config,
        &DriveStorageReport::default(),
        target,
        &AtomicBool::new(false),
        |p| {
            assert!(p.progress_pct >= pct && p.progress_pct <= 100.);
            pct = p.progress_pct;
            if let Some(kind) = p.profile {
                if !inspected {
                    // Confirm actual nonzero source bytes exist in every MiB
                    // before the first timed read, not merely at file end.
                    let bytes = std::fs::read(&path).unwrap();
                    assert_eq!(bytes.len() as u64, SMALL);
                    assert!(
                        bytes
                            .chunks(1 << 20)
                            .all(|chunk| chunk.iter().any(|&b| b != 0))
                    );
                    inspected = true;
                }
                rates.insert((kind, p.writing, p.pass), p.mb_per_sec);
            } else {
                assert!(p.writing && p.pass == 0);
            }
        },
        || {
            let sample = sensor;
            sensor = 39;
            Some(sample)
        },
    )
    .unwrap();
    assert!(inspected);
    assert_eq!(report.start_temp_c, Some(30));
    assert_eq!(report.peak_temp_c, Some(39));
    assert_eq!(pct, 100.);
    assert_eq!(rates.len(), 4 * 2 * 3);
    assert_eq!(report.profiles.len(), 4);
    for (kind, row) in BenchPreset::DefaultCdm8
        .profiles()
        .iter()
        .zip(report.profiles)
    {
        assert_eq!(row.profile, *kind);
        assert_eq!(
            row.actual_threads,
            kind.threads().min(random_pass().threads)
        );
        for (writing, metric) in [(false, row.read.unwrap()), (true, row.write.unwrap())] {
            assert_eq!(metric.bytes_transferred, SMALL);
            assert!(metric.iops > 0. && metric.latency_avg_us > 0. && metric.latency_p99_us > 0.);
            assert!(
                (metric.mb_per_sec - metric.iops * f64::from(kind.block_bytes()) / 1e6).abs()
                    < 1e-6
            );
            let peak = (1..=3)
                .map(|p| rates[&(*kind, writing, p)])
                .reduce(f64::max)
                .unwrap();
            assert_eq!(metric.mb_per_sec, peak);
        }
    }
    assert!(!path.exists());
}

#[test]
fn parallel_initialization_failure_joins_and_propagates_without_starting_io() {
    let cancel = AtomicBool::new(false);
    // Worker setup rejects raw writes before opening any device. Even a failed
    // startup must release all other threads waiting on the common start gate.
    let error = pass::measure(&Target::Raw(u32::MAX), random_pass(), &cancel, |_, _, _| {
        panic!("Unexpected I/O")
    })
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!cancel.load(Ordering::Acquire));
}

#[test]
fn thermal_hysteresis_timeout_and_cancellation_before_prefill() {
    let limit = 70;
    assert!(!cooled(Some(66), limit, Duration::from_secs(29)));
    assert!(cooled(Some(65), limit, Duration::from_secs(2)));
    assert!(!cooled(None, limit, Duration::from_secs(29)));
    assert!(cooled(Some(80), limit, Duration::from_secs(30)));
    let cancel = AtomicBool::new(false);
    let path = disposable("hot");
    let config = BenchConfig {
        test_size_mib: 16,
        mode: BenchMode::ReadWrite,
        temp_limit_c: Some(limit),
        ..Default::default()
    };
    let error = run_on(
        config,
        &DriveStorageReport::default(),
        Target::create(&path).unwrap(),
        &cancel,
        |p| {
            assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
            if p.cooling {
                assert_eq!(p.thermal_paused_count, 1);
                assert_eq!(p.peak_temp_c, Some(70));
                cancel.store(true, Ordering::Release);
            }
        },
        || Some(70),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(!path.exists());
}

#[test]
fn cancellation_with_full_queues_drains_and_joins_before_file_cleanup() {
    let path = disposable("cancel");
    let target = Target::create(&path).unwrap();
    let mut plan = random_pass();
    let cancel = AtomicBool::new(false);
    plan.cancel_on_full_queue = true;
    let error = pass::measure(&target, plan, &cancel, |_, _, _| Ok(())).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(cancel.load(Ordering::Acquire));
    let mut slots = iocp::Slots::new(32, 4096, 1, None).unwrap();
    {
        let mut queue = iocp::Queue::new(&target, true, &mut slots).unwrap();
        assert!(queue.receive().unwrap().is_none());
        for index in 0..32 {
            queue.submit(index, index as u64 * 4096).unwrap();
        }
        assert_eq!(queue.pending(), 32);
        assert!(queue.submit(0, 0).is_err());
    }
    assert!(slots.drained());
    drop(target);
    assert!(!path.exists());
}

#[test]
fn best_pass_keeps_whole_metric_and_prefers_lower_latency_on_tie() {
    let mut best = None;
    for (rate, latency, ms) in [(10., 5., 10), (8., 1., 12), (10., 3., 9), (9., 2., 11)] {
        retain_peak(
            &mut best,
            BenchMetric {
                mb_per_sec: rate,
                latency_avg_us: latency,
                elapsed_ms: ms,
                ..Default::default()
            },
        );
    }
    assert_eq!(best.unwrap().elapsed_ms, 9);
}

#[test]
fn realworld_single_row_read_only_schedule_has_no_writes_or_prefill() {
    // Stand-in for an already populated disk. No physical device is opened.
    let path = disposable("single");
    let target = Target::create(&path).unwrap();
    let cancel = AtomicBool::new(false);
    let fill = Pass {
        profile: Seq1MQ8T1,
        writing: true,
        pattern: BenchDataPattern::ZeroFill,
        bytes: SMALL,
        seed: 0,
        threads: 1,
        cancel_on_full_queue: false,
    };
    pass::measure(&target, fill, &cancel, |_, _, _| Ok(())).unwrap();
    let data = std::fs::read(&path).unwrap();
    assert_eq!(data.len() as u64, SMALL);
    assert!(data.iter().all(|b| *b == 0));

    let config = BenchConfig {
        test_size_mib: 16,
        passes: 1,
        mode: BenchMode::ReadOnlyRaw,
        preset: BenchPreset::RealWorld,
        single_profile: Some(Seq1MQ1T1),
        ..Default::default()
    };
    let report = run_on(
        config,
        &DriveStorageReport::default(),
        target,
        &cancel,
        |p| {
            assert!(p.profile == Some(Seq1MQ1T1) && !p.writing && p.pass == 1);
        },
        || None,
    )
    .unwrap();
    assert_eq!(report.profiles.len(), 1);
    assert!(report.profiles[0].write.is_none());
    assert_eq!(
        report.profiles[0].read.as_ref().unwrap().bytes_transferred,
        SMALL
    );
    assert!(!path.exists());
}
