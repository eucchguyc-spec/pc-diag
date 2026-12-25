use crate::{Update, etw::Etw, evidence::Window, pdh::Sampler, rules};
use chrono::{DateTime, Utc};
use diag_gpu::SessionGpu;
use diag_model::{
    BackgroundProcessPeak, DiagnosticTag, SessionConfig, SessionReport, SessionSample,
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime},
};

fn now() -> DateTime<Utc> {
    SystemTime::now().into()
}

fn wait(start: Instant, due: Duration, cancel: &AtomicBool) -> bool {
    while !cancel.load(Ordering::Acquire) {
        let left = due.saturating_sub(start.elapsed());
        if left.is_zero() {
            return true;
        }
        thread::sleep(left.min(Duration::from_millis(15)));
    }
    false
}

/// Anchor deadlines to t0. Overruns skip elapsed slots instead of creating
/// near-zero intervals with artificial rate spikes.
fn next_tick(previous: u64, elapsed: u64, step: u64) -> u64 {
    (previous + step).max((elapsed / step + 1) * step)
}

// A foreground transition can leave PDH without a target. Withhold a
// provisional background diagnosis until final replay. An unbound tick
// must not borrow an unrelated window's FPS.
struct AutomaticPeak {
    first: BackgroundProcessPeak,
    second: Option<BackgroundProcessPeak>,
}

impl AutomaticPeak {
    fn defer(sample: &mut SessionSample, second: Option<BackgroundProcessPeak>) -> Option<Self> {
        if sample.target_pid.is_some() || sample.target_missing {
            return None;
        }
        let pair = Self {
            first: sample.top_background_process.take()?,
            second,
        };
        // Withhold a provisional contention diagnosis until a PID is known.
        if sample.frame_pid.is_some() {
            sample.top_background_process = pair.other_than(sample.frame_pid).cloned();
        }
        Some(pair)
    }

    fn other_than(&self, renderer: Option<u32>) -> Option<&BackgroundProcessPeak> {
        if renderer == Some(self.first.pid) {
            self.second.as_ref()
        } else {
            Some(&self.first)
        }
    }
}

pub(super) fn capture(
    config: SessionConfig,
    expected_exe: Option<&str>,
    cancel: &AtomicBool,
    mut emit: impl FnMut(Update),
    mut observe: impl FnMut(&SessionReport, usize),
) -> SessionReport {
    let mut report = SessionReport {
        config,
        ..Default::default()
    };
    let cfg = &report.config;
    let reasons = &mut report.degraded_reasons;
    if !cfg.enable_etw_present {
        reasons.push("ETW:Present:Disabled".into());
    }
    if !cfg.enable_etw_dpc {
        reasons.push("ETW:DPC:Disabled:PDH".into());
    }
    let stopped = || cancel.load(Ordering::Acquire);
    if stopped() {
        report.started_at_utc = now();
        report.ended_at_utc = report.started_at_utc;
        report.cancelled = true;
        return report;
    }
    let ram_base_clock = match diag_platform::memory_tags() {
        Ok(tags) => tags.contains(&DiagnosticTag::RamBaseClock),
        Err(e) => {
            reasons.push(format!("SMBIOS:{:?}", e.kind()));
            false
        }
    };
    let mut gpu = SessionGpu::open(reasons);
    if gpu.is_none() {
        reasons.push("DXGI:NoAdapter".into());
    }
    let before = now();
    let baseline = Window::read(before, before, reasons);
    if stopped() {
        report.started_at_utc = now();
        report.ended_at_utc = report.started_at_utc;
        report.cancelled = true;
        return report;
    }
    let mut etw = Etw::start(cfg, reasons);
    report.etw_present_active = etw.present_active();
    report.etw_dpc_active = etw.dpc_active();
    let mut pdh = Sampler::new(cfg, expected_exe, reasons);
    let step = u64::from(cfg.interval_ms);
    let duration = u64::from(cfg.duration_secs) * 1000;
    let mut due = step;
    let mut missed = 0;
    let mut previews = Vec::new();
    let mut automatic_peaks = Vec::new();
    report.started_at_utc = now();
    let origin = Instant::now();
    etw.begin();
    loop {
        let deadline = due.min(duration);
        if !wait(origin, Duration::from_millis(deadline), cancel) {
            break;
        }
        let mut sample = SessionSample {
            timestamp_utc: now(),
            offset_ms: origin.elapsed().as_millis() as u64,
            ..Default::default()
        };
        if let Some(gpu) = &mut gpu {
            gpu.sample(&mut sample);
        }
        let alternate = pdh.sample(&mut sample, &mut report.degraded_reasons);
        let pid = sample.target_pid;
        etw.drain(&mut sample, pid);
        if report.etw_present_active
            && let Some(pair) = AutomaticPeak::defer(&mut sample, alternate)
        {
            automatic_peaks.push((report.samples.len(), pair));
        }
        report.samples.push(sample);
        let last = report.samples.len() - 1;
        let first = etw.refresh_recent(&mut report.samples).unwrap_or(last);
        observe(&report, first);
        emit(Update::Sample(Box::new(report.samples[last].clone())));
        if let Some(spike) =
            rules::live(&report.samples, cfg, report.etw_dpc_active, ram_base_clock)
        {
            emit(Update::Spike(spike.clone()));
            previews.push(spike);
        }
        let elapsed = origin.elapsed().as_millis() as u64;
        if deadline >= duration || elapsed >= duration {
            break;
        }
        let next = next_tick(due, elapsed, step);
        missed += (next - due) / step - 1;
        due = next;
    }
    drop(observe);
    let reasons = &mut report.degraded_reasons;
    report.ended_at_utc = now();
    let end = Instant::now();
    report.cancelled = stopped();
    let frames = etw.finish(&mut report.samples, reasons);
    for (index, pair) in automatic_peaks {
        let sample = &mut report.samples[index];
        sample.top_background_process = pair.other_than(sample.frame_pid).cloned();
    }
    drop(pdh);
    drop(gpu);
    if missed > 0 {
        reasons.push(format!("Sampler:MissedIntervals={missed}"));
    }
    if !report.samples.is_empty() {
        let missing = report.samples.iter().filter(|s| s.target_missing).count();
        if missing > 0 {
            reasons.push(format!("Target:MissingSamples={missing}"));
        }
        if report
            .samples
            .iter()
            .all(|s| s.gpu_vram_usage_bytes.is_none())
        {
            reasons.push("DXGI:MemoryInfoUnavailable".into());
        }
        if !wait(end, Duration::from_secs(2), cancel) {
            report.cancelled = true;
            reasons.push("Events:PostWindowTruncated".into());
        }
        let events = Window::read(
            report.started_at_utc,
            report.ended_at_utc + crate::evidence::PAD,
            reasons,
        );
        events.apply(baseline, &mut report);
    }
    report.degraded_reasons.sort();
    report.degraded_reasons.dedup();
    rules::analyze(&mut report, &frames, ram_base_clock);
    // Buffered ETW events and newly written event records can change a
    // preview. Consumers upsert by offset; the final report is authoritative.
    for spike in &report.spikes {
        let same = previews
            .binary_search_by_key(&spike.offset_ms, |s| s.offset_ms)
            .is_ok_and(|i| previews[i] == *spike);
        if !same {
            emit(Update::Spike(spike.clone()));
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancel_before_start_opens_no_collectors() {
        let r = capture(
            SessionConfig::default(),
            None,
            &AtomicBool::new(true),
            |_| panic!(),
            |_, _| panic!(),
        );
        assert!(r.cancelled && r.samples.is_empty() && !r.etw_present_active && !r.etw_dpc_active);
    }
    #[test]
    fn deadlines_never_drift_or_replay_missed_slots() {
        assert_eq!(next_tick(200, 213, 200), 400);
        assert_eq!(next_tick(400, 855, 200), 1000);
        assert_eq!(next_tick(1000, 1200, 200), 1400);
    }

    #[test]
    fn automatic_present_replay_excludes_the_renderer_and_restores_the_runner_up() {
        let peak = |pid| BackgroundProcessPeak {
            pid,
            cpu_pct: 25.,
            ..Default::default()
        };
        for preview in [None, Some(7), Some(8)] {
            let mut sample = SessionSample {
                frame_pid: preview,
                top_background_process: Some(peak(7)),
                ..Default::default()
            };
            let pair = AutomaticPeak::defer(&mut sample, Some(peak(8))).unwrap();
            assert_eq!(
                sample.top_background_process.as_ref().map(|p| p.pid),
                preview.map(|pid| if pid == 7 { 8 } else { 7 })
            );
            for (final_pid, expected) in [(Some(7), 8), (Some(8), 7), (None, 7)] {
                sample.frame_pid = final_pid;
                sample.top_background_process = pair.other_than(final_pid).cloned();
                let spike = rules::live(
                    std::slice::from_ref(&sample),
                    &SessionConfig::default(),
                    false,
                    false,
                )
                .unwrap();
                assert_eq!(spike.trigger_metrics["bg_pid"], expected.to_string());
            }
        }
        let mut only_game = SessionSample {
            frame_pid: Some(7),
            top_background_process: Some(peak(7)),
            ..Default::default()
        };
        let config = SessionConfig::default();
        assert!(rules::live(std::slice::from_ref(&only_game), &config, false, false).is_none());
        let pair = AutomaticPeak::defer(&mut only_game, None).unwrap();
        assert!(only_game.top_background_process.is_none());
        assert!(pair.other_than(Some(7)).is_none());
    }
}
