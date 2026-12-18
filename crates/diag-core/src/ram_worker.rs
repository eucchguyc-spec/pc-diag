//! Bounded in-process RAM testing. One independent owner per allocation.
//! Never infer a DRAM row, DIMM or physical address from a virtual offset.
mod monitor;
mod patterns;
mod stats;
#[cfg(test)]
mod tests;

use crate::{DiagController, cache_ops::Path as CachePath};
use diag_model::{
    CacheBypassMode as Cache, CpuSchedulingMode as Schedule, PatternStat, RamPatternId,
    RamProgress, RamTestConfig, RamTestReport, RamTestResult as ResultKind,
};
use diag_platform::ram::{self, Chunk, Cpu, MemoryStatus};
use monitor::Health;
use stats::{Meter, Stats};
use std::{
    io,
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
const MIB: u64 = 1 << 20;
const CHUNK_MIB: u64 = 64;

/// A soft request can only lower the physical and system commit budgets.
pub fn safe_mib(request: Option<u64>, m: MemoryStatus) -> u64 {
    request
        .unwrap_or(u64::MAX)
        .min(m.available_mib.saturating_mul(4) / 5)
        .min(m.available_mib.saturating_sub(2048))
        .min(
            m.commit_limit_mib
                .saturating_sub(m.commit_mib)
                .saturating_sub(1024),
        )
}

#[derive(Default)]
struct Signals {
    abort: AtomicBool,
    allocated_mib: AtomicU64,
    errors: AtomicU64,
}

impl Signals {
    fn stopped(&self, cancel: &AtomicBool, config: &RamTestConfig) -> bool {
        cancel.load(Ordering::Acquire)
            || self.abort.load(Ordering::Acquire)
            || self.errors.load(Ordering::Acquire) >= config.max_error_count
    }
    fn abort(&self) {
        self.abort.store(true, Ordering::Release)
    }
}

struct Arena {
    cpu: Cpu,
    first: u64,
    chunks: Vec<Chunk>,
}

#[derive(Default)]
#[repr(align(64))]
struct Bus {
    tickets: [AtomicU64; 8],
}

struct Round<'a> {
    config: &'a RamTestConfig,
    cancel: &'a AtomicBool,
    signals: &'a Signals,
    pass: u32,
    pattern: RamPatternId,
    cache: CachePath,
    recheck: CachePath,
    workers: usize,
    barrier: Mutex<(usize, u64)>,
    wake: Condvar,
    sleeping: AtomicUsize,
    bus: Bus,
}

impl<'a> Round<'a> {
    fn new(
        config: &'a RamTestConfig,
        cancel: &'a AtomicBool,
        signals: &'a Signals,
        pass: u32,
        pattern: RamPatternId,
        workers: usize,
    ) -> Self {
        let bypass = pattern != RamPatternId::CacheCoherencyContention;
        Self {
            config,
            cancel,
            signals,
            pass,
            pattern,
            workers,
            cache: CachePath::new(bypass && config.cache_bypass_mode != Cache::Off),
            recheck: CachePath::new(bypass),
            barrier: Mutex::default(),
            wake: Condvar::new(),
            sleeping: AtomicUsize::new(0),
            bus: Bus::default(),
        }
    }
    fn stopped(&self) -> bool {
        self.signals.stopped(self.cancel, self.config)
    }
    fn strict(&self) -> bool {
        self.config.cache_bypass_mode == Cache::FlushAll && self.cache.active
    }

    // A regular Barrier cannot be broken if a spawn fails, a worker panics
    // or cancellation arrives between two non-uniform chunks.
    fn sync(&self) -> bool {
        if self.stopped() {
            return false;
        }
        if self.workers == 1 {
            return true;
        }
        let mut state = self.barrier.lock().unwrap_or_else(|e| e.into_inner());
        let round = state.1;
        state.0 += 1;
        if state.0 == self.workers {
            *state = (0, round + 1);
            self.wake.notify_all();
        } else {
            while state.1 == round && !self.stopped() {
                state = self
                    .wake
                    .wait_timeout(state, Duration::from_millis(40))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
        !self.stopped()
    }
    fn rest(&self) -> bool {
        let start = Instant::now();
        let duration = Duration::from_secs(self.config.bit_fade_wait_secs);
        self.sleeping.fetch_add(1, Ordering::Release);
        while !self.stopped() && start.elapsed() < duration {
            thread::park_timeout(
                duration
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_millis(40)),
            );
        }
        self.sleeping.fetch_sub(1, Ordering::Release);
        self.sync()
    }
}

fn select_cpus(
    mut cpus: Vec<Cpu>,
    mode: Schedule,
    mib: u64,
) -> io::Result<(Vec<Cpu>, Schedule, bool)> {
    if cpus.is_empty() {
        return Err(io::Error::other("RAM:NoLogicalProcessors"));
    }
    let high = cpus.iter().map(|c| c.efficiency).max().unwrap_or_default();
    let hybrid = cpus.iter().any(|c| c.efficiency != high);
    let used = if mode == Schedule::PCoresOnly {
        if hybrid {
            cpus.retain(|c| c.efficiency == high);
            mode
        } else {
            Schedule::AllCores
        }
    } else {
        mode
    };
    let limit = if let Schedule::CustomCount(n) = used {
        n as usize
    } else {
        cpus.len().saturating_sub((cpus.len() / 8).max(1)).max(1)
    };
    cpus.truncate(limit.min(usize::try_from(mib).unwrap_or(usize::MAX)));
    Ok((cpus, used, hybrid))
}

fn allotment(mib: u64, n: usize, large: bool) -> Vec<u64> {
    let mut sizes = vec![0; n];
    let unit = if large && mib >= 2 * n as u64 { 2 } else { 1 };
    let units = mib / unit;
    for (i, sz) in sizes.iter_mut().enumerate() {
        *sz = (units / n as u64 + u64::from((i as u64) < units % n as u64)) * unit;
    }
    if let Some(last) = sizes.last_mut() {
        *last += mib % unit
    }
    sizes
}

fn meters(meters: &[Meter]) -> (u64, f64) {
    let bytes = meters.iter().map(|m| m.bytes.load(Ordering::Relaxed)).sum();
    let nanos: u64 = meters
        .iter()
        .map(|m| m.flush_ns.load(Ordering::Relaxed))
        .sum();
    (bytes, nanos as f64 / 1e9)
}

fn checkpoint(controller: &DiagController, r: &RamTestReport) -> io::Result<()> {
    let Some(path) = r.config.checkpoint_path.as_ref() else {
        return Ok(());
    };
    // Cap the history carried by a checkpoint; retain cumulative totals.
    let mut summary = r.clone();
    summary.error_samples.clear();
    summary.thermal_warnings.reverse();
    summary.thermal_warnings.truncate(8);
    summary.thermal_warnings.reverse();
    let mut object = serde_json::to_value(&summary).map_err(io::Error::other)?;
    if let Some(map) = object.as_object_mut() {
        map.remove("error_samples");
        map.insert(
            "updated_at_utc".into(),
            chrono::DateTime::<chrono::Utc>::from(SystemTime::now())
                .to_rfc3339()
                .into(),
        );
        map.insert("complete".into(), (r.result != ResultKind::Running).into());
        if r.patterns_completed > 0 {
            let ids = r.config.patterns();
            let id = ids[((r.patterns_completed - 1) % ids.len() as u64) as usize];
            map.insert("last_completed_pattern".into(), id.as_str().into());
        }
    }
    controller.paths.save(path, |writer| {
        serde_json::to_writer(writer, &object).map_err(io::Error::other)
    })
}

// A full or removed portable drive must not erase a useful error report.
// Skip intermediate retries after failure, then retry once at completion.
fn save_progress(controller: &DiagController, report: &mut RamTestReport, final_write: bool) {
    const WARNING: &str = "RAM:CheckpointWriteFailed";
    let failed = report.warnings.iter().any(|w| w == WARNING);
    if (final_write || !failed) && checkpoint(controller, report).is_err() && !failed {
        report.warnings.push(WARNING.into());
    }
}

struct Session<'a> {
    controller: &'a DiagController,
    cancel: &'a AtomicBool,
    signals: &'a Signals,
    health: &'a Mutex<Health>,
    report: RamTestReport,
    started: Instant,
    emit: &'a mut dyn FnMut(RamProgress),
    order: Vec<RamPatternId>,
    pass: u32,
    index: usize,
    last_tick: Option<Instant>,
}

impl Session<'_> {
    fn stopped(&self) -> bool {
        self.signals.stopped(self.cancel, &self.report.config)
    }
    fn observe(&mut self) {
        self.health
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .copy_to(&mut self.report)
    }
    fn publish(&mut self, phase: &str, frac: f64, flush: f64, force: bool) {
        if !force
            && self
                .last_tick
                .is_some_and(|t| t.elapsed() < Duration::from_millis(150))
        {
            return;
        }
        self.last_tick = Some(Instant::now());
        self.observe();
        let mut report = self.report.clone();
        report.total_errors = self.signals.errors.load(Ordering::Acquire);
        report.total_flush_secs += flush;
        let fraction = (report.patterns_completed as f64 + frac.clamp(0., 0.9999))
            / (self.order.len() as f64 * f64::from(report.config.passes));
        (self.emit)(RamProgress {
            report,
            pass: self.pass,
            pattern_id: self.order[self.index],
            pattern_index: self.index as u32 + 1,
            pattern_count: self.order.len() as u32,
            fraction: fraction as f32,
            phase: phase.into(),
            elapsed_secs: self.started.elapsed().as_secs_f64(),
        });
    }
    fn fail(&mut self, reason: &str) {
        self.signals.abort();
        self.report
            .watchdog_events
            .push(format!("WatchdogWarning: {reason}"));
    }

    fn allocate(&mut self, baseline: MemoryStatus) -> io::Result<Vec<Arena>> {
        let size = safe_mib(self.report.config.requested_mib, baseline);
        if size == 0 {
            self.fail("InsufficientMemoryReserve");
            return Ok(vec![]);
        }
        if self.report.config.requested_mib.is_some_and(|v| v > size) {
            self.report.warnings.push(format!("RAM:LimitedTo{size}MiB"));
        }
        let (cpus, used, hybrid) = select_cpus(ram::cpus()?, self.report.config.scheduling, size)?;
        if used != self.report.config.scheduling {
            self.report
                .warnings
                .push("RAM:HybridTopologyUnavailable".into());
        }
        self.report.scheduling_used = used;
        let mut large = self.report.config.try_large_pages;
        let sizes = allotment(size, cpus.len(), large);
        let mut arenas = Vec::new();
        let mut large_mib = 0;
        let high = cpus.iter().map(|c| c.efficiency).max().unwrap_or_default();
        self.publish("Allocating", 0., 0., true);
        for (cpu, mut remaining) in cpus.into_iter().zip(sizes) {
            let mut arena = Arena {
                cpu,
                first: self.report.allocated_mib * MIB,
                chunks: vec![],
            };
            while remaining > 0 {
                if self.stopped() {
                    return Ok(arenas);
                }
                let mib = remaining.min(CHUNK_MIB);
                let Ok(now) = ram::memory_status() else {
                    self.fail("MemoryStatusUnavailable");
                    return Ok(arenas);
                };
                if now.available_mib < mib + 2048
                    || now.commit_limit_mib.saturating_sub(now.commit_mib) < mib + 512
                {
                    self.fail("AllocationReserveChanged");
                    return Ok(arenas);
                }
                let part = match Chunk::allocate(mib, large, cpu.numa_node) {
                    Ok(v) => v,
                    Err(_) => {
                        self.fail("VirtualAllocFailed");
                        return Ok(arenas);
                    }
                };
                if part.is_large() {
                    large_mib += mib;
                } else if mib.is_multiple_of(2) {
                    large = false;
                }
                if part.is_locked() {
                    self.report.virtual_locked_mib += mib;
                }
                self.report.allocated_mib += mib;
                self.signals
                    .allocated_mib
                    .store(self.report.allocated_mib, Ordering::Release);
                self.report.allocation_mode = match large_mib {
                    0 => "Standard4KiB",
                    n if n == self.report.allocated_mib => "LargePages2MiB",
                    _ => "Mixed2MiB4KiB",
                }
                .into();
                arena.chunks.push(part);
                remaining -= mib;
                self.publish("Allocating", 0., 0., false);
            }
            let kind = if !hybrid {
                "CPU"
            } else if cpu.efficiency == high {
                "P"
            } else {
                "E"
            };
            self.report
                .core_types
                .push(format!("G{}:{} {kind}", cpu.group, cpu.index));
            arenas.push(arena);
        }
        self.report.threads_used = arenas.len() as u32;
        if large_mib < size && self.report.config.try_large_pages {
            self.report.warnings.push("RAM:LargePagesFallback".into());
        }
        if self.report.virtual_locked_mib < size {
            self.report.warnings.push("RAM:NotAllPagesLocked".into());
        }
        Ok(arenas)
    }

    fn execute(&mut self, arenas: &mut [Arena]) {
        let pattern = self.order[self.index];
        let config = self.report.config.clone();
        let round = Round::new(
            &config,
            self.cancel,
            self.signals,
            self.pass,
            pattern,
            arenas.len(),
        );
        let counters: Vec<Meter> = (0..arenas.len()).map(|_| Meter::default()).collect();
        let expected =
            self.report.allocated_mib as f64 * MIB as f64 * patterns::traffic_multiplier(pattern);
        let started = Instant::now();
        let mut last_progress = started;
        let mut previous = 0;
        self.publish("Testing", 0., 0., true);
        let mut aborted = false;
        let results = thread::scope(|scope| {
            let mut workers = Vec::new();
            let (ready, done) = crossbeam_channel::unbounded::<()>();
            for (n, (arena, meter)) in arenas.iter_mut().zip(&counters).enumerate() {
                let r = &round;
                let signal = ready.clone();
                let worker = thread::Builder::new()
                    .name(format!("ram-{n}"))
                    .spawn_scoped(scope, move || {
                        let _signal = signal;
                        let mut stats = Stats::new(meter);
                        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            if ram::bind_current(arena.cpu).is_err() {
                                return false;
                            }
                            stats.attached = true;
                            if r.sync() {
                                patterns::execute(r, arena, &mut stats, n)
                            }
                            true
                        }));
                        if !matches!(ok, Ok(true)) {
                            r.signals.abort();
                            r.wake.notify_all();
                        }
                        (stats, ok.is_err())
                    });
                match worker {
                    Ok(handle) => workers.push(handle),
                    Err(_) => {
                        aborted = true;
                        round.signals.abort();
                        round.wake.notify_all();
                        break;
                    }
                }
            }
            drop(ready);
            while done
                .recv_timeout(Duration::from_millis(150))
                .is_err_and(|e| e.is_timeout())
            {
                let (bytes, secs) = meters(&counters);
                let rest = round.sleeping.load(Ordering::Acquire) > 0;
                if bytes != previous || rest {
                    previous = bytes;
                    last_progress = Instant::now();
                }
                if !round.stopped() && last_progress.elapsed() > Duration::from_secs(30) {
                    self.fail("WorkerStalled");
                    round.wake.notify_all();
                }
                self.publish(
                    if rest { "BitFade wait" } else { "Testing" },
                    bytes as f64 / expected,
                    secs,
                    false,
                );
            }
            let mut results = vec![];
            for handle in workers {
                match handle.join() {
                    Ok((stats, panicked)) => {
                        aborted |= panicked || !stats.attached;
                        results.push(stats)
                    }
                    Err(_) => aborted = true,
                }
            }
            results
        });
        if aborted {
            self.report.threads_used = results.iter().filter(|s| s.attached).count() as u32;
            self.report.core_types = arenas
                .iter()
                .zip(&results)
                .filter(|(_, s)| s.attached)
                .map(|(a, _)| format!("G{}:{}", a.cpu.group, a.cpu.index))
                .collect();
            self.fail("WorkerStartOrExecutionFailed");
        }
        if pattern == RamPatternId::CacheCoherencyContention && !self.stopped() {
            let actual: u64 = round
                .bus
                .tickets
                .iter()
                .map(|v| v.load(Ordering::SeqCst))
                .sum();
            // The contention counters are not part of the user's memory
            // range. Invalid tickets invalidate this run, not RAM offset 0.
            if actual != self.report.allocated_mib * MIB / 128 {
                self.fail("CoherencyCounterMismatch");
            }
        }
        let prior = self.report.total_errors;
        stats::merge(&mut self.report, results);
        let (bytes, flush) = meters(&counters);
        self.report.total_flush_secs += flush;
        let interrupted = self.stopped();
        let stats = &mut self.report.per_pattern_stats;
        let pos = stats
            .iter()
            .position(|s| s.pattern_id == pattern)
            .unwrap_or_else(|| {
                stats.push(PatternStat {
                    pattern_id: pattern,
                    note: patterns::note(pattern).to_owned(),
                    ..Default::default()
                });
                stats.len() - 1
            });
        let stat = &mut stats[pos];
        stat.errors += self.report.total_errors - prior;
        stat.bytes_processed = stat.bytes_processed.saturating_add(bytes);
        stat.duration_secs += started.elapsed().as_secs_f64();
        stat.flush_secs += flush;
        if stat.duration_secs > 0. {
            stat.bandwidth_gbps = stat.bytes_processed as f64 / 1e9 / stat.duration_secs;
        }
        if !interrupted {
            stat.runs += 1;
            self.report.patterns_completed += 1;
            if self.index + 1 == self.order.len() {
                self.report.passes_completed = self.pass;
            }
        } else {
            stat.note.push_str(" (interrupted)");
        }
    }

    fn test(&mut self, baseline: MemoryStatus) -> io::Result<()> {
        let mut arenas = self.allocate(baseline)?;
        if self.stopped() {
            return Ok(());
        }
        for pass in 1..=self.report.config.passes {
            self.pass = pass;
            for i in 0..self.order.len() {
                self.index = i;
                if self.stopped() {
                    return Ok(());
                }
                self.execute(&mut arenas);
                self.observe();
                if self.stopped() {
                    return Ok(());
                }
                save_progress(self.controller, &mut self.report, false);
            }
        }
        Ok(())
    }
}

fn write_label(path: CachePath, order: &[RamPatternId]) -> String {
    use RamPatternId::*;
    if order == [CacheCoherencyContention] {
        return "Kept Cached (By Design)".into();
    }
    let mut names = vec![];
    if order.iter().any(|id| {
        !matches!(
            id,
            RandomBankConflict | CacheCoherencyContention | UnalignedStraddling
        )
    }) {
        names.push(path.write_label());
    }
    if order
        .iter()
        .any(|p| matches!(p, RandomBankConflict | Modulo20))
    {
        if path.active {
            names.push("MOVNTI")
        } else if names.is_empty() {
            names.push("Volatile")
        }
    }
    if order.contains(&UnalignedStraddling) {
        names.push("write_unaligned")
    }
    names.join(" + ")
}

pub(crate) fn run(
    controller: &DiagController,
    config: RamTestConfig,
    cancel: &AtomicBool,
    mut emit: impl FnMut(RamProgress),
) -> io::Result<RamTestReport> {
    config.validate()?;
    if let Some(path) = &config.checkpoint_path {
        if !path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        {
            return Err(io::Error::other("RAM:CheckpointMustBeJson"));
        }
        controller.paths.output_path(path)?;
    }
    let signals = Signals::default();
    let health = Mutex::new(Health::default());
    let order = config.patterns();
    let bypass = order
        .iter()
        .any(|&p| p != RamPatternId::CacheCoherencyContention);
    let path = CachePath::new(bypass && config.cache_bypass_mode != Cache::Off);
    let mut report = RamTestReport {
        result: ResultKind::Running,
        cache_bypass_used: if path.active {
            config.cache_bypass_mode
        } else {
            Cache::Off
        },
        cache_line_size_bytes: path.line_size() as u32,
        write_primitive_used: write_label(path, &order),
        flush_primitive_used: if path.active { "CLFLUSH" } else { "Off" }.into(),
        smbios_snapshot: diag_platform::smbios::memory_snapshot().ok(),
        started_at_utc: SystemTime::now().into(),
        config,
        ..Default::default()
    };
    if !path.active && bypass && report.config.cache_bypass_mode != Cache::Off {
        report.warnings.push("RAM:CacheFlushUnavailable".into());
    }
    if report.smbios_snapshot.is_none() {
        report.warnings.push("RAM:SMBIOSUnavailable".into());
    }
    if !path.active && bypass && CachePath::new(true).active {
        report.flush_primitive_used = if order.contains(&RamPatternId::RowHammerBestEffort) {
            "Off · CLFLUSH for virtual probes and rereads"
        } else {
            "Off · CLFLUSH on mismatch only"
        }
        .into();
    }
    let mut session = Session {
        controller,
        cancel,
        signals: &signals,
        health: &health,
        report,
        order,
        pass: 1,
        index: 0,
        started: Instant::now(),
        emit: &mut emit,
        last_tick: None,
    };
    let baseline = ram::memory_status()?;
    thread::scope(|scope| -> io::Result<()> {
        let (end, shutdown) = crossbeam_channel::bounded(1);
        let at = session.report.started_at_utc;
        let cfg = session.report.config.clone();
        let (flags, state) = (&signals, &health);
        let watchdog = thread::Builder::new()
            .name("ram-watchdog".into())
            .spawn_scoped(scope, move || {
                let check = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    monitor::monitor(controller, at, &cfg, baseline, flags, shutdown, state)
                }));
                if check.is_err() {
                    flags.abort();
                }
                check.is_ok()
            })?;
        let end_result = session.test(baseline);
        drop(end);
        if !matches!(watchdog.join(), Ok(true)) {
            session.fail("WatchdogStopped");
        }
        end_result
    })?;
    session.observe();
    let mut r = session.report;
    r.result = if signals.abort.load(Ordering::Acquire) {
        ResultKind::AbortedWatchdog
    } else if cancel.load(Ordering::Acquire) {
        ResultKind::Cancelled
    } else if r.total_errors != 0 {
        ResultKind::Fail
    } else if r.passes_completed == r.config.passes {
        ResultKind::Pass
    } else {
        ResultKind::AbortedWatchdog
    };
    if r.total_errors >= r.config.max_error_count {
        r.warnings.push("RAM:MaxErrorCount".into())
    }
    r.ended_at_utc = Some(SystemTime::now().into());
    if r.threads_used == 1
        && r.per_pattern_stats
            .iter()
            .any(|s| s.pattern_id == RamPatternId::CacheCoherencyContention)
    {
        r.warnings.push("RAM:SingleWorkerCachedControl".into());
    }
    save_progress(controller, &mut r, true);
    Ok(r)
}
