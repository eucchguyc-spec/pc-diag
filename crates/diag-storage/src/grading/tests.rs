use super::*;
use CellGrade::*;
use DriveMediaKind::*;

#[test]
fn healthy_absolute_times_cannot_be_downgraded_by_a_fast_baseline() {
    assert_eq!(grade(Nvme, 0.69, Some(0.35)), Good);
    assert_eq!(grade(Nvme, 0.69, Some(0.05)), Good);
    for (kind, limit) in [(Nvme, 5.), (SataSsd, 10.), (Hdd, 30.)] {
        assert_eq!(thresholds(kind)[0], limit);
        for median in [0.000_001, 0.05, 0.35, 3.] {
            assert!(grade(kind, limit - 0.001, Some(median)) <= Good);
        }
        assert_eq!(grade(kind, limit, Some(0.001)), Normal);
    }
}

#[test]
fn trim_then_data_recovers_without_false_slow_cells() {
    for kind in [Nvme, SataSsd] {
        let mut baseline = SlidingBaseline::default();
        for _ in 0..500 {
            baseline.observe(0.05);
        }
        for _ in 0..128 {
            assert!(grade(kind, 2.5, baseline.median()) <= Normal);
            baseline.observe(2.5);
        }
        assert_eq!(baseline.median(), Some(2.5));
        assert_eq!(grade(kind, 2.5, baseline.median()), Excellent);
    }
}

#[test]
fn hdd_baseline_tracks_outer_to_inner_track_speed() {
    let mut baseline = SlidingBaseline::default();
    for cell in 0..=1000 {
        let ms = 1000.0 / (200.0 - f64::from(cell) * 0.11);
        assert!(matches!(
            grade(Hdd, ms, baseline.median()),
            Excellent | Good
        ));
        baseline.observe(ms);
    }
    assert!(baseline.median().unwrap() > 10.0);
    assert_eq!(baseline.samples().len(), WINDOW);
}

#[test]
fn absolute_thresholds_and_safety_floors_are_media_specific() {
    for (kind, thresholds, floor) in [
        (Nvme, [5.0, 15.0, 40.0, 150.0, 500.0], 15.0),
        (SataSsd, [10.0, 25.0, 60.0, 200.0, 600.0], 15.0),
        (Hdd, [30.0, 80.0, 150.0, 400.0, 1000.0], 50.0),
    ] {
        for (ms, expected) in thresholds
            .into_iter()
            .zip([Good, Normal, Poor, Severe, Severe])
        {
            assert_eq!(grade(kind, ms, None), expected);
        }
        assert_eq!(grade(kind, floor - 0.01, Some(0.01)), Normal);
        assert_eq!(grade(kind, 99_999.0, Some(0.05)), Severe);
    }
}

#[test]
fn four_million_mib_reads_use_one_ten_thousand_sample_buffer() {
    let mut sampler = Reservoir::default();
    let start = sampler.samples().as_ptr();
    for i in 1..=4_000_000 {
        sampler.push(f64::from(i));
    }
    assert_eq!(sampler.samples().as_ptr(), start);
    assert_eq!(sampler.seen(), 4_000_000);
    assert_eq!(sampler.samples().len(), 10_000);
    let stats = sampler.stats(0, true);
    assert!(stats.is_nvme);
    assert!((1_900_000.0..2_100_000.0).contains(&stats.p50_seq_1mb_ms.unwrap()));
    assert!((3_700_000.0..3_900_000.0).contains(&stats.p95_seq_1mb_ms.unwrap()));
}

#[test]
fn reservoir_resume_continues_the_same_random_stream() {
    let mut a = Reservoir::default();
    for i in 0..12_000 {
        a.push(f64::from(i));
    }
    let mut b = Reservoir::restore(a.samples().to_owned(), a.seen());
    for i in 12_000..30_000 {
        a.push(f64::from(i));
        b.push(f64::from(i));
    }
    assert_eq!(a.samples(), b.samples());
}

#[test]
fn p3l_interpolates_percentiles_and_uses_population_cv_and_strict_slow_ratio() {
    let mut sampler = Reservoir::default();
    assert!(!sampler.stats(0, false).has_scan);
    for v in [6.0, 1.0, 7.0, 2.0, 2.0] {
        sampler.push(v);
    }
    let stats = sampler.stats(1, false);
    assert_eq!(stats.p50_seq_1mb_ms, Some(2.0));
    assert!((stats.p95_seq_1mb_ms.unwrap() - 6.8).abs() < 1e-12);
    assert!((stats.coefficient_of_variation.unwrap() - 5.84_f64.sqrt() / 3.6).abs() < 1e-12);
    assert_eq!(stats.slow_ratio, 0.2);
    assert_eq!(stats.read_failures, 1);
}
