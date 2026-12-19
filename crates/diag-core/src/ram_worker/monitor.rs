//! Detect memory pressure on a dedicated 500 ms timer. A blocked PDH provider
//! or Event Log RPC must not delay an emergency stop. Hardware temperatures
//! are asynchronous hints from an existing session, never a reason to open one.
use super::Signals;
use crate::{DiagController, DiagEvent};
use chrono::{DateTime, Utc};
use crossbeam_channel::{Receiver, RecvTimeoutError, bounded};
use diag_model::{
    CpuTopologyMap, KernelSensorSnapshot, RamTestConfig, RamTestReport, ThermalWarningEvent,
};
use diag_platform::{
    cpu_topology::WheaMonitor,
    ram::{MemoryStatus, PagingMonitor, memory_status},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(500);
// Manual requests are issued at least every other tick when polling is
// available. A delayed provider must not keep a stale reading on screen.
const TEMPERATURE_TTL: Duration = Duration::from_secs(3);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub(super) struct Health {
    current: BTreeMap<String, f32>,
    latched: BTreeSet<String>,
    thermal: Vec<ThermalWarningEvent>,
    watchdog: Vec<String>,
    whea: Option<u64>,
    saw_whea19: bool,
    warnings: BTreeSet<&'static str>,
}

impl Health {
    fn invalidate_temperature(&mut self) {
        if !self.current.is_empty() {
            self.current.clear();
            self.warnings.insert("RAM:TemperatureInterrupted");
        }
        // Keep the warning history and the latch. Only an observed drop
        // below the re-arm threshold is evidence that the sensor cooled.
    }

    pub(super) fn copy_to(&self, report: &mut RamTestReport) {
        report.whea19_delta_count = self.whea;
        report.suspected_cpu_or_imc_flag = self.saw_whea19
            || self.whea.is_some_and(|n| n > 0)
            || report.l1_self_check_failures != 0;
        report.latest_temperatures.clone_from(&self.current);
        report.thermal_warnings.clone_from(&self.thermal);
        for row in &self.watchdog {
            if !report.watchdog_events.contains(row) {
                report.watchdog_events.push(row.clone());
            }
        }
        for warning in &self.warnings {
            if !report.warnings.iter().any(|s| s == warning) {
                report.warnings.push((*warning).into());
            }
        }
    }

    fn pressure_event(&mut self, name: &str, details: String, stop: bool) {
        // Bound long-run warnings while reserving room for the abort reason.
        if self.watchdog.len() < 63 || (stop && self.watchdog.len() < 64) {
            let prefix = if stop {
                "WatchdogAbort"
            } else {
                "WatchdogWarning"
            };
            self.watchdog.push(format!("{prefix}:{name} {details}"));
        }
    }

    fn temperature(&mut self, s: &KernelSensorSnapshot, limit: f32) {
        if !s.status.is_active() {
            self.invalidate_temperature();
            return;
        }
        let mut readings = BTreeMap::<String, f32>::new();
        for (i, t) in s.dimm_temps.iter().enumerate() {
            if !t.celsius.is_finite() {
                continue;
            }
            let name = if t.label.trim().is_empty() || readings.contains_key(&t.label) {
                format!("DIMM #{}", i + 1)
            } else {
                t.label.clone()
            };
            readings.insert(name, t.celsius);
        }
        if readings.is_empty() {
            // This is a system temperature fallback, not a DIMM measurement.
            let peak = s
                .board_temps
                .iter()
                .chain(&s.cpu_core_temps)
                .map(|t| t.celsius)
                .chain(s.cpu_package_temp_c)
                .chain(s.cpu_max_core_temp_c)
                .filter(|t| t.is_finite())
                .reduce(f32::max);
            if let Some(peak) = peak {
                readings.insert("System maximum (CPU / board)".into(), peak);
            }
        }
        if readings.is_empty() {
            self.invalidate_temperature();
            return;
        }
        for (name, &temp) in &readings {
            if temp < limit - 3.0 {
                self.latched.remove(name);
            } else if temp >= limit && self.latched.insert(name.clone()) {
                if self.thermal.len() < 512 {
                    self.thermal.push(ThermalWarningEvent {
                        timestamp_utc: s.sampled_at_utc,
                        sensor_name: name.clone(),
                        temp_c: temp,
                        message: format!("Warning: temperature reached {limit:.1} °C"),
                    });
                } else {
                    self.warnings.insert("RAM:ThermalHistoryLimit");
                }
            }
        }
        self.current = readings;
    }
}

#[derive(Default)]
struct Pressure {
    missing: u8,
    low: bool,
    surge: bool,
    sustained_commit: u8,
    paging: bool,
    sustained_paging: u8,
}

impl Pressure {
    /// The test's own cumulative commit does not count as unrelated growth.
    /// These are conservative policy thresholds, not hardware error codes.
    fn tick(
        &mut self,
        health: &mut Health,
        baseline: MemoryStatus,
        allocated: u64,
        now: Option<MemoryStatus>,
        page_rate: Option<f64>,
    ) -> bool {
        let Some(now) = now else {
            self.missing = self.missing.saturating_add(1);
            if self.missing == 1 || self.missing == 3 {
                health.pressure_event(
                    "GetPerformanceInfo",
                    format!("consecutive_failures={}", self.missing),
                    self.missing == 3,
                );
            }
            return self.missing >= 3;
        };
        self.missing = 0;
        let free = now.available_mib;
        let headroom = now.commit_limit_mib.saturating_sub(now.commit_mib);
        let growth = now
            .commit_mib
            .saturating_sub(baseline.commit_mib.saturating_add(allocated));
        let low = free < 2048 || headroom < 1024;
        let details = || {
            format!(
                "available={free} MiB commit_headroom={headroom} MiB external_growth={growth} MiB"
            )
        };
        if low && !self.low {
            health.pressure_event("LowMemory", details(), false)
        }
        self.low = low;
        if free < 1024 || headroom < 512 {
            health.pressure_event("CriticalMemory", details(), true);
            return true;
        }
        let surge = growth >= 1024;
        if surge && !self.surge {
            health.pressure_event("CommitSurge", details(), false)
        }
        self.surge = surge;
        if surge && (free < 2048 || headroom < 2048) {
            self.sustained_commit = self.sustained_commit.saturating_add(1);
            if self.sustained_commit >= 2 {
                health.pressure_event("CommitSurge", details(), true);
                return true;
            }
        } else {
            self.sustained_commit = 0;
        }

        // Only count distinct hard-page-read intervals. A slow reader must
        // never make a single spike look like several consecutive samples.
        if let Some(rate) = page_rate {
            let high = rate >= 512.;
            if high && !self.paging {
                health.pressure_event("PageReads", format!("{rate:.0}/s"), false);
            }
            self.paging = high;
            if rate >= 2048. || (high && low) {
                self.sustained_paging = self.sustained_paging.saturating_add(1);
                if self.sustained_paging >= 3 {
                    health.pressure_event("SustainedPageReads", format!("{rate:.0}/s"), true);
                    return true;
                }
            } else {
                self.sustained_paging = 0;
            }
        }
        false
    }
}

#[derive(Default)]
struct Reading {
    whea: Option<u64>,
    saw_whea19: bool,
    rate: Option<f64>,
    paging_unavailable: bool,
    whea_unavailable: bool,
}

impl Reading {
    fn publish(&mut self, h: &mut Health) -> Option<f64> {
        h.whea = self.whea;
        h.saw_whea19 |= self.saw_whea19;
        if self.paging_unavailable {
            h.warnings.insert("RAM:PageReadsUnavailable");
        }
        if self.whea_unavailable {
            h.warnings.insert("RAM:WHEA19Unavailable");
        }
        self.rate.take()
    }
}

/// Both native objects are created and dropped on this thread. The existing
/// WHEA monitor selects events from the test start, checks the full timestamp,
/// and deduplicates record IDs. No APIC owner is needed for a system count.
fn observe(start: DateTime<Utc>, wake: Receiver<()>, out: Arc<Mutex<Reading>>) {
    let mut wake_result = Ok(());
    let mut event_log = WheaMonitor::new(start).ok();
    let mut paging = PagingMonitor::new();
    let mut last = Instant::now();
    let mut count = 0u64;
    let topology = CpuTopologyMap::default();
    let mut records = vec![];
    loop {
        records.clear();
        if let Some(log) = &mut event_log
            && log.poll_into(&topology, &mut records).is_err()
        {
            event_log = None;
        }
        count = count.saturating_add(
            records
                .iter()
                .filter(|e| e.kind == "WheaCorrected19")
                .count() as u64,
        );
        let rate = if last.elapsed() >= TICK {
            last = Instant::now();
            Some(paging.sample())
        } else {
            None
        };
        {
            let mut state = lock(&out);
            state.whea = event_log.as_ref().map(|_| count);
            state.whea_unavailable = event_log.is_none();
            state.saw_whea19 = count > 0;
            if let Some(v) = rate {
                state.rate = v;
                state.paging_unavailable = v.is_none();
            }
        }
        if wake_result == Err(RecvTimeoutError::Disconnected) {
            break;
        }
        wake_result = wake.recv_timeout(TICK.saturating_sub(last.elapsed()));
    }
}

#[derive(Default)]
struct Temperatures {
    source: Option<Receiver<DiagEvent>>,
    generation: Option<u64>,
    pending: bool,
    received: Option<Instant>,
}

impl Temperatures {
    fn update_session(&mut self, generation: Option<u64>, live: &Mutex<Health>) {
        if self.generation != generation {
            // Re-subscribing discards samples queued before a stop/restart,
            // even when both sessions have the same driver status.
            *self = Self {
                generation,
                ..Self::default()
            };
            lock(live).invalidate_temperature();
        }
    }

    fn expire(&mut self, now: Instant, live: &Mutex<Health>) {
        if self
            .received
            .is_some_and(|at| now.saturating_duration_since(at) >= TEMPERATURE_TTL)
        {
            self.received = None;
            lock(live).invalidate_temperature();
        }
    }

    fn sample(
        &mut self,
        controller: &DiagController,
        live: &Mutex<Health>,
        limit: f32,
        final_tick: bool,
    ) {
        let (generation, status) = controller.sensors.identity();
        self.update_session(status.is_active().then_some(generation), live);
        if !status.is_active() {
            return;
        }
        let source = self
            .source
            .get_or_insert_with(|| controller.kernel_sensor_events());
        let mut fresh = false;
        for event in source.try_iter().take(32) {
            match event {
                DiagEvent::KernelSensorSample(sample) => {
                    self.pending = false;
                    if sample.status != status {
                        continue;
                    }
                    fresh = true;
                    self.received = Some(Instant::now());
                    lock(live).temperature(&sample, limit);
                }
                DiagEvent::KernelSensorStatusChanged(s) if !s.is_active() => self.pending = false,
                _ => {}
            }
        }
        if controller.sensors.identity().0 != generation {
            self.update_session(None, live);
            return;
        }
        self.expire(Instant::now(), live);
        if !fresh && !self.pending && !final_tick {
            self.pending = controller.request_kernel_sensor_poll().is_ok();
        }
    }
}

pub(super) fn monitor(
    controller: &DiagController,
    start: DateTime<Utc>,
    cfg: &RamTestConfig,
    baseline: MemoryStatus,
    signals: &Signals,
    shutdown: Receiver<()>,
    live: &Mutex<Health>,
) {
    let mut pressure = Pressure::default();
    let reading = Arc::new(Mutex::new(Reading::default()));
    let observer = reading.clone();
    let (pulse, wake) = bounded(1);
    let (done, finished) = bounded(1);
    let native = thread::Builder::new()
        .name("diag-ram-observer".into())
        .spawn(move || {
            observe(start, wake, observer);
            let _ = done.send(());
        });
    let mut thermal = Temperatures::default();
    let mut errors = 0;
    let mut next = Instant::now() + TICK;
    thermal.sample(controller, live, cfg.thermal_warn_c, false);
    while shutdown.recv_timeout(next.saturating_duration_since(Instant::now()))
        == Err(RecvTimeoutError::Timeout)
    {
        next += TICK;
        let now = memory_status().ok();
        let allocated = signals.allocated_mib.load(Ordering::Acquire);
        let observed = signals.errors.load(Ordering::Acquire);
        if observed != errors {
            errors = observed;
            let _ = pulse.try_send(());
        }
        let stop = {
            let mut h = lock(live);
            let rate = lock(&reading).publish(&mut h);
            pressure.tick(&mut h, baseline, allocated, now, rate)
        };
        if stop {
            signals.abort.store(true, Ordering::Release);
            break;
        }
        thermal.sample(controller, live, cfg.thermal_warn_c, false);
        if next <= Instant::now() {
            next = Instant::now() + TICK;
        }
    }
    // Disconnect requests one final drain, including tests shorter than a
    // watchdog interval. A stalled OS query retains no access to test memory.
    drop(pulse);
    let complete = finished.recv_timeout(TICK).is_ok();
    if complete && let Ok(native) = native {
        let _ = native.join();
    }
    thermal.sample(controller, live, cfg.thermal_warn_c, true);
    let mut h = lock(live);
    lock(&reading).publish(&mut h);
    if !complete {
        h.whea = None;
        h.warnings.insert("RAM:TelemetryUnavailable");
    }
    if h.current.is_empty() {
        h.warnings.insert("RAM:TemperatureUnavailable");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::{PawnioStatus, TempReading};
    fn dimms(temps: &[f32]) -> KernelSensorSnapshot {
        KernelSensorSnapshot {
            status: PawnioStatus::ActiveAttached,
            cpu_package_temp_c: Some(99.0),
            dimm_temps: temps
                .iter()
                .enumerate()
                .map(|(i, &celsius)| TempReading {
                    label: format!("DIMM #{i}"),
                    celsius,
                })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn lost_or_empty_telemetry_cannot_leave_current_values_or_rearm_a_hot_dimm() {
        let mut h = Health::default();
        let hot = dimms(&[96.]);
        h.temperature(&hot, 95.);
        for unavailable in [
            KernelSensorSnapshot {
                status: PawnioStatus::ActiveAttached,
                ..Default::default()
            },
            KernelSensorSnapshot {
                status: PawnioStatus::Disabled,
                ..hot.clone()
            },
        ] {
            h.temperature(&unavailable, 95.);
            let mut report = RamTestReport::default();
            h.copy_to(&mut report);
            assert!(report.latest_temperatures.is_empty());
            assert_eq!(report.warnings, ["RAM:TemperatureInterrupted"]);
            assert_eq!(report.total_errors, 0);
            h.temperature(&hot, 95.);
            assert_eq!(h.thermal.len(), 1);
        }
        h.temperature(&dimms(&[91.]), 95.);
        h.temperature(&hot, 95.);
        assert_eq!(h.thermal.len(), 2);
    }

    #[test]
    fn stalled_and_restarted_sessions_clear_only_live_sensor_state() {
        let live = Mutex::new(Health::default());
        let mut input = Temperatures::default();
        input.update_session(Some(1), &live);
        let start = Instant::now();
        input.received = Some(start);
        input.pending = true;
        lock(&live).temperature(&dimms(&[95.]), 95.);
        input.expire(start + TICK, &live);
        assert_eq!(lock(&live).current.len(), 1);
        input.expire(start + TEMPERATURE_TTL, &live);
        assert!(lock(&live).current.is_empty());
        assert!(input.pending); // Never queue more requests behind a stalled provider.
        let (tx, rx) = bounded(1);
        input.source = Some(rx);
        lock(&live).temperature(&dimms(&[92.]), 95.);
        input.update_session(Some(3), &live);
        assert!(tx.try_send(DiagEvent::Done).is_err());
        assert!(!input.pending);
        assert!(lock(&live).current.is_empty());
        assert_eq!(lock(&live).thermal.len(), 1);
    }

    #[test]
    fn thermal_hysteresis_rearms_strictly_below_92_without_counting_errors() {
        let mut h = Health::default();
        for t in [90., 95., 96., 93., 95., 91., 95.] {
            h.temperature(&dimms(&[t]), 95.);
        }
        let mut report = RamTestReport::default();
        h.copy_to(&mut report);
        assert_eq!(report.thermal_warnings.len(), 2);
        assert_eq!(report.total_errors, 0);
        assert_eq!(report.latest_temperatures["DIMM #0"], 95.);
        h.temperature(&dimms(&[92., 97.]), 95.);
        h.temperature(&dimms(&[95., 99.]), 95.);
        assert_eq!(h.thermal.len(), 3);
        assert_eq!(h.thermal[2].sensor_name, "DIMM #1");
        h.temperature(&dimms(&[f32::NAN]), 95.);
        assert_eq!(h.thermal.len(), 4);
        assert_eq!(h.thermal[3].temp_c, 99.);
        assert!(h.thermal[3].sensor_name.starts_with("System maximum"));
    }

    const BASE: MemoryStatus = MemoryStatus {
        available_mib: 10240,
        commit_mib: 8192,
        commit_limit_mib: 24576,
    };
    #[test]
    fn immediate_memory_abort_or_sustained_unavailable_telemetry() {
        let mut h = Health::default();
        let mut guard = Pressure::default();
        assert!(!guard.tick(
            &mut h,
            BASE,
            0,
            Some(MemoryStatus {
                available_mib: 1024,
                ..BASE
            }),
            None
        ));
        assert!(guard.tick(
            &mut h,
            BASE,
            0,
            Some(MemoryStatus {
                available_mib: 1023,
                ..BASE
            }),
            None
        ));
        assert!(h.watchdog.first().unwrap().starts_with("WatchdogWarning"));
        assert!(h.watchdog.last().unwrap().starts_with("WatchdogAbort"));
        assert!(guard.tick(
            &mut h,
            BASE,
            0,
            Some(MemoryStatus {
                commit_mib: BASE.commit_limit_mib - 511,
                ..BASE
            }),
            None
        ));
        for i in 1..=3 {
            assert_eq!(guard.tick(&mut h, BASE, 0, None, None), i == 3);
        }
    }

    #[test]
    fn distinguish_own_commit_from_pressure_and_only_count_fresh_page_rates() {
        let mut h = Health::default();
        let mut guard = Pressure::default();
        let own = MemoryStatus {
            commit_mib: BASE.commit_mib + 8192,
            available_mib: 2048,
            ..BASE
        };
        assert!(!guard.tick(&mut h, BASE, 8192, Some(own), None));
        assert!(h.watchdog.is_empty());
        let surge = MemoryStatus {
            commit_mib: own.commit_mib + 1200,
            available_mib: 1500,
            ..BASE
        };
        assert!(!guard.tick(&mut h, BASE, 8192, Some(surge), None));
        assert!(guard.tick(&mut h, BASE, 8192, Some(surge), None));
        let mut reading = Reading {
            rate: Some(2048.0),
            ..Default::default()
        };
        let sample = reading.publish(&mut h);
        assert!(!guard.tick(&mut h, BASE, 0, Some(BASE), sample));
        for _ in 0..5 {
            let sample = reading.publish(&mut h);
            assert!(sample.is_none());
            assert!(!guard.tick(&mut h, BASE, 0, Some(BASE), sample));
        }
        assert!(!guard.tick(&mut h, BASE, 0, Some(BASE), Some(3000.0)));
        assert!(guard.tick(&mut h, BASE, 0, Some(BASE), Some(3000.0)));
    }
    #[test]
    fn whea_and_l1_are_independent_evidence_and_never_add_ram_errors() {
        let mut h = Health::default();
        let mut report = RamTestReport {
            warnings: vec!["Existing".to_owned()],
            ..Default::default()
        };
        h.copy_to(&mut report);
        assert_eq!(report.whea19_delta_count, None);
        assert!(!report.suspected_cpu_or_imc_flag);
        report.l1_self_check_failures = 1;
        h.copy_to(&mut report);
        assert!(report.suspected_cpu_or_imc_flag);
        report.l1_self_check_failures = 0;
        let mut observed = Reading {
            whea: Some(2),
            saw_whea19: true,
            ..Default::default()
        };
        observed.publish(&mut h);
        h.copy_to(&mut report);
        assert_eq!(report.whea19_delta_count, Some(2));
        assert!(report.suspected_cpu_or_imc_flag);
        observed.whea = None;
        observed.whea_unavailable = true;
        observed.publish(&mut h);
        for _ in 0..2 {
            h.copy_to(&mut report);
        }
        assert_eq!(report.whea19_delta_count, None);
        assert!(report.suspected_cpu_or_imc_flag);
        assert_eq!(report.total_errors, 0);
        assert_eq!(report.warnings, ["Existing", "RAM:WHEA19Unavailable"]);
    }
}
