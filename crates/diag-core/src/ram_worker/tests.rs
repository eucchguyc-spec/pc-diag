use super::*;
use crate::{AppConfig, PortablePaths};
use diag_model::{ErrorReReadClass, RamSuitePreset};

fn controller() -> DiagController {
    DiagController::new(AppConfig::default(), PortablePaths::current().unwrap())
}

#[test]
fn safe_budget_and_hybrid_selection_include_more_than_64_cpus() {
    let mut m = MemoryStatus {
        available_mib: 32768,
        commit_mib: 8192,
        commit_limit_mib: 65536,
    };
    assert_eq!(safe_mib(None, m), 26214);
    assert_eq!(safe_mib(Some(16), m), 16);
    m.available_mib = 3000;
    assert_eq!(safe_mib(None, m), 952);
    m.available_mib = 2000;
    assert_eq!(safe_mib(None, m), 0);
    m.available_mib = 32768;
    m.commit_limit_mib = m.commit_mib + 1050;
    assert_eq!(safe_mib(None, m), 26);
    let cpus: Vec<_> = (0..132)
        .map(|i| Cpu {
            group: i / 64,
            index: (i % 64) as u8,
            efficiency: if i % 2 == 0 { 1 } else { 0 },
            numa_node: Some(u32::from(i / 64)),
        })
        .collect();
    let (all, _, _) = select_cpus(cpus.clone(), Schedule::AllCores, 2048).unwrap();
    assert!(all.len() > 64 && all.len() < 132 && all.iter().any(|c| c.group == 1));
    let (perf, _, _) = select_cpus(cpus.clone(), Schedule::PCoresOnly, 2048).unwrap();
    assert!(perf.len() > 16 && perf.iter().all(|p| p.efficiency == 1));
    let (custom, _, _) = select_cpus(cpus, Schedule::CustomCount(123), 2048).unwrap();
    assert_eq!(custom.len(), 123);
    let (_, fallback, _) = select_cpus(perf, Schedule::PCoresOnly, 2048).unwrap();
    assert_eq!(fallback, Schedule::AllCores);
    for n in 1..50 {
        let parts = allotment(129, n, true);
        assert_eq!(parts.iter().sum::<u64>(), 129);
        assert!(parts.iter().all(|v| *v > 0));
    }
}

#[test]
fn all_fifteen_patterns_on_16_mib_in_each_cache_mode() {
    let mut cpus = ram::cpus().unwrap();
    cpus.truncate(2);
    assert!(!cpus.is_empty());
    let size = 16 / cpus.len() as u64;
    let mut arenas = Vec::new();
    for (n, cpu) in cpus.iter().enumerate() {
        let mut block = Chunk::allocate(size, false, None).unwrap();
        assert_eq!(block.words().as_ptr().addr() % 4096, 0);
        assert_eq!(std::mem::size_of_val(block.words()) as u64, size * MIB);
        arenas.push(Arena {
            cpu: *cpu,
            first: n as u64 * size * MIB,
            chunks: vec![block],
        });
    }
    let controller = controller();
    for mode in [Cache::Auto, Cache::FlushAll, Cache::Off] {
        let config = RamTestConfig {
            requested_mib: Some(16),
            passes: 1,
            bit_fade_wait_secs: 0,
            cache_bypass_mode: mode,
            suite: RamSuitePreset::Extended,
            enable_row_hammer: true,
            ..Default::default()
        };
        let signals = Signals::default();
        signals.allocated_mib.store(16, Ordering::Release);
        let mut session = Session {
            controller: &controller,
            cancel: &AtomicBool::new(false),
            signals: &signals,
            health: &Mutex::default(),
            order: config.patterns(),
            pass: 1,
            index: 0,
            started: Instant::now(),
            last_tick: None,
            report: RamTestReport {
                config,
                allocated_mib: 16,
                ..Default::default()
            },
            emit: &mut |_| {},
        };
        assert_eq!(session.order.len(), 15);
        for i in 0..15 {
            session.index = i;
            session.execute(&mut arenas);
            assert!(
                !session.stopped(),
                "{mode:?} {:?} {:?}",
                session.order[i],
                session.report.watchdog_events
            );
            assert_eq!(
                session.report.total_errors, 0,
                "{mode:?} {:?}",
                session.order[i]
            );
            let stat = &session.report.per_pattern_stats[i];
            assert!(stat.bytes_processed > 0 && stat.bandwidth_gbps.is_finite());
            if stat.pattern_id == RamPatternId::CacheCoherencyContention {
                assert_eq!(stat.note, "Kept Cached (By Design)");
                assert_eq!(stat.flush_secs, 0.);
            }
        }
        assert_eq!(session.report.patterns_completed, 15);
        assert_eq!(session.report.passes_completed, 1);
    }
}

#[test]
fn live_mismatch_reads_unchanged_words_and_enforces_the_sample_and_error_caps() {
    let mut buffer = Chunk::allocate(1, false, None).unwrap();
    let a = buffer.words();
    let cfg = RamTestConfig {
        max_error_count: 102,
        ..Default::default()
    };
    let signals = Signals::default();
    let cancel = AtomicBool::new(false);
    let run = Round::new(
        &cfg,
        &cancel,
        &signals,
        1,
        RamPatternId::WalkingOnesZeros,
        1,
    );
    let meter = Meter::default();
    let mut s = Stats::new(&meter);
    a[0] = 1 << 5;
    s.mismatch(&run, a, 0, 0, 0, a[0]);
    s.mismatch(&run, a, 8, 0, 1 << 16, a[1]);
    assert_eq!(a[0], 1 << 5);
    assert!(s.samples[0].1.l1_self_check_passed == Some(true));
    assert_eq!(
        s.samples[0].1.reread_class,
        ErrorReReadClass::PersistentOrWriteError
    );
    let mut report = RamTestReport::default();
    stats::merge(&mut report, vec![s]);
    assert_eq!(report.bits_in_error_mask_hex, "0x0000000000010020");
    assert_eq!(report.error_samples[1].offset_delta_from_prev, Some(8));
    let mut more = Stats::new(&meter);
    for offset in 2..135 {
        more.record(&run, offset * 8, 0, 1, 0);
    }
    stats::merge(&mut report, vec![more]);
    assert!(run.stopped());
    assert_eq!(report.total_errors, 102);
    assert_eq!(report.error_samples.len(), 100);
    assert_eq!(report.error_samples[99].l1_self_check_passed, Some(true));
    assert_eq!(report.error_samples[98].l1_self_check_passed, None);
}

#[test]
fn checkpoint_failure_preserves_original_error_report() {
    let ctrl = controller();
    let name = format!("ram-occupied-{}.json", std::process::id());
    let path = ctrl.paths.base().join(&name);
    std::fs::create_dir(&path).unwrap();
    let mut report = RamTestReport {
        config: RamTestConfig {
            checkpoint_path: Some(name.into()),
            ..Default::default()
        },
        total_errors: 1,
        result: ResultKind::Fail,
        ..Default::default()
    };
    save_progress(&ctrl, &mut report, false);
    save_progress(&ctrl, &mut report, true);
    assert_eq!(report.warnings, ["RAM:CheckpointWriteFailed"]);
    assert_eq!(report.total_errors, 1);
    assert_eq!(report.result, ResultKind::Fail);
    std::fs::remove_dir(path).unwrap();
}

#[test]
fn sleeping_and_incomplete_barriers_can_be_cancelled() {
    let config = RamTestConfig::default();
    let cancel = AtomicBool::new(false);
    let signals = Signals::default();
    let round = Round::new(&config, &cancel, &signals, 1, RamPatternId::BitFade, 3);
    thread::scope(|s| {
        let a = s.spawn(|| round.sync());
        let b = s.spawn(|| round.rest());
        thread::sleep(Duration::from_millis(15));
        cancel.store(true, Ordering::Release);
        assert!(!a.join().unwrap());
        assert!(!b.join().unwrap());
    });
}

#[test]
fn checkpoint_advances_atomically_without_error_samples() {
    let ctrl = controller();
    let relative =
        std::path::PathBuf::from(format!("ram-test-checkpoint-{}.json", std::process::id()));
    let path = ctrl.paths.base().join(&relative);
    let mut report = RamTestReport {
        result: ResultKind::Running,
        patterns_completed: 1,
        error_samples: vec![Default::default()],
        config: RamTestConfig {
            checkpoint_path: Some(relative),
            ..Default::default()
        },
        ..Default::default()
    };
    report.latest_temperatures.insert("DIMM".into(), 54.);
    checkpoint(&ctrl, &report).unwrap();
    let read =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(read()["last_completed_pattern"], "AddressInAddress");
    assert_eq!(read()["complete"], false);
    report.patterns_completed = 2;
    report.result = ResultKind::Cancelled;
    checkpoint(&ctrl, &report).unwrap();
    let data = read();
    assert!(data.get("error_samples").is_none());
    assert_eq!(data["last_completed_pattern"], "WalkingOnesZeros");
    assert_eq!(data["complete"], true);
    assert_eq!(data["latest_temperatures"]["DIMM"], 54.);
    std::fs::remove_file(path).unwrap();
}
