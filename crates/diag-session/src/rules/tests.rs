use super::*;
use Tag::*;
use chrono::{DateTime, Utc};
use diag_model::{BackgroundProcessPeak, SessionThresholds};

fn at(ms: i64) -> DateTime<Utc> {
    DateTime::UNIX_EPOCH + TimeDelta::milliseconds(ms)
}

fn event(ms: i64, provider: &str, event_id: u32) -> RawEventRecord {
    RawEventRecord {
        channel: None,
        event_record_id: None,
        timestamp_utc: at(ms),
        provider: provider.into(),
        event_id,
        level: 2,
        fields: BTreeMap::new(),
        raw_xml: None,
    }
}

fn session(samples: Vec<SessionSample>) -> SessionReport {
    let mut r = SessionReport {
        samples,
        ..Default::default()
    };
    for (i, s) in r.samples.iter_mut().enumerate() {
        s.offset_ms = (i as u64 + 1) * 200;
        s.timestamp_utc = at(s.offset_ms as i64);
        r.ended_at_utc = s.timestamp_utc;
    }
    r
}

fn peak() -> SessionSample {
    SessionSample {
        cpu_perf_pct: Some(90.),
        cpu_total_pct: 84.9,
        cpu_max_single_core_pct: 98.,
        cpu_max_core_index: 3,
        hard_page_faults_per_sec: 50.,
        gpu_vram_usage_bytes: Some(95),
        gpu_vram_budget_bytes: Some(100),
        gpu_copy_pct: Some(15.),
        gpu_core_temp_c: Some(60),
        gpu_hotspot_temp_c: Some(80),
        gpu_throttle_raw: Some(0x05),
        max_dpc_us: Some(1000.),
        max_dpc_driver: Some("ndis.sys".into()),
        max_disk_read_ms: Some(50.),
        max_disk_index: Some(2),
        top_background_process: Some(BackgroundProcessPeak {
            pid: 201,
            name: "worker.exe".into(),
            cpu_pct: 15.,
            ..Default::default()
        }),
        frame_time_max_ms: Some(25.01),
        ..Default::default()
    }
}

#[test]
fn all_triggers_share_one_tick_and_tags_are_counted_once() {
    let mut r = session(vec![
        SessionSample {
            cpu_perf_pct: Some(120.),
            ..Default::default()
        },
        peak(),
        SessionSample::default(),
    ]);
    r.etw_dpc_active = true;
    r.summary
        .silent_tdr_events
        .push(event(401, "Display", 4101));
    r.summary
        .session_storage_events
        .push(event(402, "disk", 153));
    let frames = [10.; 100];
    analyze(&mut r, &frames, false);
    assert_eq!(r.summary.sample_count, 3);
    assert_eq!(r.summary.spike_count, 1);
    assert_eq!(r.spikes.len(), 1);
    let spike = &r.spikes[0];
    assert_eq!((spike.offset_ms, spike.timestamp_utc), (400, at(400)));
    let mut expected = [
        VramSpillover,
        ThrottleActive,
        ThermalDeltaHigh,
        SilentTdr,
        DpcSpike,
        MemoryPaging,
        StorageReadStall,
        CpuSingleCoreBottleneck,
        BackgroundContention,
        FrameTimeSpike,
    ];
    expected.sort_unstable();
    assert_eq!(spike.tags, expected);
    assert_eq!(r.summary.tag_counts, expected.map(|tag| (tag, 1)).into());
    for (key, value) in [
        ("vram_ratio", "0.95"),
        ("gpu_copy_pct", "15"),
        ("gpu_throttle_raw", "0x5"),
        ("cpu_perf_drop_pct", "25"),
        ("thermal_delta_c", "20"),
        ("hard_page_faults_per_sec", "50"),
        ("dpc_driver", "ndis.sys"),
        ("max_dpc_us", "1000"),
        ("max_disk_index", "2"),
        ("cpu_max_core_index", "3"),
        ("bg_proc", "worker.exe"),
        ("frame_time_max_ms", "25.01"),
        ("event_0", "Display/4101"),
        ("event_1", "disk/153"),
    ] {
        assert_eq!(spike.trigger_metrics[key], value);
    }
    let snapshot = r.clone();
    analyze(&mut r, &frames, false);
    assert_eq!(r, snapshot);
}

#[test]
fn no_inclusive_boundary_leaks_to_the_other_side() {
    let quiet = SessionSample {
        gpu_vram_usage_bytes: Some(94),
        gpu_copy_pct: Some(100.),
        gpu_throttle_raw: Some(0x113),
        cpu_perf_pct: Some(90.01),
        gpu_thermal_delta_c: Some(19.99),
        max_dpc_us: Some(999.999),
        dpc_time_pct: Some(25.),
        hard_page_faults_per_sec: 49.9,
        max_disk_read_ms: Some(49.99),
        cpu_total_pct: 85.,
        frame_time_max_ms: Some(25.),
        top_background_process: Some(BackgroundProcessPeak {
            cpu_pct: 14.99,
            gpu_pct: 14.99,
            ..Default::default()
        }),
        ..peak()
    };
    let mut r = session(vec![
        SessionSample {
            cpu_perf_pct: Some(120.),
            ..Default::default()
        },
        quiet,
    ]);
    r.etw_dpc_active = true;
    analyze(&mut r, &[10.; 50], false);
    assert!(r.spikes.is_empty());
}

#[test]
fn raw_events_match_exactly_one_nearest_sample_with_bounded_edges_and_ties() {
    let mut r = session(vec![SessionSample::default(); 5]);
    r.summary.silent_tdr_events = vec![
        event(-2001, "Display", 4101),
        event(-2000, "Display", 4101),
        event(500, "LiveKernelEvent", 141),
        event(501, "LiveKernelEvent", 117),
    ];
    r.summary.session_storage_events = vec![event(3000, "stornvme", 129), event(3001, "disk", 153)];
    analyze(&mut r, &[], false);
    assert_eq!(
        r.spikes.iter().map(|s| s.offset_ms).collect::<Vec<_>>(),
        [200, 400, 600, 1000]
    );
    assert_eq!(
        r.summary.tag_counts,
        [(SilentTdr, 3), (StorageReadStall, 1)].into()
    );
    assert_eq!(
        r.spikes[1].trigger_metrics["event_0"],
        "LiveKernelEvent/141"
    );
    assert_eq!(
        r.spikes[2].trigger_metrics["event_0_utc"],
        at(501).to_rfc3339()
    );
    assert_eq!(r.spikes[3].trigger_metrics["event_0"], "stornvme/129");
    assert!(
        r.spikes
            .iter()
            .all(|s| !s.trigger_metrics.contains_key("event_1"))
    );
}

#[test]
fn no_clock_or_rate_is_manufactured_for_missing_data() {
    let mut r = session(vec![
        SessionSample {
            cpu_perf_pct: Some(120.),
            ..Default::default()
        },
        SessionSample {
            cpu_perf_pct: Some(0.),
            cpu_available: false,
            cpu_max_single_core_pct: 100.,
            paging_available: false,
            hard_page_faults_per_sec: 100.,
            gpu_vram_usage_bytes: Some(1000),
            gpu_vram_budget_bytes: Some(0),
            gpu_adapter_capacity_bytes: Some(500),
            gpu_core_temp_c: None,
            gpu_hotspot_temp_c: Some(99),
            gpu_throttle_raw: Some(3),
            max_disk_read_ms: Some(f64::INFINITY),
            max_dpc_us: Some(f64::NAN),
            dpc_time_pct: Some(4.99),
            top_background_process: Some(BackgroundProcessPeak {
                cpu_pct: 100.,
                cpu_available: false,
                ..Default::default()
            }),
            ..Default::default()
        },
    ]);
    analyze(&mut r, &[0., -1., f64::INFINITY, f64::NAN], false);
    assert!(r.spikes.is_empty());
    assert_eq!(
        r.summary,
        SessionSummary {
            sample_count: 2,
            ..Default::default()
        }
    );
}

#[test]
fn top_one_percent_by_duration_is_rounded_up_and_weighted_per_interval() {
    let mut frames = vec![10.; 99];
    frames.extend([80., 20., 0., f64::NAN]);
    let mut r = session(vec![SessionSample::default(); 2]);
    analyze(&mut r, &frames, false);
    assert_eq!(r.summary.frame_count, 101);
    assert_eq!(r.summary.max_frame_time_ms, Some(80.));
    assert_eq!(r.summary.fps_1_percent_low, Some(20.));
    assert!((r.summary.fps_avg.unwrap() - 101000. / 1090.).abs() < 1e-9);
    analyze(&mut r, &[40.], false);
    assert_eq!(r.summary.fps_1_percent_low, Some(25.));
    analyze(&mut r, &[], false);
    assert_eq!(r.summary.fps_1_percent_low, None);
}

#[test]
fn active_trace_without_timed_events_falls_back_to_pdh() {
    let mut r = session(vec![SessionSample {
        dpc_time_pct: Some(5.),
        max_dpc_driver: Some("stale.sys".into()),
        ..Default::default()
    }]);
    for active in [false, true] {
        r.etw_dpc_active = active;
        analyze(&mut r, &[], false);
        assert_eq!(r.spikes[0].tags, [DpcSpike]);
        assert_eq!(
            r.spikes[0].trigger_metrics,
            [("dpc_time_pct".into(), "5".into())].into()
        );
    }
    r.samples.push(SessionSample {
        max_dpc_us: Some(100.),
        ..Default::default()
    });
    analyze(&mut r, &[], false);
    assert!(r.spikes.is_empty());
}

#[test]
fn cpu_baseline_is_prior_recent_valid_and_relative() {
    let perf = |n| SessionSample {
        cpu_perf_pct: Some(n),
        ..Default::default()
    };
    let mut r = session(vec![
        perf(120.),
        perf(0.),
        SessionSample::default(),
        perf(90.),
    ]);
    let spike = live(&r.samples, &r.config, false, false).unwrap();
    assert_eq!(spike.tags, [ThrottleActive]);
    assert_eq!(spike.trigger_metrics["cpu_perf_baseline_pct"], "120");
    analyze(&mut r, &[], false);
    assert_eq!(r.spikes, [spike]);
    r.samples[3].offset_ms = 2201;
    assert!(live(&r.samples, &r.config, false, false).is_none());
}

#[test]
fn no_mix_of_global_and_process_budgets() {
    let mut r = session(vec![SessionSample {
        gpu_vram_usage_bytes: Some(1),
        gpu_vram_budget_bytes: Some(200),
        gpu_adapter_dedicated_bytes: Some(950),
        gpu_adapter_capacity_bytes: Some(1000),
        gpu_copy_pct: Some(14.9),
        ..Default::default()
    }]);
    analyze(&mut r, &[], false);
    assert_eq!(r.spikes[0].tags, [VramSpillover]);
    assert_eq!(
        r.spikes[0].trigger_metrics,
        [("adapter_vram_ratio".into(), "0.95".into())].into()
    );
}

#[test]
fn static_memory_evidence_is_emitted_once_without_inventing_page_reads() {
    let mut r = session(vec![SessionSample::default(); 5]);
    r.samples[3].hard_page_faults_per_sec = 50.;
    analyze(&mut r, &[], true);
    assert_eq!(
        r.summary.tag_counts,
        [(MemoryPaging, 2), (RamBaseClock, 1)].into()
    );
    assert_eq!(
        r.spikes[0].trigger_metrics,
        [("memory_tag".into(), "RamBaseClock".into())].into()
    );
    assert_eq!(r.spikes[1].offset_ms, 800);
    assert_eq!(r.spikes[1].tags, [MemoryPaging]);
}

#[test]
fn overrides_are_applied_to_all_numeric_triggers() {
    let mut s = peak();
    s.gpu_throttle_raw = Some(1);
    let mut r = session(vec![
        SessionSample {
            cpu_perf_pct: Some(120.),
            ..Default::default()
        },
        s,
    ]);
    r.config.thresholds = SessionThresholds {
        vram_ratio: 0.96,
        copy_pct: 16.,
        cpu_perf_drop_pct: 26.,
        thermal_delta_c: 21,
        dpc_us: 1001.,
        dpc_pct: 6.,
        page_reads_per_sec: 51.,
        disk_read_ms: 51.,
        single_core_pct: 99.,
        cpu_total_below_pct: 80.,
        background_cpu_pct: 16.,
        background_gpu_pct: 16.,
        frame_spike_factor: 2.6,
    };
    analyze(&mut r, &[10.], false);
    assert!(r.spikes.is_empty());
    r.samples[1].max_dpc_us = None;
    r.samples[1].dpc_time_pct = Some(5.);
    r.samples[1].gpu_vram_usage_bytes = Some(96);
    analyze(&mut r, &[10.], false);
    assert_eq!(r.spikes[0].tags, [VramSpillover]);
    assert!(!r.spikes[0].trigger_metrics.contains_key("gpu_copy_pct"));
}

#[test]
fn gpu_background_is_independent_of_cpu_and_excludes_the_target() {
    let mut r = session(vec![SessionSample {
        top_background_process: Some(BackgroundProcessPeak {
            pid: 100,
            name: "背景.exe".into(),
            cpu_available: false,
            gpu_pct: 15.,
            ..Default::default()
        }),
        ..Default::default()
    }]);
    let spike = live(&r.samples, &r.config, false, false).unwrap();
    assert_eq!(spike.tags, [BackgroundContention]);
    assert_eq!(spike.trigger_metrics["bg_proc"], "背景.exe");
    assert!(!spike.trigger_metrics.contains_key("bg_cpu_pct"));
    r.samples[0].target_pid = Some(100);
    assert!(live(&r.samples, &r.config, false, false).is_none());
}

#[test]
fn switching_processes_does_not_import_the_previous_windows_fps() {
    let mut r = session(vec![
        SessionSample {
            target_pid: Some(45),
            fps_avg: Some(100.),
            frame_time_max_ms: Some(10.),
            ..Default::default()
        },
        SessionSample {
            target_pid: Some(45),
            fps_avg: Some(25.),
            frame_time_max_ms: Some(40.),
            ..Default::default()
        },
    ]);
    let preview = live(&r.samples, &r.config, false, false).unwrap();
    assert_eq!(preview.tags, [FrameTimeSpike]);
    r.samples[1].target_pid = Some(61);
    assert!(live(&r.samples, &r.config, false, false).is_none());
    let mut frames = vec![10.; 20];
    frames.push(40.);
    analyze(&mut r, &frames, false);
    assert!(r.spikes.is_empty());
    assert_eq!(r.summary.frame_count, 21);
}

#[test]
fn early_stop_without_a_sample_is_empty_even_if_a_flag_is_set() {
    let mut r = SessionReport::default();
    r.summary.silent_tdr_events.push(event(0, "Display", 4101));
    analyze(&mut r, &[], true);
    assert!(r.spikes.is_empty());
    assert_eq!(r.summary.sample_count, 0);
    assert_eq!(r.summary.silent_tdr_events.len(), 1);
    assert!(live(&[], &r.config, false, true).is_none());
}
