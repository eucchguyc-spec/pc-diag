//! Every hot counter is private to a worker. Only actual mismatches take a
//! global ticket, for the sample cap and the chronological delta calculation.
use super::*;
use crate::cache_ops::{get, put, split_read};
use diag_model::{ErrorReReadClass as Class, RamErrorSample};

#[derive(Default)]
#[repr(align(64))]
pub(super) struct Meter {
    pub bytes: AtomicU64,
    pub flush_ns: AtomicU64,
}
#[repr(align(64))]
pub(super) struct Stats<'a> {
    pub meter: &'a Meter,
    pub mask: u64,
    pub up: u64,
    pub down: u64,
    pub lanes: [u64; 8],
    pub bits: [u64; 64],
    pub cpu_failures: u64,
    pub samples: Vec<(u64, RamErrorSample)>,
    pub errors: u64,
    pub attached: bool,
}

pub(super) fn classify(expected: u64, first: u64, second: u64) -> Class {
    if second == expected {
        Class::TransientOrReadError
    } else if second == first {
        Class::PersistentOrWriteError
    } else {
        Class::UnstableMultipleValues
    }
}

fn l1_check() -> bool {
    // A 32 KiB integer sanity check on the same worker. This does not
    // establish which cache level served any individual operation.
    let mut buf = [0u64; 4096];
    let start = Instant::now();
    let mut seed = 0xA577_229C_11F5_0C91_u64;
    loop {
        let mut a = 0u64;
        for i in 0..buf.len() {
            let value = seed
                .wrapping_add(i as u64)
                .wrapping_mul(0x9E3779B97F4A7C15)
                .rotate_left(23);
            put(&mut buf, i, value);
            a = a.rotate_left(11) ^ value;
        }
        let mut b = 0u64;
        for i in 0..buf.len() {
            b = b.rotate_left(11) ^ get(&buf, i);
        }
        if a != b {
            return false;
        }
        seed = seed.wrapping_add(1);
        if start.elapsed() >= Duration::from_millis(2) {
            return true;
        }
    }
}

impl<'a> Stats<'a> {
    pub fn new(meter: &'a Meter) -> Self {
        Self {
            meter,
            mask: 0,
            up: 0,
            down: 0,
            lanes: [0; 8],
            bits: [0; 64],
            cpu_failures: 0,
            samples: vec![],
            errors: 0,
            attached: false,
        }
    }
    pub fn transfer(&self, n: usize) {
        self.meter.bytes.fetch_add(n as u64, Ordering::Relaxed);
    }
    pub fn flush(&self, path: CachePath, words: &[u64]) {
        if !path.active {
            return;
        }
        let start = Instant::now();
        path.flush_range(words, 0, std::mem::size_of_val(words));
        self.meter
            .flush_ns
            .fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
    pub fn flush_access(&self, path: CachePath, words: &[u64], at: usize) {
        if !path.active {
            return;
        }
        let start = Instant::now();
        path.flush_single_access(words, at, 8);
        self.meter
            .flush_ns
            .fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }

    fn tally(&mut self, expected: u64, actual: u64) {
        let mut diff = expected ^ actual;
        self.errors += 1;
        self.mask |= diff;
        self.up += u64::from((!expected & actual).count_ones());
        self.down += u64::from((expected & !actual).count_ones());
        while diff != 0 {
            let bit = diff.trailing_zeros() as usize;
            self.bits[bit] += 1;
            // Logical bytes in the compared 64-bit word, not DIMM wiring.
            self.lanes[bit / 8] += 1;
            diff &= diff - 1;
        }
    }

    /// No stores to the tested region can occur before this confirmation.
    #[cold]
    pub fn mismatch(
        &mut self,
        run: &Round<'_>,
        words: &[u64],
        within: usize,
        base: u64,
        expected: u64,
        actual: u64,
    ) {
        self.flush_access(run.recheck, words, within);
        let again = if within.is_multiple_of(8) {
            get(words, within / 8)
        } else {
            split_read(words, within)
        };
        self.transfer(8);
        self.record(run, base + within as u64, expected, actual, again);
    }

    #[cold]
    pub fn record(&mut self, run: &Round<'_>, offset: u64, expected: u64, actual: u64, again: u64) {
        let Ok(ticket) = run
            .signals
            .errors
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < run.config.max_error_count).then(|| n + 1)
            })
        else {
            return;
        };
        self.tally(expected, actual);
        let (group, index) = ram::current_cpu();
        let check = (ticket == 0 || (ticket + 1).is_multiple_of(100)).then(l1_check);
        self.cpu_failures += u64::from(check == Some(false));
        if ticket < 100 {
            self.samples.push((
                ticket,
                RamErrorSample {
                    pass: run.pass,
                    pattern_id: run.pattern,
                    byte_offset: offset,
                    expected_hex: format!("0x{expected:016X}"),
                    actual_hex: format!("0x{actual:016X}"),
                    reread_hex: Some(format!("0x{again:016X}")),
                    reread_class: classify(expected, actual, again),
                    logical_processor: index,
                    processor_group: group,
                    l1_self_check_passed: check,
                    ..Default::default()
                },
            ));
        }
    }
}

pub(super) fn merge(report: &mut RamTestReport, stats: Vec<Stats<'_>>) {
    let mut samples = Vec::new();
    let mut mask = u64::from_str_radix(report.bits_in_error_mask_hex.trim_start_matches("0x"), 16)
        .unwrap_or(0);
    for s in stats {
        mask |= s.mask;
        report.total_errors += s.errors;
        report.flip_0_to_1_count += s.up;
        report.flip_1_to_0_count += s.down;
        for (total, value) in report.byte_lane_error_counts.iter_mut().zip(s.lanes) {
            *total += value
        }
        for (total, value) in report.bit_error_counts.iter_mut().zip(s.bits) {
            *total += value
        }
        report.l1_self_check_failures += s.cpu_failures;
        samples.extend(s.samples);
    }
    report.bits_in_error_mask_hex = format!("0x{mask:016X}");
    report.suspected_cpu_or_imc_flag |= report.l1_self_check_failures != 0;
    samples.sort_by_key(|(i, _)| *i);
    for (_, mut sample) in samples {
        sample.offset_delta_from_prev = report
            .error_samples
            .last()
            .map(|s| s.byte_offset.abs_diff(sample.byte_offset));
        report.error_samples.push(sample);
    }
}

#[test]
fn two_polarities_lane_counts_and_all_reread_classes() {
    let meter = Meter::default();
    let mut stats = Stats::new(&meter);
    stats.tally(0, 1 << 5);
    stats.tally(1 << 16, 0);
    let mut r = RamTestReport::default();
    merge(&mut r, vec![stats]);
    assert_eq!(r.bits_in_error_mask_hex, "0x0000000000010020");
    assert_eq!((r.flip_0_to_1_count, r.flip_1_to_0_count), (1, 1));
    assert_eq!(r.byte_lane_error_counts, [1, 0, 1, 0, 0, 0, 0, 0]);
    assert_eq!(r.bit_error_counts[5], 1);
    assert_eq!(r.bit_error_counts[16], 1);
    assert_eq!(classify(1, 2, 1), Class::TransientOrReadError);
    assert_eq!(classify(1, 2, 2), Class::PersistentOrWriteError);
    assert_eq!(classify(1, 2, 3), Class::UnstableMultipleValues);
}
