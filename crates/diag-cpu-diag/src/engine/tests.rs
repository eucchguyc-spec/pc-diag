use super::*;
use crate::kernels::Kernels;
use std::sync::atomic::AtomicU64;

#[test]
fn failed_watchdog_preflight_cannot_release_the_start_gate() {
    for (error, reason) in [
        (io::ErrorKind::TimedOut, "CpuTelemetryTimeout"),
        (io::ErrorKind::NotConnected, "CpuTelemetryUnavailable"),
    ] {
        let mut rec = Recorder::new(Default::default(), topology(), Default::default(), &[0]);
        let stage = rec.report.config.stages[0].clone();
        let mut monitor = Monitor {
            cancel: &AtomicBool::new(false),
            sample: || Err(io::Error::from(error)),
            emit: |_| panic!("no valid reading"),
            whea: None,
            last_events: None,
            last_sample: None,
        };
        monitor.tick(&mut rec, &stage, &[], None, true);
        assert_eq!(rec.report.stop_reason, reason);
        assert!(
            rec.report
                .warnings
                .iter()
                .any(|s| s.starts_with("CPU:Telemetry:"))
        );
        assert!(!rec.finish().overall_passed);
    }
}

fn topology() -> CpuTopologyMap {
    CpuTopologyMap {
        p_core_count: 3,
        logical_count: 3,
        cores: (0..3)
            .map(|n| PhysicalCoreInfo {
                core_index: n,
                is_p_core: true,
                is_favored: n == 1,
                logical_processor_ids: vec![n as u32],
                affinity_mask: 1 << n,
                apic_ids: vec![12 + n as u32],
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn simulate(policy: FailurePolicy) -> (CpuDegradationReport, Vec<usize>) {
    let topology = topology();
    let mut cfg = DegradationPreset::Quick.to_config();
    cfg.stages.truncate(1);
    cfg.failure_policy = policy;
    let mut rec = Recorder::new(cfg, topology, Default::default(), &[0, 1, 2]);
    let symbols = [const { AtomicU64::new(0) }; 256];
    let mut visited = vec![];
    plan(&mut rec, |r, s, slots| {
        assert_eq!(slots.len(), 1);
        let affinity = slots[0];
        visited.push(affinity.core_index);
        let mut task = Kernels::new(s.kind);
        if affinity.core_index == 1 {
            task.inject_bit_flip();
        }
        let result = task.verify(0, &symbols);
        r.worker(ResultRow {
            affinity,
            blocks: u64::from(result.is_ok()),
            outcome: match result {
                Ok(()) => Outcome::Completed,
                Err((expected, actual)) => Outcome::Mismatch { expected, actual },
            },
        });
    });
    (rec.finish(), visited)
}

#[test]
fn injected_flip_stops_first_or_finishes_only_current_pass() {
    let (short, cores) = simulate(FailurePolicy::StopOnFirstError);
    assert_eq!(cores, [1]);
    assert_eq!(short.stop_reason, "ChecksumMismatch");
    assert!(!short.overall_passed);
    assert_eq!(short.completed_loops, 0);
    assert_eq!(short.core_results[0].verdict, CoreHealthVerdict::Untested);
    let (map, cores) = simulate(FailurePolicy::CompletePassAndMapCores);
    assert_eq!(cores, [1, 0, 2]);
    assert_eq!(map.completed_loops, 1);
    assert_eq!(map.anomalies.len(), 1);
    let event = &map.anomalies[0];
    assert_eq!(
        (event.physical_core, event.apic_id, event.loop_index),
        (Some(1), Some(13), 1)
    );
    assert_eq!(map.core_results[1].checksum_errors, 1);
    assert_eq!(map.core_results[1].verdict, CoreHealthVerdict::Fail);
    assert_eq!(map.core_results[2].verdict, CoreHealthVerdict::Pass);
    assert!(!map.overall_passed);
}

#[test]
fn deployment_bit_flip_has_stage_core_apic_and_block_identity() {
    let mut config = DegradationPreset::Quick.to_config();
    config
        .stages
        .retain(|s| s.kind == WorkloadKind::WindowsSetupSimulation);
    config.selected_core_indices = vec![1];
    config.core_selection = CoreSelectionPreset::CustomCores;
    let mut rec = Recorder::new(config, topology(), Default::default(), &[1]);
    let symbols = [const { AtomicU64::new(0) }; 256];
    plan(&mut rec, |rec, stage, slots| {
        let mut kernel = Kernels::new(stage.kind);
        assert!(kernel.available());
        assert_eq!(kernel.verify(0, &symbols), Ok(()));
        // This mutates a compressed payload bit before Huffman decoding.
        kernel.flip_setup_payload(1);
        let (expected, actual) = kernel.verify(1, &symbols).unwrap_err();
        assert_ne!(expected, actual);
        assert_eq!(kernel.verify(1, &symbols), Ok(()));
        rec.worker(ResultRow {
            affinity: slots[0],
            blocks: 1,
            outcome: Outcome::Mismatch { expected, actual },
        });
    });
    let report = rec.finish();
    assert_eq!(report.anomalies.len(), 1);
    let e = &report.anomalies[0];
    assert_eq!(
        (e.physical_core, e.apic_id, e.loop_index),
        (Some(1), Some(13), 1)
    );
    assert_eq!(e.workload, WorkloadKind::WindowsSetupSimulation);
    assert_eq!(e.kind, "ChecksumMismatch");
    assert!(e.detail.contains("Block 2 CRC64"));
    assert_eq!(report.core_results[1].checksum_errors, 1);
    assert_eq!(report.core_results[0].checksum_errors, 0);
    assert!(!report.overall_passed);
}

#[test]
fn setup_only_rotates_across_cores_and_preserves_delayed_whea_stage() {
    let mut cfg = DegradationPreset::Quick.to_config();
    cfg.stages
        .retain(|s| s.kind == WorkloadKind::WindowsSetupSimulation);
    let mut rec = Recorder::new(cfg, topology(), Default::default(), &[0, 1, 2]);
    let mut batches = Vec::new();
    plan(&mut rec, |rec, _, slots| {
        batches.push(slots.iter().map(|t| t.core_index).collect::<Vec<_>>());
        for &affinity in slots {
            rec.worker(ResultRow {
                affinity,
                blocks: 1,
                outcome: Outcome::Completed,
            });
        }
    });
    assert_eq!(batches, [vec![1, 0], vec![2, 1]]);
    assert!(
        rec.report
            .core_results
            .iter()
            .all(|r| r.verdict == CoreHealthVerdict::Pass)
    );
    let at = std::time::SystemTime::now().into();
    rec.workload = WorkloadKind::JitTlsBurst;
    rec.anomaly(DegradationAnomaly {
        timestamp_utc: at,
        kind: "WheaCorrected19".into(),
        physical_core: Some(2),
        apic_id: Some(14),
        channel: Some("System".into()),
        event_record_id: Some(901),
        ..Default::default()
    });
    let r = rec.finish();
    assert_eq!(
        r.anomalies[0].workload,
        WorkloadKind::WindowsSetupSimulation
    );
    assert_eq!(r.anomalies[0].physical_core, Some(2));
    assert_eq!(r.core_results[2].whea_19_count, 1);
    assert_eq!(r.anomalies[0].event_record_id, Some(901));
}

#[test]
fn unknown_apic_and_native_exceptions_never_guess_the_running_core() {
    let mut rec = Recorder::new(Default::default(), topology(), Default::default(), &[1, 2]);
    rec.anomaly(DegradationAnomaly {
        kind: "WheaCorrected19".into(),
        timestamp_utc: rec.report.started_at_utc,
        apic_id: Some(400),
        ..Default::default()
    });
    assert!(rec.stopped());
    assert!(rec.report.core_results.iter().all(|c| c.whea_19_count == 0));
    rec.worker(ResultRow {
        affinity: CpuAffinity {
            core_index: 1,
            apic_id: Some(13),
            ..Default::default()
        },
        blocks: 32,
        outcome: Outcome::Exception(0xc000001d),
    });
    assert_eq!(rec.report.core_results[1].exceptions_caught, 1);
    assert_eq!(rec.report.anomalies[1].physical_core, Some(1));
}

#[test]
fn skipped_disabled_and_unmeasured_work_is_not_a_pass() {
    let mut cfg = CpuDegradationConfig {
        loops: Some(1),
        ..Default::default()
    };
    cfg.stages[0].duration_secs = 0;
    for item in &mut cfg.stages[2..] {
        item.enabled = false;
    }
    let mut rec = Recorder::new(cfg, topology(), Default::default(), &[0, 1, 2]);
    let mut calls = 0;
    plan(&mut rec, |_, stage, _| {
        calls += 1;
        assert_eq!(stage.kind, WorkloadKind::ShaderWarmup);
    });
    assert_eq!(calls, 1);
    assert_eq!(rec.finish().stop_reason, "IncompleteCoverage");
}

#[test]
fn hot_package_interrupts_even_map_all_and_inactive_cores_have_no_peaks() {
    let cfg = CpuDegradationConfig {
        failure_policy: FailurePolicy::CompletePassAndMapCores,
        ..Default::default()
    };
    let mut rec = Recorder::new(cfg, topology(), Default::default(), &[1]);
    let sample = CpuDiagTelemetry {
        pkg_temp_c: Some(100.),
        cores: (0..2)
            .map(|core_index| CpuDiagCoreSample {
                core_index,
                freq_mhz: Some(5120.),
                perf_pct: Some(128.),
                ..Default::default()
            })
            .collect(),
    };
    rec.telemetry(&sample, &[1]);
    assert_eq!(rec.report.stop_reason, "PackageTemperatureLimit");
    assert_eq!(rec.report.core_results[1].peak_freq_mhz, Some(5120.));
    assert_eq!(rec.report.core_results[0].peak_freq_mhz, None);
    assert!(!rec.finish().overall_passed);
}
