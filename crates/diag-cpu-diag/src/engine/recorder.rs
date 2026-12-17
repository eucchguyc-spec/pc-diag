use super::*;
use chrono::{DateTime, Utc};
use std::time::SystemTime;
pub(super) struct Recorder {
    pub report: CpuDegradationReport,
    pub loop_index: u32,
    pub workload: WorkloadKind,
    start: Instant,
    stages: std::collections::VecDeque<(DateTime<Utc>, u32, WorkloadKind)>,
    monitored: bool,
}

impl Recorder {
    pub fn new(
        config: CpuDegradationConfig,
        topology: CpuTopologyMap,
        microcode: MicrocodeAssessment,
        targets: &[usize],
    ) -> Self {
        let core_results = topology
            .cores
            .iter()
            .map(|core| CoreDegradationResult {
                core_index: core.core_index,
                is_p_core: core.is_p_core,
                is_favored: core.is_favored,
                apic_ids: core.apic_ids.clone(),
                verdict: if targets.contains(&core.core_index) {
                    CoreHealthVerdict::Untested
                } else {
                    CoreHealthVerdict::Skipped
                },
                ..Default::default()
            })
            .collect();
        let mut tags = vec![];
        if microcode.risk_level == MicrocodeRiskLevel::HighRiskPre0x129 {
            tags.push(DiagnosticTag::OutdatedCpuMicrocode);
        }
        let report = CpuDegradationReport {
            config,
            topology,
            microcode,
            core_results,
            tags,
            whea_available: true,
            started_at_utc: SystemTime::now().into(),
            ..Default::default()
        };
        Self {
            report,
            start: Instant::now(),
            loop_index: 1,
            workload: WorkloadKind::PerCoreBoostSweep,
            stages: Default::default(),
            monitored: false,
        }
    }
    pub fn elapsed_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    pub fn failed(&self) -> bool {
        !self.report.anomalies.is_empty()
    }
    pub fn stopped(&self) -> bool {
        !self.report.stop_reason.is_empty()
    }
    pub fn stop(&mut self, reason: &str) {
        if !self.stopped() {
            self.report.stop_reason = reason.into();
        }
    }
    pub fn mark(&mut self) {
        self.stages
            .push_back((SystemTime::now().into(), self.loop_index, self.workload));
        if self.stages.len() > 128 {
            self.stages.pop_front();
        }
    }
    fn tag(&mut self, t: DiagnosticTag) {
        if !self.report.tags.contains(&t) {
            self.report.tags.push(t)
        }
    }
    pub fn log_error(&mut self, e: io::Error) {
        self.report.whea_available = false;
        self.report.warnings.push(format!("WHEA:Unavailable:{e}"));
    }

    pub fn telemetry(&mut self, data: &CpuDiagTelemetry, active: &[usize]) {
        if let Some(t) = data
            .pkg_temp_c
            .filter(|t| (1.0..=135.).contains(t) && *t != 127.)
        {
            self.monitored = true;
            self.report.peak_pkg_temp_c = Some(self.report.peak_pkg_temp_c.map_or(t, |p| p.max(t)));
            if t >= self.report.config.pkg_temp_limit_c as f32 {
                self.tag(DiagnosticTag::CpuThermalLimit);
                self.stop("PackageTemperatureLimit");
            }
        } else if self.monitored {
            // Do not continue after losing a previously available safety input.
            self.stop("PackageTemperatureLost");
        }
        for row in &mut self.report.core_results {
            if !active.contains(&row.core_index) {
                continue;
            }
            if let Some(p) = data.cores.iter().find(|x| x.core_index == row.core_index) {
                if let Some(v) = p.freq_mhz.filter(|v| v.is_finite() && *v > 0.) {
                    row.peak_freq_mhz = Some(row.peak_freq_mhz.map_or(v, |x| x.max(v)));
                }
                if let Some(v) = p.perf_pct.filter(|v| v.is_finite() && *v >= 0.) {
                    row.peak_perf_pct = Some(row.peak_perf_pct.map_or(v, |x| x.max(v)));
                }
                if let Some(v) = p.ratio.filter(|v| v.is_finite() && *v > 0.) {
                    row.peak_ratio = Some(row.peak_ratio.map_or(v, |x| x.max(v)));
                }
                row.thermal_throttled |= p.thermal_throttled;
            }
        }
    }
    pub fn anomaly(&mut self, mut e: DegradationAnomaly) {
        e.loop_index = self.loop_index;
        e.workload = self.workload;
        if e.kind.starts_with("Whea") {
            if e.timestamp_utc < self.report.started_at_utc {
                return;
            }
            e.elapsed_ms = (e.timestamp_utc - self.report.started_at_utc)
                .num_milliseconds()
                .max(0) as u64;
            if let Some((_, lap, work)) = self
                .stages
                .iter()
                .rev()
                .find(|(t, _, _)| *t <= e.timestamp_utc)
            {
                e.workload = *work;
                e.loop_index = *lap;
            }
            self.tag(DiagnosticTag::WheaHardwareError);
        } else {
            e.elapsed_ms = self.elapsed_ms();
            e.timestamp_utc = SystemTime::now().into();
            self.tag(DiagnosticTag::CpuComputationError);
        }
        if let Some(row) = self
            .report
            .core_results
            .iter_mut()
            .find(|c| Some(c.core_index) == e.physical_core)
        {
            row.verdict = CoreHealthVerdict::Fail;
            let counter = match e.kind.as_str() {
                "WheaCorrected19" => &mut row.whea_19_count,
                "WheaFatal18" => &mut row.whea_18_count,
                "ThreadHardwareException" => &mut row.exceptions_caught,
                _ => &mut row.checksum_errors,
            };
            *counter = counter.saturating_add(1);
        }
        if self.report.config.failure_policy == FailurePolicy::StopOnFirstError {
            self.stop(&e.kind);
        }
        if self.report.anomalies.len() < 4096 {
            self.report.anomalies.push(e);
        } else {
            self.stop("EvidenceLimit");
        }
    }
    pub fn worker(&mut self, result: ResultRow) {
        let core = result.affinity.core_index;
        if let Some(row) = self
            .report
            .core_results
            .iter_mut()
            .find(|r| r.core_index == core)
        {
            row.verified_blocks = row.verified_blocks.saturating_add(result.blocks);
            if result.outcome == Outcome::Completed
                && result.blocks > 0
                && row.verdict == CoreHealthVerdict::Untested
            {
                row.verdict = CoreHealthVerdict::Pass;
            }
        }
        let (kind, detail) = match result.outcome {
            Outcome::Completed | Outcome::Cancelled => return,
            Outcome::Unavailable(reason) => {
                self.report.warnings.push(format!("Core {core}: {reason}"));
                self.stop("WorkerUnavailable");
                return;
            }
            Outcome::Mismatch { expected, actual } => (
                "ChecksumMismatch",
                format!(
                    "Block {} CRC64 {actual:016X} expected {expected:016X}",
                    result.blocks + 1
                ),
            ),
            Outcome::Exception(code) => (
                "ThreadHardwareException",
                format!("Worker NTSTATUS 0x{code:08X}"),
            ),
        };
        self.anomaly(DegradationAnomaly {
            kind: kind.into(),
            detail,
            physical_core: Some(core),
            apic_id: result.affinity.apic_id,
            ..Default::default()
        });
    }
    pub fn finish(mut self) -> CpuDegradationReport {
        if !self.monitored {
            self.report
                .warnings
                .push("PackageTemperature:Unavailable".into());
        }
        if self.report.core_results.iter().any(|r| r.thermal_throttled) {
            self.tag(DiagnosticTag::ThrottleActive);
        }
        if !self.stopped() {
            let reason = if self.failed() {
                "PassCompletedWithErrors"
            } else if !self.report.whea_available {
                "CompletedWheaUnavailable"
            } else if self
                .report
                .core_results
                .iter()
                .any(|c| c.verdict == CoreHealthVerdict::Untested)
            {
                "IncompleteCoverage"
            } else {
                "Completed"
            };
            self.stop(reason);
        }
        self.report.overall_passed = self.report.stop_reason == "Completed"
            && !self.failed()
            && self.report.completed_loops > 0;
        self.report.ended_at_utc = SystemTime::now().into();
        self.report.actual_duration_secs = self.start.elapsed().as_secs_f64();
        self.report
    }
}
