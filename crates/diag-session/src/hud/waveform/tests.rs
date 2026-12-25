use super::*;
use diag_model::{SessionReport, SessionSample};

fn tick(ms: u64) -> SessionSample {
    SessionSample {
        offset_ms: ms,
        target_pid: Some(8),
        frame_pid: Some(8),
        fps_avg: Some(120.),
        frame_time_p99_ms: Some(8.5),
        gpu_3d_pct: Some(0.),
        cpu_total_pct: 32.,
        cpu_available: true,
        ..Default::default()
    }
}

fn fixture() -> SessionReport {
    SessionReport {
        etw_present_active: true,
        samples: vec![tick(100), tick(300), tick(500)],
        ..Default::default()
    }
}

#[test]
fn the_etw_tail_is_blank_until_corrected_in_its_original_bin() {
    let mut r = fixture();
    r.samples[1].fps_avg = None;
    r.samples[2].frame_pid = None;
    assert_eq!(r.recent_frame().unwrap().offset_ms, 100);
    let wave = Waveform::from_report(&r, 10).unwrap();
    assert_eq!(wave.points[1].values[0], None);
    assert_eq!(wave.points[2].values, [None, None, Some(32.), Some(0.)]);
    r.samples[1].fps_avg = Some(82.);
    let wave = Waveform::from_report(&r, 10).unwrap();
    assert_eq!(wave.points[1].values[0], Some(82.));
    assert_eq!(wave.points[1].age_ms, 200);
    assert_eq!(wave.points[2].values[0], None);
    r.etw_present_active = false;
    assert!(
        Waveform::from_report(&r, 5)
            .unwrap()
            .points
            .iter()
            .all(|p| p.values[0..2] == [None, None])
    );
}

#[test]
fn foreground_switch_or_lost_target_breaks_the_series() {
    let mut r = fixture();
    for pid in [None, Some(7)] {
        r.samples[1].target_pid = pid;
        assert_eq!(Waveform::from_report(&r, 10).unwrap().points.len(), 1);
    }
    r.samples[1].target_pid = Some(8);
    r.samples[1].target_missing = true;
    assert_eq!(Waveform::from_report(&r, 10).unwrap().points.len(), 1);
    r.samples[2].target_missing = true;
    assert!(Waveform::from_report(&r, 10).is_none());
}

#[test]
fn individual_missing_metrics_and_skipped_ticks_leave_real_gaps() {
    let mut r = fixture();
    r.samples[1].cpu_available = false;
    r.samples[1].gpu_3d_pct = Some(f32::NAN);
    r.samples[1].fps_avg = Some(f64::INFINITY);
    r.samples[1].frame_time_p99_ms = Some(-2.);
    r.samples.push(tick(1000));
    let w = Waveform::from_report(&r, 5).unwrap();
    assert!(w.points[1].values.iter().all(Option::is_none));
    let mut bins = [None; 51];
    w.columns(Metric::Gpu, 100., &mut bins);
    assert_eq!(bins[41], Some((0., 0.)));
    assert_eq!(bins[43], None);
    assert_eq!(bins[45], Some((0., 0.)));
    assert_eq!(bins[47], None);
    assert_eq!(bins[50], Some((0., 0.)));
}

#[test]
fn history_is_bounded_and_subpixel_spikes_are_preserved() {
    let mut r = fixture();
    r.config.interval_ms = 100;
    r.samples = (1..=900).map(|i| tick(i * 100)).collect();
    r.samples[700].frame_time_p99_ms = Some(47.);
    for seconds in [5, 10, 30] {
        let w = Waveform::from_report(&r, seconds).unwrap();
        assert_eq!(w.points.len(), usize::from(seconds) * 10 + 1);
        assert_eq!(w.points[0].age_ms, u32::from(seconds) * 1000);
        assert_eq!(Metric::Cpu.ceiling(&w), 100.);
        assert_eq!(Metric::Gpu.ceiling(&w), 100.);
        let top = Metric::P99.ceiling(&w);
        let mut bins = [None; 160];
        w.columns(Metric::P99, top, &mut bins);
        let max = bins
            .iter()
            .flatten()
            .map(|(_, hi)| hi * top)
            .fold(0., f32::max);
        assert!((max - if seconds == 30 { 47. } else { 8.5 }).abs() < 0.001);
    }
    assert!(Waveform::from_report(&r, 0).is_none());
    assert!(Waveform::from_report(&r, 255).is_none());
}
