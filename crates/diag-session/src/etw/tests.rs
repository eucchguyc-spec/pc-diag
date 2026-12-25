use super::*;
use Source::{DxgiChain, KernelWindow};

fn recording() -> Timeline {
    Timeline {
        origin: Some(1_000_000),
        hz: 1_000_000,
        ..Default::default()
    }
}

fn frame(ms: i64, pid: u32, source: Source) -> Frame {
    Frame {
        qpc: 1_000_000 + ms * 1000,
        stream: Stream { pid, source },
    }
}

fn sample(offset_ms: u64) -> SessionSample {
    SessionSample {
        offset_ms,
        ..Default::default()
    }
}

#[test]
fn delayed_buffers_restore_previous_bins_and_cross_window_frame_spike() {
    let mut timeline = recording();
    let mut samples = [sample(100), sample(200)];
    let mut prev = None;
    for s in &mut samples {
        timeline.tick(s, Some(10), &mut prev);
    }
    // Out-of-order delivery includes warm-up, unrelated processes,
    // an auxiliary swap chain and a second provider for the same frames.
    for ms in [-10, 90, 50, 70, 100, 160, 180, 220] {
        timeline.present(frame(ms, 10, DxgiChain(777)));
        timeline.present(frame(ms + 1, 10, KernelWindow(777)));
        timeline.present(frame(ms, 11, DxgiChain(999)));
    }
    timeline.present(frame(65, 10, DxgiChain(888)));
    timeline.dpc(
        1_100_000,
        Peak {
            ticks: 2300,
            routine: 0x1200,
        },
    );
    timeline.dpc(
        1_100_001,
        Peak {
            ticks: 500,
            routine: 0x2000,
        },
    );
    timeline.modules.insert(
        0x1000,
        Module {
            end: 0x2000,
            name: "ndis.sys".into(),
        },
    );
    let frames = timeline.replay(&mut samples);
    assert_eq!(frames, [20., 20., 10., 60., 20.]);
    assert_eq!(samples[0].frame_time_p99_ms, Some(20.));
    assert_eq!(samples[0].fps_avg, Some(60.));
    assert_eq!(samples[1].frame_time_max_ms, Some(60.));
    assert_eq!(samples[1].fps_avg, Some(25.));
    assert_eq!(samples[0].max_dpc_us, Some(2300.));
    assert_eq!(samples[0].max_dpc_driver.as_deref(), Some("ndis.sys"));
    assert_eq!(samples[1].max_dpc_us, Some(500.));
    assert_eq!(samples[1].max_dpc_driver, None);
}

#[test]
fn unresolved_target_does_not_fall_back_or_bridge_a_missing_process() {
    let mut t = recording();
    let mut samples = [sample(100), sample(200), sample(300)];
    for ms in [50, 75, 150, 175, 250, 275] {
        t.present(frame(ms, 10, KernelWindow(1)));
    }
    let mut prev = None;
    t.tick(&mut samples[0], Some(10), &mut prev);
    t.tick(&mut samples[1], None, &mut prev);
    t.tick(&mut samples[2], Some(10), &mut prev);
    t.present(frame(140, 10, KernelWindow(1)));
    t.present(frame(141, 10, KernelWindow(1)));
    assert_eq!(t.replay(&mut samples), [25., 25.]);
    assert_eq!(samples[1].fps_avg, None);
}

#[test]
fn selected_process_excludes_other_streams_and_preserves_future_samples() {
    let mut t = recording();
    for i in 0..=100 {
        t.present(frame(i, 7, KernelWindow(1)));
    }
    t.present(frame(101, 7, KernelWindow(1)));
    t.present(frame(149, 7, KernelWindow(1)));
    t.present(frame(90, 8, DxgiChain(900)));
    t.dpc(
        1_026_800,
        Peak {
            ticks: 3100,
            routine: 42,
        },
    );
    t.dpc(
        1_026_900,
        Peak {
            ticks: 90,
            routine: 43,
        },
    );
    t.dpc(
        1_160_000,
        Peak {
            ticks: 500,
            routine: 44,
        },
    );
    let mut prev = None;
    let mut samples = [sample(100), sample(200)];
    for s in &mut samples {
        t.tick(s, Some(7), &mut prev);
    }
    assert_eq!(samples[0].frame_pid, Some(7));
    assert_eq!(samples[0].fps_avg, Some(1000.));
    assert_eq!(samples[0].max_dpc_us, Some(3100.));
    assert_eq!(samples[1].max_dpc_us, Some(500.));
    assert_eq!(samples[1].frame_time_p99_ms, Some(48.));
    assert_eq!(t.replay(&mut samples).len(), 102);
}

#[test]
fn capture_limit_does_not_invent_zero_metrics() {
    let mut t = recording();
    t.frames_seen = MAX_FRAMES;
    t.present(frame(50, 12, KernelWindow(1)));
    let mut s = sample(100);
    t.tick(&mut s, Some(12), &mut None);
    assert!(t.overflow);
    assert!(t.pending.is_empty());
    assert_eq!(s.max_dpc_us, None);
    assert_eq!(s.fps_avg, None);
}

#[test]
fn kernel_windows_stay_separate_and_dxgi_takes_precedence_per_pid() {
    let mut t = recording();
    for ms in [10, 20, 30, 40, 110, 120, 130, 140] {
        t.present(frame(ms, 50, KernelWindow(20)));
    }
    for ms in [15, 25, 35] {
        t.present(frame(ms, 50, KernelWindow(30)));
    }
    for ms in [105, 135, 165] {
        t.present(frame(ms, 50, DxgiChain(20)));
    }
    let mut samples = [sample(100), sample(200)];
    let mut prev = None;
    for s in &mut samples {
        t.tick(s, Some(50), &mut prev);
    }
    assert_eq!(t.replay(&mut samples), [10., 10., 10., 30., 30.]);
}

#[test]
fn elevation_gate_fails_closed_and_disabled_traces_skip_token_query() {
    let mut config = SessionConfig::default();
    let mut reasons = Vec::new();
    assert!(!permitted(&config, &mut reasons, || Ok(false)));
    assert_eq!(
        reasons,
        ["ETW:Present:NotElevated", "ETW:DPC:NotElevated:PDH"]
    );
    reasons.clear();
    assert!(permitted(&config, &mut reasons, || Ok(true)));
    assert!(reasons.is_empty());
    config.enable_etw_present = false;
    assert!(!permitted(&config, &mut reasons, || Err(
        "TokenQueryFailed".into()
    )));
    assert_eq!(
        reasons,
        ["ETW:Present:Disabled", "ETW:DPC:TokenQueryFailed:PDH"]
    );
    reasons.clear();
    config.enable_etw_dpc = false;
    reasons.push("ETW:Present:Disabled".into());
    assert!(!permitted(&config, &mut reasons, || panic!(
        "token query was not requested"
    )));
    assert_eq!(reasons, ["ETW:Present:Disabled", "ETW:DPC:Disabled:PDH"]);
}

#[test]
fn late_presents_repair_live_bins_and_the_next_interval_before_stop() {
    let mut t = recording();
    let mut samples = [sample(100), sample(200), sample(300)];
    let mut prev = None;
    samples[1].cpu_total_pct = 53.;
    for ms in [70, 90, 230, 250] {
        t.present(frame(ms, 50, DxgiChain(1)));
    }
    for s in &mut samples {
        t.tick(s, Some(50), &mut prev);
    }
    assert_eq!(samples[1].fps_avg, None);
    for ms in [190, 110, 150] {
        t.present(frame(ms, 50, DxgiChain(1)));
    }
    assert_eq!(t.refresh_recent(&mut samples, &mut prev), Some(1));
    assert_eq!(samples[1].cpu_total_pct, 53.);
    assert_eq!(samples[1].fps_avg, Some(30.));
    assert_eq!(samples[2].frame_time_max_ms, Some(40.));
    assert_eq!(t.refresh_recent(&mut samples, &mut prev), None);
    t.present(frame(190, 50, DxgiChain(1)));
    assert_eq!(t.refresh_recent(&mut samples, &mut prev), None);
    let live = samples.clone();
    assert_eq!(t.replay(&mut samples), [20., 20., 40., 40., 40., 20.]);
    assert_eq!(samples, live);
}

#[test]
fn delayed_dpc_updates_do_not_require_a_rendering_target() {
    let mut t = recording();
    let mut samples = [sample(100), sample(200)];
    let mut prev = None;
    for s in &mut samples {
        t.tick(s, None, &mut prev);
    }
    t.dpc(
        1_080_000,
        Peak {
            ticks: 950,
            routine: 0,
        },
    );
    assert_eq!(t.refresh_recent(&mut samples, &mut prev), Some(0));
    assert_eq!(samples[0].max_dpc_us, Some(950.));
    assert_eq!(samples[1].max_dpc_us, None);
    assert!(
        samples
            .iter()
            .all(|s| s.fps_avg.is_none() && s.frame_pid.is_none())
    );
}

#[test]
fn switching_foreground_and_unbound_ticks_cannot_import_a_background_fps() {
    let mut t = recording();
    let mut samples = [sample(100), sample(200), sample(300), sample(400)];
    let mut prev = None;
    for ms in [10, 110, 210, 310] {
        for pid in [7, 8, 9] {
            t.present(frame(ms, pid, DxgiChain(1)));
        }
    }
    for (s, pid) in samples.iter_mut().zip([Some(7), None, Some(7), Some(8)]) {
        t.tick(s, pid, &mut prev);
    }
    for ms in [30, 130, 230, 330] {
        for pid in [7, 8, 9] {
            t.present(frame(ms, pid, DxgiChain(1)));
        }
    }
    assert_eq!(t.refresh_recent(&mut samples, &mut prev), Some(0));
    assert_eq!(samples[1].frame_pid, None);
    assert_eq!(samples[1].fps_avg, None);
    assert_eq!(samples[2].fps_avg, Some(50.));
    assert_eq!(samples[3].frame_pid, Some(8));
    assert_eq!(t.replay(&mut samples), [20., 20., 20.]);
}

#[test]
fn one_stray_dxgi_present_cannot_mask_valid_kernel_intervals() {
    let mut t = recording();
    let mut s = sample(100);
    let mut prev = None;
    for ms in [10, 30, 50] {
        t.present(frame(ms, 50, KernelWindow(1)));
    }
    // Repeated callbacks for one timestamp still cannot form an interval.
    for _ in 0..2 {
        t.present(frame(60, 50, DxgiChain(2)));
    }
    t.tick(&mut s, Some(50), &mut prev);
    assert_eq!(s.fps_avg, Some(50.));
}

#[test]
fn old_buffers_are_deferred_to_complete_replay_and_never_published_as_current() {
    let mut t = recording();
    let mut samples: Vec<_> = (1..=60).map(|n| sample(n * 100)).collect();
    let mut prev = None;
    for s in &mut samples {
        t.tick(s, Some(50), &mut prev);
    }
    for ms in [10, 30, 5910, 5930] {
        t.present(frame(ms, 50, DxgiChain(1)));
    }
    assert_eq!(t.refresh_recent(&mut samples, &mut prev), Some(59));
    assert_eq!(samples[0].fps_avg, None);
    assert_eq!(samples[59].fps_avg, Some(50.));
    assert_eq!(t.replay(&mut samples), [20., 5_880., 20.]);
    assert_eq!(samples[0].fps_avg, Some(50.));
}

#[test]
fn real_stall_survives_empty_ticks_only_while_the_target_stays_bound() {
    for intervening in [Some(50), Some(60), None] {
        let mut t = recording();
        let mut samples = [sample(100), sample(200), sample(300), sample(400)];
        let mut prev = None;
        for (s, target) in samples
            .iter_mut()
            .zip([Some(50), intervening, Some(50), Some(50)])
        {
            t.tick(s, target, &mut prev);
        }
        // All buffers arrive after the sampler. The foreground app behind
        // an explicitly selected game must not supply frames in the gap.
        for ms in [40, 60, 340, 360] {
            t.present(frame(ms, 50, DxgiChain(7)));
        }
        for ms in [140, 160, 240, 260] {
            t.present(frame(ms, 70, DxgiChain(2)));
        }
        assert_eq!(t.refresh_recent(&mut samples, &mut prev), Some(0));
        for s in &samples[1..=2] {
            assert_eq!(s.frame_pid, None);
            assert_eq!(s.fps_avg, None);
            assert_eq!(s.frame_time_max_ms, None);
        }
        let expected = if intervening == Some(50) {
            vec![20., 280., 20.]
        } else {
            vec![20., 20.]
        };
        let live = samples.clone();
        assert_eq!(t.replay(&mut samples), expected);
        assert_eq!(samples, live);
    }
}

#[test]
fn foreground_pause_and_swap_chain_recreation_never_merge_frame_intervals() {
    let mut t = recording();
    let mut samples = [sample(100), sample(200), sample(300)];
    let mut prev = None;
    for (ms, chain) in [(10, 1), (30, 1), (210, 2), (230, 2)] {
        t.present(frame(ms, 50, DxgiChain(chain)));
    }
    for s in &mut samples {
        t.tick(s, Some(50), &mut prev);
    }
    assert_eq!(t.replay(&mut samples), [20., 20.]);
    assert_eq!(samples[1].fps_avg, None);
}
