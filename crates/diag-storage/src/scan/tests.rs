use super::*;
use diag_model::DriveMediaKind;
use std::cell::Cell as Clock;
use std::collections::VecDeque;
use std::rc::Rc;

#[derive(Default)]
struct Fake {
    clock: Rc<Clock<Duration>>,
    temperatures: VecDeque<i32>,
    results: VecDeque<ReadStatus>,
    calls: Vec<(u64, usize)>,
    spans: Vec<(u64, bool)>,
    latency_ms: u64,
}

impl Device for Fake {
    fn now(&self) -> Duration {
        self.clock.get()
    }
    fn temperature(&mut self) -> Option<i32> {
        self.temperatures.pop_front()
    }
    fn wait(&mut self, delay: Duration) {
        self.clock.set(self.now() + delay);
    }
    fn span(&mut self, pos: u64, end: u64, _: &mut Vec<String>) -> (u64, bool) {
        self.spans
            .iter()
            .find(|(stop, _)| *stop > pos)
            .map_or((end, true), |&(stop, used)| (end.min(stop), used))
    }
    fn read(&mut self, offset: u64, size: usize) -> io::Result<ReadStatus> {
        self.calls.push((offset, size));
        let status = self.results.pop_front().unwrap_or(ReadStatus::Ok);
        let ms = if status == ReadStatus::TimedOut {
            3000
        } else {
            self.latency_ms.max(1)
        };
        self.wait(Duration::from_millis(ms));
        Ok(status)
    }
}

fn state(cells: usize) -> Checkpoint {
    Checkpoint {
        bytes_total: (cells * MIB) as u64,
        bytes_per_cell: MIB as u64,
        media_kind: DriveMediaKind::Nvme,
        cells: vec![CellGrade::Unscanned; cells],
        ..Default::default()
    }
}

#[test]
fn pause_of_five_seconds_does_not_enter_the_read_clock() {
    let mut io = Fake::default();
    let mut state = state(1);
    let clock = Rc::clone(&io.clock);
    let mut pause = true;
    execute(&mut io, 70, &mut state, &mut |_, _| {
        if pause {
            clock.set(clock.get() + Duration::from_secs(5));
            pause = false;
        }
        Ok(true)
    })
    .unwrap();
    assert_eq!(state.cells, [CellGrade::Excellent]);
    assert_eq!(state.samples, [1.0]);
    assert_eq!(state.elapsed_ms, 5001);
    assert_eq!(state.read_failures, 0);
}

#[test]
fn timeout_then_two_64k_reads_per_chunk_is_a_false_positive() {
    let mut io = Fake {
        results: [ReadStatus::TimedOut].into(),
        ..Default::default()
    };
    let mut state = state(1);
    execute(&mut io, 70, &mut state, &mut |snapshot, _| {
        if snapshot.status == ScanStatus::Verifying {
            assert_eq!(snapshot.read_failures, 0);
            assert_eq!(snapshot.cells, [CellGrade::Suspect]);
        }
        Ok(true)
    })
    .unwrap();
    assert_eq!(io.calls.len(), 1 + 2 * MIB / VERIFY_BLOCK);
    for (index, &(offset, length)) in io.calls[1..].iter().enumerate() {
        assert_eq!(length, VERIFY_BLOCK);
        assert_eq!(offset, (index / 2 * VERIFY_BLOCK) as u64);
    }
    assert_eq!(state.read_failures, 0);
    assert_eq!(state.bytes_scanned, MIB as u64);
    assert_eq!(state.reverified_false_positives, 1);
    assert_eq!(state.samples_seen, 0);
    assert_eq!(state.cells, [CellGrade::Excellent]);
}

#[test]
fn interrupted_retry_survives_checkpoint_and_matches_uninterrupted_results() -> io::Result<()> {
    let path = std::env::current_exe()?.with_file_name(format!("retry-{}.bin", std::process::id()));
    let mut original = state(3);
    original.serial = "TEST_42".into();
    original.columns = 240;
    original.sector_size = Some(512);
    original.mode = diag_model::ScanMode::AllocatedOnly;
    let mut uninterrupted = original.clone();
    let make_device = || Fake {
        results: [ReadStatus::Ok, ReadStatus::TimedOut].into(),
        spans: vec![
            (MIB as u64, true),
            (2 * MIB as u64, false),
            (3 * MIB as u64, true),
        ],
        ..Default::default()
    };
    execute(&mut make_device(), 70, &mut uninterrupted, &mut |_, _| {
        Ok(true)
    })?;
    execute(&mut make_device(), 70, &mut original, &mut |s, _| {
        Ok(s.status != ScanStatus::Verifying)
    })?;
    crate::checkpoint::save(&path, &original)?;
    let mut restored = crate::checkpoint::load(&path)?;
    assert_eq!(
        restored.cells,
        [
            CellGrade::Excellent,
            CellGrade::SkippedUnallocated,
            CellGrade::Suspect
        ]
    );
    let mut verification = make_device();
    verification.results.clear();
    execute(&mut verification, 70, &mut restored, &mut |_, _| Ok(true))?;
    crate::checkpoint::save(&path, &restored)?;
    let saved = crate::checkpoint::load(&path)?;
    std::fs::remove_file(path.with_extension("bin.timings"))?;
    let legacy = crate::checkpoint::load(&path)?;
    assert!(legacy.sector_size.is_none() && legacy.max_read_ms.is_empty());
    assert_eq!(legacy.cells, saved.cells);
    std::fs::remove_file(path)?;
    assert_eq!(saved, uninterrupted);
    assert_eq!(saved.reverified_false_positives, 1);
    assert_eq!(saved.bytes_scanned, 2 * MIB as u64);
    assert!(
        verification
            .calls
            .iter()
            .all(|(offset, len)| *offset >= 2 * MIB as u64 && *len == VERIFY_BLOCK)
    );
    Ok(())
}

#[test]
fn resume_from_suspect_phase_counts_only_confirmed_damage() {
    let mut io = Fake {
        results: [ReadStatus::Failed, ReadStatus::Failed].into(),
        ..Default::default()
    };
    let mut state = state(1);
    execute(&mut io, 70, &mut state, &mut |s, _| {
        Ok(s.status != ScanStatus::Verifying)
    })
    .unwrap();
    assert_eq!(state.status, ScanStatus::Interrupted);
    assert_eq!(state.read_failures, 0);
    assert_eq!(io.calls.len(), 1);
    execute(&mut io, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
    assert_eq!(io.calls.iter().filter(|(_, len)| *len == MIB).count(), 1);
    assert_eq!(state.cells, [CellGrade::Damaged]);
    assert_eq!(state.status, ScanStatus::Complete);
    assert_eq!(state.read_failures, 1);
}

#[test]
fn persistent_severe_latency_without_read_error_never_counts_as_damage() {
    let mut io = Fake {
        latency_ms: 160,
        ..Default::default()
    };
    let mut state = state(1);
    execute(&mut io, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
    assert_eq!(state.cells, [CellGrade::Severe]);
    assert_eq!(state.read_failures, 0);
    assert_eq!(state.reverified_false_positives, 0);
    assert_eq!(state.samples_seen, 1);
}

#[test]
fn mixed_allocated_cells_skip_holes_and_exclude_skipped_bytes() {
    let mib = MIB as u64;
    let mut io = Fake {
        spans: vec![(mib + 512, false), (2 * mib, true)],
        ..Default::default()
    };
    let mut state = state(2);
    state.mode = diag_model::ScanMode::AllocatedOnly;
    execute(&mut io, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
    assert_eq!(
        state.cells,
        [CellGrade::SkippedUnallocated, CellGrade::Excellent]
    );
    assert_eq!(state.bytes_processed, 2 * mib);
    assert_eq!(state.bytes_scanned, mib - 512);
    assert_eq!(io.calls, [(mib + 512, MIB - 512)]);
    assert_eq!(state.samples_seen, 0);
    assert!(state.warnings.iter().any(|s| s == "NoFullMiBSamples"));
}

#[test]
fn thermal_waits_for_hysteresis_and_excludes_cooling_time() {
    let mut io = Fake {
        temperatures: [75, 66, 65].into(),
        ..Default::default()
    };
    let mut state = state(1);
    execute(&mut io, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
    assert_eq!(state.peak_temp_c, Some(75));
    assert_eq!(state.thermal_events, 1);
    assert_eq!(state.elapsed_ms, 10_001);
    assert_eq!(state.samples, [1.0]);
}

#[test]
fn cooling_is_bounded_even_if_sensor_disappears() {
    let mut io = Fake {
        temperatures: [80].into(),
        ..Default::default()
    };
    let mut state = state(1);
    execute(&mut io, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
    assert_eq!(state.elapsed_ms, 30_001);
    assert_eq!(state.cells, [CellGrade::Excellent]);
    assert_eq!(state.warnings, ["TemperatureUnavailable"]);
}

#[test]
fn large_cells_keep_a_bounded_reservoir_and_grade_individual_reads() {
    let mut io = Fake::default();
    let mut state = state(1);
    state.bytes_per_cell = (SAMPLE_CAPACITY as u64 + 1) * MIB as u64;
    state.bytes_total = state.bytes_per_cell;
    execute(&mut io, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
    assert_eq!(state.cells, [CellGrade::Excellent]);
    assert_eq!(state.samples_seen, SAMPLE_CAPACITY as u64 + 1);
    assert_eq!(state.samples.len(), SAMPLE_CAPACITY);
    assert_eq!(state.warnings, ["TemperatureUnavailable"]);
}

#[test]
fn interrupted_cell_does_not_commit_partial_samples() {
    let mut io = Fake {
        latency_ms: 1000,
        ..Default::default()
    };
    let mut state = state(1);
    state.bytes_per_cell *= 2;
    state.bytes_total *= 2;
    execute(&mut io, 70, &mut state, &mut |s, _| Ok(s.elapsed_ms == 0)).unwrap();
    assert_eq!(state.status, ScanStatus::Interrupted);
    assert_eq!(state.bytes_processed, 0);
    assert_eq!(state.samples_seen, 0);
    assert_eq!(io.calls.len(), 1);
    io.latency_ms = 1;
    execute(&mut io, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
    assert_eq!(state.samples, [1.0, 1.0]);
    assert_eq!(state.samples_seen, 2);
}

#[test]
fn severe_latency_and_a_single_transient_retry_are_not_media_damage() {
    let mut io = Fake {
        latency_ms: 160,
        results: [ReadStatus::Ok, ReadStatus::Failed].into(),
        ..Default::default()
    };
    let mut s = state(1);
    execute(&mut io, 70, &mut s, &mut |_, _| Ok(true)).unwrap();
    assert_eq!(s.read_failures, 0);
    assert_eq!(s.cells, [CellGrade::Severe]);
    assert_eq!(s.reverified_false_positives, 0);
}

#[test]
fn repeated_errors_must_overlap_the_original_read_or_each_other() {
    let mut s = state(1);
    s.bytes_per_cell *= 2;
    s.bytes_total *= 2;
    let mut io = Fake {
        results: [ReadStatus::Failed].into(),
        ..Default::default()
    };
    execute(&mut io, 70, &mut s, &mut |s, _| {
        Ok(s.status != ScanStatus::Verifying)
    })
    .unwrap();
    let mut twice = s.clone();
    for (scan, repeat) in [(&mut s, false), (&mut twice, true)] {
        io.results = vec![ReadStatus::Ok; 2 * MIB / VERIFY_BLOCK].into();
        io.results.push_back(ReadStatus::Failed);
        if repeat {
            io.results.push_back(ReadStatus::Failed);
        }
        execute(&mut io, 70, scan, &mut |_, _| Ok(true)).unwrap();
        assert_eq!(scan.read_failures, u32::from(repeat));
        assert_eq!(scan.cells[0] == CellGrade::Damaged, repeat);
        assert!(scan.retries.is_empty());
    }
}

#[test]
fn changed_allocated_ranges_cannot_clear_a_pending_failure() {
    for shifted in [false, true] {
        let mut s = state(1);
        s.mode = diag_model::ScanMode::AllocatedOnly;
        let mut io = Fake {
            results: [ReadStatus::TimedOut].into(),
            spans: vec![(524288, true), (1048576, false)],
            ..Default::default()
        };
        execute(&mut io, 70, &mut s, &mut |s, _| {
            Ok(s.status != ScanStatus::Verifying)
        })
        .unwrap();
        let pending = s.retries.clone();
        io.spans = vec![(524288, false), (1048576, shifted)];
        execute(&mut io, 70, &mut s, &mut |_, _| Ok(true)).unwrap();
        assert_eq!(s.status, ScanStatus::Interrupted);
        assert_eq!(s.cells, [CellGrade::Suspect]);
        assert_eq!(s.reverified_false_positives, 0);
        assert_eq!(s.retries, pending);
        assert!(
            s.warnings
                .iter()
                .any(|w| w == "VerificationCoverageChanged")
        );
        io.spans = vec![(524288, true), (1048576, false)];
        execute(&mut io, 70, &mut s, &mut |_, _| Ok(true)).unwrap();
        assert_eq!(s.status, ScanStatus::Complete);
        assert_eq!(s.reverified_false_positives, 1);
    }
}
