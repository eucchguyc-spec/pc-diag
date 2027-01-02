//! The coordinator owns all sensor handles. No sensor polling on a DX12 queue thread.
use super::{
    compute,
    guard::{self, Action, Guard},
    pcie_matrix,
    telemetry::{self, Monitor},
};
use crate::DiagEvent;
use chrono::{DateTime, TimeDelta, Utc};
use crossbeam_channel::Sender;
use diag_model::{
    AiGpuConfig, AiGpuDevice, AiGpuEvent, AiGpuMode, AiGpuReport, AiGpuRow, Severity,
    TestCompletionVerdict as Verdict,
};
use diag_platform::ai_gpu::Transfer;
use std::{
    io,
    sync::{
        Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

pub(super) fn now() -> DateTime<Utc> {
    SystemTime::now().into()
}
pub(super) struct Run<'a> {
    pub cfg: &'a AiGpuConfig,
    pub devices: &'a [AiGpuDevice],
    cancelled: &'a AtomicBool,
    halt: AtomicBool,
    paused: Vec<AtomicBool>,
    report: Mutex<AiGpuReport>,
    started: Instant,
    pub compute_start: OnceLock<Instant>,
    tdr: OnceLock<DateTime<Utc>>,
}
fn record(report: &mut AiGpuReport, event: AiGpuEvent) {
    match event.severity {
        Severity::Fail => report.error_count += 1,
        Severity::Warn => report.warning_count += 1,
        Severity::Info => {}
    }
    // Continuous runs retain the configuration, earliest evidence and most recent events.
    if report.events.len() >= 1024 {
        report.events.drain(128..256);
    }
    report.events.push(event);
}
pub(super) fn log(
    report: &mut AiGpuReport,
    slot: Option<usize>,
    severity: Severity,
    message: String,
) {
    let row = slot.and_then(|i| report.gpus.get(i));
    let event = AiGpuEvent {
        timestamp: now(),
        gpu_index: row.map(|g| g.device.gpu_index),
        severity,
        message,
        reading: row.map(|g| g.reading.clone()),
        round: row.and_then(|g| {
            g.active_round
                .or_else(|| (g.rounds > 0).then_some(g.rounds))
        }),
        ..Default::default()
    };
    record(report, event);
}

fn flag(report: &mut AiGpuReport, slot: usize, severity: Severity, reason: String) {
    let row = &mut report.matrix.rows[slot];
    if !row.reasons.contains(&reason) {
        row.severity = row.severity.max(severity);
        row.reasons.push(reason.clone());
        log(report, Some(slot), severity, reason);
    }
}
impl Run<'_> {
    pub fn report(&self) -> MutexGuard<'_, AiGpuReport> {
        self.report.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn stop(&self) {
        self.halt.store(true, Ordering::Release)
    }
    pub fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
            || self.halt.load(Ordering::Acquire)
            || self.compute_start.get().is_some_and(|t| {
                self.cfg.duration_secs > 0 && t.elapsed().as_secs() >= self.cfg.duration_secs
            })
    }
    pub fn interrupt(&self, i: usize) -> bool {
        while self.paused[i].load(Ordering::Acquire) && !self.stopped() {
            thread::sleep(Duration::from_millis(20))
        }
        self.stopped()
    }
    pub fn failure(&self, i: usize, msg: String) {
        if msg == "cancelled" && self.stopped() {
            return;
        }
        let tdr = is_tdr(&msg);
        if tdr {
            let _ = self.tdr.set(now());
        }
        self.stop();
        let mut r = self.report();
        if r.verdict.is_none() {
            r.verdict = Some(Verdict::Failed);
            r.status = format!("GPU #{} · {msg}", self.devices[i].gpu_index);
        }
        r.gpus[i].status = if tdr {
            "TDR / DXGI".into()
        } else {
            "錯誤".into()
        };
        log(&mut r, Some(i), Severity::Fail, msg);
    }
}

fn is_tdr(msg: &str) -> bool {
    let raw = msg.to_ascii_uppercase();
    [
        "887A0005",
        "887A0006",
        "887A0007",
        "DEVICE_REMOVED",
        "DEVICE_HUNG",
        "DEVICE_RESET",
    ]
    .iter()
    .any(|e| raw.contains(e))
}

struct Sampler<'a> {
    monitor: Monitor,
    guard: Guard,
    tx: &'a Sender<DiagEvent>,
    last: Option<Instant>,
    history: Vec<pcie_matrix::LinkHistory>,
}
impl Sampler<'_> {
    fn publish(&mut self, r: &mut AiGpuReport, force: bool) {
        if (force
            || self
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(250)))
            && self.tx.len() < 3
        {
            let _ = self.tx.send(DiagEvent::AiGpuProgress(Box::new(r.clone())));
            self.last = Some(Instant::now());
        }
    }

    fn sample(&mut self, run: &Run<'_>, active: &[usize]) {
        let readings = self.monitor.sample();
        let elapsed = run.started.elapsed();
        let triggers = if run.stopped() {
            Vec::new()
        } else {
            self.guard.update(elapsed, &readings, run.cfg)
        };
        let mut r = run.report();
        r.elapsed_secs = elapsed.as_secs_f64();
        r.compute_secs = run
            .compute_start
            .get()
            .map_or(0., |t| t.elapsed().as_secs_f64());
        r.total_watts = guard::total_power(&readings);
        if let Some(w) = r.total_watts {
            r.peak_total_watts = Some(r.peak_total_watts.unwrap_or(0.).max(w));
        }
        for (slot, reading) in readings.into_iter().enumerate() {
            let g = &mut r.gpus[slot];
            let t = &reading.telemetry;
            let throttle = t
                .throttle_reasons_raw
                .is_some_and(diag_gpu::throttle_active)
                && t.throttle_reasons_raw != g.reading.telemetry.throttle_reasons_raw;
            if let Some(w) = t.power_watts {
                g.peak_watts = Some(g.peak_watts.unwrap_or(0.).max(w));
            }
            g.peak_temp_c = g.peak_temp_c.max(t.core_temp_c);
            g.paused = self.guard.paused(slot);
            run.paused[slot].store(g.paused, Ordering::Release);
            g.reading = reading;
            if throttle && r.compute_secs > 0. {
                let flags = r.gpus[slot]
                    .reading
                    .telemetry
                    .throttle_reasons_flags
                    .join(" · ");
                log(
                    &mut r,
                    Some(slot),
                    Severity::Warn,
                    format!("降頻 · {flags}"),
                );
            }
            if !run.devices[slot].discrete {
                continue;
            }
            if active.contains(&slot) || r.compute_secs > 0. {
                let live = r.gpus[slot].reading.link.clone();
                let measuring = active.len() == 1 && active[0] == slot;
                if measuring {
                    let measured = &mut r.matrix.rows[slot].link;
                    measured.max_gen = live.max_gen.or(measured.max_gen);
                    measured.max_width = live.max_width.or(measured.max_width);
                    if live.current_gen >= measured.current_gen {
                        measured.current_gen = live.current_gen;
                        measured.current_width = live.current_width.or(measured.current_width);
                        measured.is_downgraded = live.is_downgraded;
                    }
                }
                let busy = !r.gpus[slot].paused
                    && (active.contains(&slot)
                        || r.gpus[slot]
                            .reading
                            .telemetry
                            .gpu_load_pct
                            .is_some_and(|v| v > 0));
                if self.history[slot].observe(&live, busy) {
                    let detail = format!(
                        "PCIe 降速 · Gen{} x{}",
                        live.current_gen
                            .map_or_else(|| "—".into(), |v| v.to_string()),
                        live.current_width
                            .map_or_else(|| "—".into(), |v| v.to_string())
                    );
                    flag(&mut r, slot, Severity::Fail, detail);
                }
            }
        }
        for t in triggers {
            let level = match t.action {
                Action::Resume => Severity::Info,
                Action::Pause => Severity::Warn,
                Action::Abort => {
                    run.stop();
                    r.verdict = Some(Verdict::AbortedByGuard);
                    let prefix = t.slot.map_or_else(String::new, |i| {
                        format!("GPU #{} · ", run.devices[i].gpu_index)
                    });
                    r.status = format!("{prefix}{}", t.description);
                    Severity::Fail
                }
            };
            log(&mut r, t.slot, level, t.description);
            if let Some(event) = r.events.last_mut() {
                event.guard = Some(t.evidence);
            }
        }
        self.publish(&mut r, false);
    }
    fn ready(&mut self, run: &Run<'_>, slots: &[usize], mut warmed: bool) -> bool {
        loop {
            if run.stopped() {
                return false;
            }
            self.sample(run, if warmed { slots } else { &[] });
            warmed = false;
            if !slots.iter().any(|&i| run.paused[i].load(Ordering::Acquire)) {
                return !run.stopped();
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

fn transfer_size(run: &Run<'_>, i: usize, requested: u32) -> Result<u32, (usize, String)> {
    let gpu = &run.devices[i];
    // A process budget may not account for VRAM used by another application.
    let used = run.report().gpus[i].reading.telemetry.vram_used_bytes;
    if gpu.discrete
        && let Some(used) = used
    {
        let free = gpu
            .vram_mib
            .saturating_sub(used.div_ceil(1 << 20))
            .saturating_sub(512);
        if free < u64::from(requested) {
            if requested > 128 && free >= 128 {
                return Ok(128);
            }
            return Err((
                i,
                "PCIe · insufficient free VRAM for 512 MiB display reserve".into(),
            ));
        }
    }
    Ok(requested)
}

fn matrix(run: &Run<'_>, sampler: &mut Sampler<'_>) -> Result<(), (usize, String)> {
    // Bounded host footprint even on a workstation with many adapters.
    for (i, gpu) in run.devices.iter().enumerate() {
        if !sampler.ready(run, &[i], false) {
            return Ok(());
        }
        let requested = run.report().matrix.rows[i].size_mib;
        let mut size = transfer_size(run, i, requested)?;
        run.report().matrix.rows[i].size_mib = size;
        let mut src = loop {
            match Transfer::new(&gpu.luid, size) {
                Ok(x) => break x,
                Err(e) if size > 128 && !is_tdr(&e) => {
                    size = 128;
                    run.report().matrix.rows[i].size_mib = size;
                }
                Err(e) => return Err((i, e)),
            }
        };
        for upload in [true, false] {
            let rate = pcie_matrix::measure(
                size,
                || src.host(upload),
                |warm| sampler.ready(run, &[i], warm),
            )
            .map_err(|e| (i, e))?;
            let mut r = run.report();
            let row = &mut r.matrix.rows[i];
            if upload {
                row.h2d = Some(rate)
            } else {
                row.d2h = Some(rate)
            }
        }
        sampler.sample(run, &[i]);
        let mut r = run.report();
        if gpu.discrete
            && let Some((severity, msg)) = pcie_matrix::assess(&r.matrix.rows[i])
        {
            flag(&mut r, i, severity, msg);
        }
        if r.verdict.is_some() {
            return Ok(());
        }
        r.gpus[i].status = match r.matrix.rows[i].severity {
            Severity::Fail => "PCIe ERR",
            Severity::Warn => "PCIe WARN",
            Severity::Info => "PCIe ✓",
        }
        .into();
    }
    for (i, dev) in run.devices.iter().enumerate() {
        for (j, peer) in run.devices.iter().enumerate().skip(i + 1) {
            if !sampler.ready(run, &[i, j], false) {
                return Ok(());
            }
            let size = {
                let r = run.report();
                r.matrix.rows[i].size_mib.min(r.matrix.rows[j].size_mib)
            };
            let size = transfer_size(run, i, size)?.min(transfer_size(run, j, size)?);
            let mut a = Transfer::new(&dev.luid, size).map_err(|e| (i, e))?;
            let mut b = Transfer::new(&peer.luid, size).map_err(|e| (j, e))?;
            if !sampler.ready(run, &[i, j], false) {
                return Ok(());
            }
            a.host(true).map_err(|e| (i, e))?;
            {
                let rate = pcie_matrix::measure(
                    size,
                    || a.relay(&mut b),
                    |warm| sampler.ready(run, &[i, j], warm),
                )
                .map_err(|e| (if e.contains(&peer.luid) { j } else { i }, e))?;
                run.report().matrix.rows[i].peers[j] = Some(rate);
            }
            let rate = pcie_matrix::measure(
                size,
                || b.relay(&mut a),
                |warm| sampler.ready(run, &[i, j], warm),
            )
            .map_err(|e| (if e.contains(&dev.luid) { i } else { j }, e))?;
            run.report().matrix.rows[j].peers[i] = Some(rate);
        }
    }
    Ok(())
}

fn correlate(run: &Run<'_>, sampler: &mut Sampler<'_>, end: DateTime<Utc>) {
    let start = run.report().started_at;
    let result = telemetry::events(start, end, run.devices, false);
    let mut r = run.report();
    match result {
        Ok(events) => {
            let complete = !events.iter().any(|e| e.event_id.is_none());
            r.whea17_delta =
                complete.then(|| events.iter().filter(|e| e.event_id == Some(17)).count() as u64);
            for e in events {
                if let Some(id) = e.gpu_index
                    && e.event_id == Some(17)
                    && let Some(row) = r.matrix.rows.iter_mut().find(|x| x.gpu_index == id)
                {
                    row.severity = Severity::Fail;
                    row.reasons.push(e.message.clone());
                }
                record(&mut r, e);
            }
        }
        Err(e) => log(&mut r, None, Severity::Warn, format!("WHEA 17 · {e}")),
    }
    let Some(t) = run.tdr.get().copied() else {
        return;
    };
    // All queues and staging buffers have gone out of scope before this wait.
    let through = t + TimeDelta::seconds(30);
    let previous = r.status.clone();
    r.status = "TDR · 等待 System 事件（+30 s）".into();
    sampler.publish(&mut r, true);
    drop(r);
    let wait = Instant::now();
    while now() < through
        && !run.cancelled.load(Ordering::Acquire)
        && wait.elapsed() < Duration::from_secs(30)
    {
        thread::sleep(Duration::from_millis(100));
    }
    let events = telemetry::events(
        t - TimeDelta::seconds(30),
        through.min(now()),
        run.devices,
        true,
    );
    let mut r = run.report();
    r.status = previous;
    match events {
        Ok(events) => {
            for mut e in events {
                if e.event_id == Some(17) {
                    if (start..=end).contains(&e.timestamp)
                        && r.events
                            .iter()
                            .any(|a| a.timestamp == e.timestamp && a.record_id == e.record_id)
                    {
                        continue;
                    }
                    e.severity = Severity::Warn;
                }
                record(&mut r, e);
            }
        }
        Err(e) => log(&mut r, None, Severity::Warn, format!("TDR · {e}")),
    }
}

pub(super) fn execute(
    cfg: &AiGpuConfig,
    devices: &[AiGpuDevice],
    cancel: &AtomicBool,
    tx: &Sender<DiagEvent>,
) -> io::Result<AiGpuReport> {
    let mut sampler = Sampler {
        monitor: Monitor::new(devices),
        guard: Guard::default(),
        tx,
        last: None,
        history: vec![pcie_matrix::LinkHistory::default(); devices.len()],
    };
    let mut report = AiGpuReport {
        config: cfg.clone(),
        started_at: now(),
        matrix: pcie_matrix::layout(devices, cfg.size_mb),
        gpus: devices
            .iter()
            .map(|d| AiGpuRow {
                device: d.clone(),
                reading: d.initial.clone(),
                status: "PCIe".into(),
                ..Default::default()
            })
            .collect(),
        status: "PCIe".into(),
        ..Default::default()
    };
    log(
        &mut report,
        None,
        Severity::Info,
        if cfg.mode == AiGpuMode::PcieMatrixOnly {
            format!("PCIe · {} MiB · 1 + 3", cfg.size_mb)
        } else {
            format!(
                "{:?} · VRAM {}% · FP16 {}% · Int4 {}% · {} s",
                cfg.mode,
                cfg.vram_pct,
                cfg.fp16_ratio_pct,
                100 - cfg.fp16_ratio_pct,
                cfg.duration_secs
            )
        },
    );
    let run = Run {
        cfg,
        devices,
        cancelled: cancel,
        halt: AtomicBool::new(false),
        paused: devices.iter().map(|_| AtomicBool::new(false)).collect(),
        report: Mutex::new(report),
        started: Instant::now(),
        compute_start: OnceLock::new(),
        tdr: OnceLock::new(),
    };
    if let Err((slot, msg)) = matrix(&run, &mut sampler) {
        run.failure(slot, msg);
    }
    let compute = cfg.mode != AiGpuMode::PcieMatrixOnly;
    if compute && !run.stopped() {
        run.report().status = "DX12 · 配置 VRAM".into();
        // Re-sample after dropping the matrix resources. Do not count
        // our staging buffers against the game's free memory.
        sampler.sample(&run, &[]);
        thread::scope(|scope| {
            let worker_run = &run;
            let monitor = thread::current();
            let worker = scope.spawn(move || {
                compute::run_all(worker_run);
                monitor.unpark();
            });
            // If monitoring unwinds, do not join an unattended continuous load.
            struct End<'a>(&'a AtomicBool);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release)
                }
            }
            let _end = End(&run.halt);
            while !worker.is_finished() {
                sampler.sample(&run, &[]);
                thread::park_timeout(Duration::from_millis(100));
            }
            if worker.join().is_err() {
                run.failure(0, "AI worker panic".into());
            }
        });
    }
    let end = now();
    {
        let mut r = run.report();
        r.elapsed_secs = run.started.elapsed().as_secs_f64();
        if let Some(t) = run.compute_start.get() {
            r.compute_secs = t.elapsed().as_secs_f64();
        }
    }
    if !cancel.load(Ordering::Acquire) {
        correlate(&run, &mut sampler, end);
    }
    let mut r = run
        .report
        .into_inner()
        .map_err(|_| io::Error::other("AiGpu:WorkerPanic"))?;
    if r.verdict.is_none() {
        let (verdict, status) = if cancel.load(Ordering::Acquire) {
            (Verdict::CancelledByUser, "已取消")
        } else if compute && r.gpus.iter().any(|g| g.rounds == 0 || g.checks == 0) {
            log(
                &mut r,
                None,
                Severity::Fail,
                "測試時長內未完成一輪校驗".into(),
            );
            (Verdict::Failed, "未完成校驗")
        } else if r.error_count > 0 {
            (Verdict::Failed, "檢出異常")
        } else if r.warning_count > 0 {
            (Verdict::CompletedWithWarnings, "完成 · 有警告")
        } else {
            (Verdict::Passed, "完成")
        };
        r.status = status.into();
        r.verdict = Some(verdict);
    }
    for g in &mut r.gpus {
        g.active_round = None;
        g.paused = false;
        if compute && !matches!(g.status.as_str(), "錯誤" | "TDR / DXGI") {
            g.status = match r.verdict {
                Some(Verdict::CancelledByUser) => "已取消",
                Some(Verdict::AbortedByGuard) => "保護中止",
                _ if g.sdc_error_count > 0 => "SDC",
                _ if g.checks == 0 => "未完成校驗",
                _ => "已結束",
            }
            .into();
        }
    }
    r.events.sort_by_key(|e| e.timestamp);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_loss_codes() {
        for s in [
            "0x887a0005",
            "887A0006",
            "0x887A0007",
            "DXGI_ERROR_DEVICE_REMOVED",
            "DEVICE_HUNG",
            "DEVICE_RESET",
        ] {
            assert!(is_tdr(s));
        }
        assert!(!is_tdr("0x8007000E"));
    }
}
