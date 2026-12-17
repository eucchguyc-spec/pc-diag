//! Read-only topology preview plus synthetic UI states. No task dispatch.
use crate::state::{Job, State};
use diag_model::*;
use std::sync::Arc;

pub(super) fn fixture(s: &mut State, index: usize, recorded: bool) {
    s.job = None;
    s.cpu = Default::default();
    let now = std::time::SystemTime::now().into();
    s.snapshot = Some(Arc::new(SystemSnapshot::new(now, 14, None)));
    if recorded {
        match diag_core::load_cpu_preview() {
            Ok(info) => s.cpu.info = Some(Box::new(info)),
            Err(e) => s.error = Some(format!("Preview: {e}")),
        }
        return;
    }
    let topology = CpuTopologyMap {
        processor_name: "Example Intel Core · 8P + 16E".into(),
        cpuid_signature: "0x000B0671".into(),
        p_core_count: 8,
        e_core_count: 16,
        logical_count: 32,
        cores: (0..24)
            .map(|i| {
                let ids = if i < 8 {
                    vec![2 * i, 2 * i + 1]
                } else {
                    vec![i + 8]
                };
                PhysicalCoreInfo {
                    core_index: i as usize,
                    is_p_core: i < 8,
                    is_favored: i == 1 || i == 4,
                    scheduling_class: if i == 1 || i == 4 { 2 } else { u8::from(i < 8) },
                    efficiency_class: u8::from(i < 8),
                    affinity_mask: ids.iter().fold(0, |mask, lp| mask | (1 << lp)),
                    apic_ids: ids.clone(),
                    logical_processor_ids: ids,
                    group: 0,
                }
            })
            .collect(),
    };
    let microcode = MicrocodeAssessment {
        revision_hex: "0x00000125".into(),
        risk_level: MicrocodeRiskLevel::HighRiskPre0x129,
        spec_note: "Example microcode".into(),
    };
    s.cpu.info = Some(Box::new((topology.clone(), microcode.clone())));
    if index == 0 {
        return;
    }
    let fault = index == 2;
    let kind = WorkloadKind::WindowsSetupSimulation;
    let seconds = s
        .cpu
        .config
        .stages
        .iter()
        .find(|w| w.kind == kind)
        .unwrap()
        .duration_secs;
    let estimate = s.cpu.config.estimate_secs(&topology);
    let lap_secs = estimate / u64::from(s.cpu.config.loops.unwrap());
    let elapsed_secs = lap_secs - u64::from(seconds) + 14;
    let results = topology
        .cores
        .iter()
        .map(|c| {
            let id = c.core_index;
            let done = id < 8;
            CoreDegradationResult {
                core_index: id,
                is_p_core: c.is_p_core,
                is_favored: c.is_favored,
                apic_ids: c.apic_ids.clone(),
                peak_freq_mhz: done.then_some(if c.is_favored {
                    5900.
                } else {
                    5700. - id as f64 * 6.
                }),
                peak_perf_pct: done.then_some(if c.is_favored { 164. } else { 158. }),
                verified_blocks: if done { 284058 } else { 0 },
                whea_19_count: u64::from(fault && id == 1),
                checksum_errors: u64::from(fault && id == 4),
                verdict: if fault && matches!(id, 1 | 4) {
                    CoreHealthVerdict::Fail
                } else if done {
                    CoreHealthVerdict::Pass
                } else {
                    CoreHealthVerdict::Skipped
                },
                ..Default::default()
            }
        })
        .collect();
    let mut report = CpuDegradationReport {
        config: s.cpu.config.clone(),
        topology,
        microcode,
        started_at_utc: now - std::time::Duration::from_secs(lap_secs),
        ended_at_utc: now,
        actual_duration_secs: lap_secs as f64,
        whea_available: true,
        core_results: results,
        ..Default::default()
    };
    s.cpu.show_result = true;
    if fault {
        report.config.failure_policy = FailurePolicy::CompletePassAndMapCores;
        report.completed_loops = 1;
        report.stop_reason = "PassCompletedWithErrors".into();
        report.anomalies.push(DegradationAnomaly {
            timestamp_utc: report.started_at_utc + std::time::Duration::from_secs(elapsed_secs),
            elapsed_ms: elapsed_secs * 1000,
            loop_index: 1,
            physical_core: Some(1),
            apic_id: Some(2),
            workload: kind,
            kind: "WheaCorrected19".into(),
            detail: "WHEA-Logger 19 · ErrorType 9 · MCABank 1".into(),
            channel: Some("System".into()),
            event_record_id: Some(80531),
        });
        report.anomalies.push(DegradationAnomaly {
            timestamp_utc: report.started_at_utc + std::time::Duration::from_secs(elapsed_secs + 1),
            elapsed_ms: (elapsed_secs + 1) * 1000,
            loop_index: 1,
            physical_core: Some(4),
            apic_id: Some(8),
            workload: kind,
            kind: "ChecksumMismatch".into(),
            detail: "Block 121 CRC64 69A74C8FA67D1231 expected 69A74C8FA67D1230".into(),
            ..Default::default()
        });
        s.cpu.report = Some(Box::new(report));
    } else {
        s.job = Some(Job::CpuDiag);
        s.cpu.progress = Some(Box::new(CpuDegradationProgress {
            report,
            elapsed_ms: elapsed_secs * 1000,
            loop_index: 1,
            workload: kind,
            active_cores: vec![1, 4, 0, 2],
            stage_elapsed_ms: 14000,
            stage_total_secs: seconds,
            estimated_total_secs: estimate,
            package_temp_c: None,
        }));
    }
}
