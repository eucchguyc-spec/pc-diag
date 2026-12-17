//! The parent owns evidence and policy. Workers own only the calculation.
mod recorder;
#[cfg(test)]
mod tests;

use crate::isolation::{Group, Outcome, ResultRow};
use diag_model::*;
use diag_platform::cpu_topology::WheaMonitor;
use recorder::Recorder;
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const SAMPLE: Duration = Duration::from_millis(250);
const EVENTS: Duration = Duration::from_millis(500);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn selected(config: &CpuDegradationConfig, topology: &CpuTopologyMap) -> io::Result<Vec<usize>> {
    use std::collections::BTreeSet;
    config.validate()?;
    let cores = config.selected(topology);
    if cores.is_empty() {
        return Err(invalid(match config.core_selection {
            CoreSelectionPreset::FavoredPCoresOnly => "NoVerifiedFavoredCore",
            CoreSelectionPreset::AllECores => "NoECores",
            _ => "NoSelectedCores",
        }));
    }
    if config.core_selection == CoreSelectionPreset::CustomCores
        && config.selected_core_indices.len() != cores.len()
    {
        return Err(invalid("InvalidOrDuplicateCore"));
    }
    let mut bindings = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for c in &cores {
        if !ids.insert(c.core_index)
            || c.logical_processor_ids.is_empty()
            || c.logical_processor_ids.iter().any(|&i| {
                i >= usize::BITS
                    || c.affinity_mask & (1usize << i) == 0
                    || !bindings.insert((c.group, i))
            })
        {
            return Err(invalid("InvalidAffinity"));
        }
    }
    Ok(cores.into_iter().map(|c| c.core_index).collect())
}

pub fn run(
    config: CpuDegradationConfig,
    topology: CpuTopologyMap,
    microcode: MicrocodeAssessment,
    cancel: &AtomicBool,
    mut sample: impl FnMut() -> CpuDiagTelemetry,
    emit: impl FnMut(CpuDegradationProgress),
) -> io::Result<CpuDegradationReport> {
    run_checked(config, topology, microcode, cancel, || Ok(sample()), emit)
}

/// Keep an optional unsupported sensor distinct from losing contact with an
/// enabled watchdog. Both startup and subsequent ticks use the same policy.
pub fn run_checked(
    config: CpuDegradationConfig,
    topology: CpuTopologyMap,
    microcode: MicrocodeAssessment,
    cancel: &AtomicBool,
    sample: impl FnMut() -> io::Result<CpuDiagTelemetry>,
    emit: impl FnMut(CpuDegradationProgress),
) -> io::Result<CpuDegradationReport> {
    let targets = selected(&config, &topology)?;
    let mut recorder = Recorder::new(config, topology, microcode, &targets);
    let whea = match WheaMonitor::new(recorder.report.started_at_utc) {
        Ok(w) => Some(w),
        Err(e) => {
            recorder.log_error(e);
            None
        }
    };
    let mut monitor = Monitor {
        cancel,
        sample,
        emit,
        whea,
        last_events: None,
        last_sample: None,
    };
    plan(&mut recorder, |rec, stage, slots| {
        if let Err(e) = monitor.stage(rec, stage, slots) {
            rec.report.warnings.push(format!("Worker: {e}"));
            rec.stop("WorkerUnavailable");
        }
    });
    // Allow a final delivery interval for events reported just before the
    // workers finished. Do not hold up a cancellation or safety cutoff.
    if !recorder.stopped() && monitor.whea.is_some() {
        let end = Instant::now();
        while end.elapsed() < EVENTS && !cancel.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(20));
        }
    }
    monitor.events(&mut recorder);
    if cancel.load(Ordering::Acquire) {
        recorder.stop("Cancelled");
    }
    Ok(recorder.finish())
}

fn plan(
    rec: &mut Recorder,
    mut execute: impl FnMut(&mut Recorder, &WorkloadStageConfig, &[CpuAffinity]),
) {
    let cfg = rec.report.config.clone();
    let mut groups = vec![];
    for s in cfg.stages.iter().filter(|s| s.runnable()) {
        let slots = resolve_stage_affinities(&rec.report.topology, &cfg, s);
        if slots.is_empty() {
            rec.stop("InvalidAffinity");
            return;
        }
        if s.kind == WorkloadKind::PerCoreBoostSweep {
            for slot in slots {
                groups.push((s, vec![slot]));
            }
        } else {
            groups.push((s, slots));
        }
    }
    // Rotate setup across the selected physical cores when the requested
    // width covers only a subset. Do not change the other profiles' order.
    let deployment = groups
        .iter()
        .find(|(s, _)| s.kind == WorkloadKind::WindowsSetupSimulation)
        .map(|(s, _)| {
            let mut all = (*s).clone();
            all.kind = WorkloadKind::PerCoreBoostSweep;
            resolve_stage_affinities(&rec.report.topology, &cfg, &all)
        })
        .unwrap_or_default();
    let mut pass = 0u32;
    while cfg.loops.is_none_or(|limit| pass < limit) {
        if pass == u32::MAX {
            rec.stop("LoopLimit");
            break;
        }
        pass += 1;
        rec.loop_index = pass;
        for (stage, slots) in &groups {
            rec.workload = stage.kind;
            rec.mark();
            if stage.kind == WorkloadKind::WindowsSetupSimulation
                && pass > 1
                && deployment.len() > slots.len()
            {
                let start = (pass as usize - 1) * slots.len() % deployment.len();
                let batch: Vec<_> = deployment
                    .iter()
                    .cycle()
                    .skip(start)
                    .take(slots.len())
                    .copied()
                    .collect();
                execute(rec, stage, &batch);
            } else {
                execute(rec, stage, slots);
            }
            if rec.stopped() {
                return;
            }
        }
        // A custom plan can omit the sweep. On the first failed pass, cover
        // the remaining selected cores using the same failing workload.
        if rec.failed() && cfg.failure_policy == FailurePolicy::CompletePassAndMapCores {
            let first = rec.report.anomalies.first().map(|e| e.workload);
            if let Some((s, batch)) = groups.iter().find(|(s, _)| Some(s.kind) == first) {
                let mut sweep = (*s).clone();
                sweep.kind = WorkloadKind::PerCoreBoostSweep;
                let pending = resolve_stage_affinities(&rec.report.topology, &cfg, &sweep)
                    .into_iter()
                    .filter(|slot| {
                        rec.report.core_results.iter().any(|r| {
                            r.core_index == slot.core_index
                                && r.verdict == CoreHealthVerdict::Untested
                        })
                    })
                    .collect::<Vec<_>>();
                rec.workload = s.kind;
                rec.mark();
                for chunk in pending.chunks(batch.len()) {
                    execute(rec, s, chunk);
                    if rec.stopped() {
                        return;
                    }
                }
            }
        }
        rec.report.completed_loops = pass;
        if rec.failed() {
            rec.stop("PassCompletedWithErrors");
            break;
        }
    }
}

struct Monitor<'a, S, E> {
    cancel: &'a AtomicBool,
    sample: S,
    emit: E,
    whea: Option<WheaMonitor>,
    last_sample: Option<Instant>,
    last_events: Option<Instant>,
}
impl<S: FnMut() -> io::Result<CpuDiagTelemetry>, E: FnMut(CpuDegradationProgress)>
    Monitor<'_, S, E>
{
    fn events(&mut self, rec: &mut Recorder) {
        if let Some(whea) = &mut self.whea {
            let mut events = Vec::new();
            let result = whea.poll_into(&rec.report.topology, &mut events);
            for event in events {
                rec.anomaly(event);
            }
            if let Err(error) = result {
                rec.log_error(error);
                self.whea = None;
            }
        }
        self.last_events = Some(Instant::now());
    }

    fn tick(
        &mut self,
        rec: &mut Recorder,
        s: &WorkloadStageConfig,
        active: &[usize],
        start: Option<Instant>,
        force: bool,
    ) {
        if self.cancel.load(Ordering::Acquire) {
            rec.stop("Cancelled");
        }
        if rec.stopped() {
            return;
        }
        if self.last_events.is_none_or(|t| t.elapsed() >= EVENTS) {
            self.events(rec);
        }
        if !rec.stopped() && (force || self.last_sample.is_none_or(|t| t.elapsed() >= SAMPLE)) {
            self.last_sample = Some(Instant::now());
            let data = match (self.sample)() {
                Ok(data) => data,
                Err(e) => {
                    rec.stop(if self.cancel.load(Ordering::Acquire) {
                        "Cancelled"
                    } else if e.kind() == io::ErrorKind::TimedOut {
                        "CpuTelemetryTimeout"
                    } else {
                        "CpuTelemetryUnavailable"
                    });
                    rec.report.warnings.push(format!("CPU:Telemetry:{e}"));
                    return;
                }
            };
            rec.telemetry(&data, active);
            if self.cancel.load(Ordering::Acquire) {
                rec.stop("Cancelled");
            }
            (self.emit)(CpuDegradationProgress {
                report: rec.report.clone(),
                loop_index: rec.loop_index,
                workload: s.kind,
                active_cores: active.to_vec(),
                elapsed_ms: rec.elapsed_ms(),
                stage_elapsed_ms: start.map_or(0, |t| t.elapsed().as_millis() as u64),
                stage_total_secs: s.duration_secs,
                package_temp_c: data.pkg_temp_c,
                estimated_total_secs: rec.report.config.estimate_secs(&rec.report.topology),
            });
        }
    }

    fn stage(
        &mut self,
        rec: &mut Recorder,
        s: &WorkloadStageConfig,
        targets: &[CpuAffinity],
    ) -> io::Result<()> {
        self.tick(rec, s, &[], None, true);
        if rec.stopped() {
            return Ok(());
        }
        let mut group = Group::new()?;
        let queued = Instant::now();
        for &target in targets {
            self.tick(rec, s, &[], None, false);
            if rec.stopped() {
                return Ok(());
            }
            group.add(
                target,
                s,
                rec.report.config.failure_policy == FailurePolicy::StopOnFirstError,
            )?;
        }
        let mut start = None;
        let mut stopping = None::<Instant>;
        let mut active = Vec::new();
        loop {
            group.heartbeat();
            for result in group.reap()? {
                rec.worker(result);
            }
            if group.done() {
                break;
            }
            if start.is_none() && !rec.stopped() {
                if group.ready() {
                    // Recheck temperature immediately before releasing the start gate.
                    self.tick(rec, s, &[], None, true);
                    if !rec.stopped() {
                        start = Some(Instant::now());
                        group.start();
                    }
                } else if queued.elapsed() >= Duration::from_secs(30) {
                    rec.stop("StartupTimeout");
                }
            }
            if start.is_some() {
                group.active(&mut active);
            }
            if rec.stopped() {
                group.stop();
            }
            self.tick(rec, s, &active, start, false);
            if start
                .is_some_and(|t| t.elapsed() > Duration::from_secs(u64::from(s.duration_secs) + 5))
            {
                rec.stop("WorkerTimeout");
            }
            if rec.stopped() {
                group.stop();
                if stopping.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(2) {
                    rec.report.warnings.push("Worker:ForcedShutdown".into());
                    break;
                }
            }
            thread::sleep(Duration::from_millis(8));
        }
        self.events(rec);
        if self.cancel.load(Ordering::Acquire) {
            rec.stop("Cancelled");
        }
        Ok(())
    }
}
