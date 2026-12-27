//! CPU diagnostics share a controller-scoped topology and last completed report.
//! Worker entry points live in the isolated workload crate.
use crate::{
    DiagController, DiagEvent, TaskHandle, heavy::HeavyLease, sensor_tree::DiagnosticCounters,
};
use diag_model::{CpuDegradationConfig, CpuDegradationReport, CpuTopologyMap, SystemSnapshot};
use std::{
    io,
    sync::{Arc, Mutex, atomic::Ordering},
};

#[derive(Debug, Default)]
pub(crate) struct CpuState {
    topology: Mutex<Option<CpuTopologyMap>>,
    last: Mutex<Option<Arc<CpuDegradationReport>>>,
}
impl CpuState {
    fn remember(&self, map: &CpuTopologyMap) {
        *self.topology.lock().unwrap_or_else(|e| e.into_inner()) = Some(map.clone());
    }
    pub(crate) fn attach(&self, mut snapshot: SystemSnapshot) -> SystemSnapshot {
        let previous = self.last.lock().unwrap_or_else(|e| e.into_inner()).clone();
        snapshot.last_cpu_degradation = previous.as_deref().cloned();
        snapshot
    }
}

impl DiagController {
    pub fn load_cpu_topology(&self) -> io::Result<TaskHandle> {
        let state = self.cpu.clone();
        TaskHandle::start("diag-cpu-topology", move |cancel, _| {
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            let pair = diag_platform::cpu_topology::detect()?;
            state.remember(&pair.0);
            Ok(DiagEvent::CpuTopology(Box::new(pair)))
        })
    }

    /// Zero represents unbounded duration or an unavailable selection.
    pub fn estimate_degradation_duration_secs(&self, config: &CpuDegradationConfig) -> u64 {
        if let Some(map) = self
            .cpu
            .topology
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return config.estimate_secs(map);
        }
        let Ok((map, _)) = diag_platform::cpu_topology::detect() else {
            return 0;
        };
        self.cpu.remember(&map);
        config.estimate_secs(&map)
    }

    pub fn start_cpu_degradation_test(
        &self,
        config: CpuDegradationConfig,
    ) -> io::Result<TaskHandle> {
        self.config.validate()?;
        config.validate()?;
        let guard = HeavyLease::cpu()?;
        let state = self.cpu.clone();
        let sensors = self.sensors.clone();
        let tab = diag_model::NavTab::CpuDegradation;
        self.start_test_job(tab, "diag-cpu-test", move |cancel, tx| {
            let _guard = guard;
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            let (map, microcode) = diag_platform::cpu_topology::detect()?;
            state.remember(&map);
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            let pdh = DiagnosticCounters::new(&map);
            let layout = Arc::new(map.clone());
            let report = diag_cpu_diag::run_checked(
                config,
                map,
                microcode,
                cancel,
                || {
                    sensors
                        .cpu_sample(&layout)
                        .map(|hardware| pdh.sample(hardware))
                },
                |progress| {
                    // An inactive front end must not build up repeated copies
                    // of large reports. The terminal report is never dropped.
                    if tx.len() < 3 {
                        let _ = tx.send(DiagEvent::CpuProgress(Box::new(progress)));
                    }
                },
            )?;
            *state.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(report.clone()));
            Ok(DiagEvent::CpuReport(Box::new(report)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_retain_cpu_evidence_only_for_this_controller() {
        let state = CpuState::default();
        let snap = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 14, None);
        assert!(state.attach(snap.clone()).last_cpu_degradation.is_none());
        let r = CpuDegradationReport {
            stop_reason: "Cancelled".into(),
            ..Default::default()
        };
        *state.last.lock().unwrap() = Some(Arc::new(r.clone()));
        assert_eq!(state.attach(snap.clone()).last_cpu_degradation, Some(r));
        assert!(
            CpuState::default()
                .attach(snap)
                .last_cpu_degradation
                .is_none()
        );
    }
}
