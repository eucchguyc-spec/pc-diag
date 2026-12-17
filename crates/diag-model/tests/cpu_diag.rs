use diag_model::*;
use std::collections::BTreeSet;

fn hybrid() -> CpuTopologyMap {
    let cores = (0..24)
        .map(|n| {
            let p = n < 8;
            let ids = if p {
                vec![2 * n, 2 * n + 1]
            } else {
                vec![n + 8]
            };
            PhysicalCoreInfo {
                core_index: n as usize,
                is_p_core: p,
                is_favored: n == 2 || n == 5,
                affinity_mask: ids.iter().fold(0usize, |m, i| m | (1usize << i)),
                logical_processor_ids: ids,
                ..Default::default()
            }
        })
        .collect();
    CpuTopologyMap {
        p_core_count: 8,
        e_core_count: 16,
        logical_count: 32,
        cores,
        ..Default::default()
    }
}

#[test]
fn independent_workers_use_distinct_cores_before_smt_and_favor_fast_cores() {
    let map = hybrid();
    let mut c = DegradationPreset::Quick.to_config();
    c.core_selection = CoreSelectionPreset::FavoredPCoresOnly;
    assert_eq!(
        c.selected(&map)
            .iter()
            .map(|p| p.core_index)
            .collect::<Vec<_>>(),
        [2, 5]
    );
    c.core_selection = CoreSelectionPreset::AllPCores;
    let mut stage = c.stages[1].clone();
    let jobs = resolve_stage_affinities(&map, &c, &stage);
    assert_eq!(jobs.len(), 4);
    assert_eq!(
        jobs.iter()
            .map(|a| a.core_index)
            .collect::<BTreeSet<_>>()
            .len(),
        4
    );
    assert_eq!((jobs[0].core_index, jobs[1].core_index), (2, 5));
    c.core_selection = CoreSelectionPreset::CustomCores;
    c.selected_core_indices = vec![6];
    assert_eq!(resolve_stage_affinities(&map, &c, &stage).len(), 1);
    stage.thread_allocation = ThreadAllocation::FixedThreads(12);
    assert_eq!(resolve_stage_affinities(&map, &c, &stage).len(), 1);
    stage.allow_smt = true;
    assert_eq!(resolve_stage_affinities(&map, &c, &stage).len(), 2);
    c.core_selection = CoreSelectionPreset::AllECores;
    assert_eq!(c.selected(&map).len(), 16);
}

#[test]
fn durations_scale_only_the_sweep_and_skip_disabled_stages() {
    let topology = hybrid();
    for (preset, n) in [
        (DegradationPreset::Quick, 378),
        (DegradationPreset::Standard, 980),
        (DegradationPreset::Deep, 2600),
    ] {
        let mut c = preset.to_config();
        assert_eq!(c.estimate_secs(&topology), n);
        c.stages[0].enabled = false;
        c.stages[1].duration_secs = 0;
        assert_eq!(
            c.estimate_secs(&topology),
            100 * u64::from(c.loops.unwrap())
        );
        c.loops = None;
        assert_eq!(c.estimate_secs(&topology), 0);
        assert!(c.validate().is_ok());
        c.loops = Some(51);
        assert!(c.validate().is_err());
    }
}

#[test]
fn deployment_defaults_and_timing_are_consistent_across_profiles() {
    let t = hybrid();
    for (preset, extra) in [
        (DegradationPreset::Quick, 50),
        (DegradationPreset::Standard, 100),
        (DegradationPreset::Deep, 200),
        (DegradationPreset::Custom, 25),
    ] {
        let mut cfg = preset.to_config();
        assert!(cfg.stages.iter().map(|s| s.kind).eq(WorkloadKind::ALL));
        let seconds = cfg.estimate_secs(&t);
        let setup = cfg.stages.pop().unwrap();
        assert_eq!(seconds - cfg.estimate_secs(&t), extra);
        assert_eq!(setup.kind, WorkloadKind::WindowsSetupSimulation);
        assert!(setup.runnable() && !setup.allow_smt && setup.pulse_jitter);
        assert_eq!(
            (
                setup.duration_secs,
                setup.pulse_active_ms,
                setup.pulse_idle_ms
            ),
            (25, Some(35), Some(3))
        );
        assert_eq!(
            setup.thread_allocation,
            ThreadAllocation::CoreRatio {
                pct: 50,
                min_cores: 2,
                max_cores: 4
            }
        );
        assert_eq!(
            [1, 2, 6, 8, 24].map(|n| setup.thread_count(n, n * 2)),
            [1, 2, 3, 4, 4]
        );
        let old = serde_json::to_string(&cfg).unwrap();
        let restored: CpuDegradationConfig = serde_json::from_str(&old).unwrap();
        assert_eq!(restored.stages.len(), 6);
        assert_eq!(restored.estimate_secs(&t), seconds - extra);
    }
}

#[test]
fn old_capture_has_no_diagnostic_and_missing_data_never_infers_success() {
    let old:SystemSnapshot=serde_json::from_str(r#"{"schema_version":1,"captured_at_utc":"2026-12-17T00:00:00Z","lookback_days":14,"events":null}"#).unwrap();
    assert!(old.last_cpu_degradation.is_none());
    assert!(
        serde_json::to_value(&old)
            .unwrap()
            .get("last_cpu_degradation")
            .is_none()
    );
    let mut new = old.clone();
    new.last_cpu_degradation = Some(Default::default());
    assert!(
        SnapshotDiff::between(&old, &new)
            .cpu_degradation_changes
            .is_none()
    );
    let item: CpuDegradationReport = serde_json::from_str("{}").unwrap();
    assert!(!item.overall_passed);
    assert_eq!(item.config.core_selection, CoreSelectionPreset::AllPCores);
}
