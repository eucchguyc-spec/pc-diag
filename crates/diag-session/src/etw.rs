//! Read-only ETW. Event timestamps, never callback arrival times, select samples.
//! A real-time buffer can arrive after several ticks or only when the logger stops.
use diag_model::{SessionConfig, SessionSample};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(windows)]
mod native;

#[cfg(test)]
mod tests;

#[cfg(not(windows))]
mod native {
    use super::*;

    pub(super) struct Trace;
    impl Trace {
        pub(super) fn start(_: Kind, _: Arc<Mutex<Timeline>>, _: &mut Vec<String>) -> Option<Self> {
            None
        }
        pub(super) fn finish(self, _: &mut Vec<String>) {}
    }
    pub(super) fn clock() -> Option<i64> {
        None
    }
    pub(super) fn frequency() -> Option<i64> {
        None
    }
    pub(super) fn elevated() -> Result<bool, String> {
        Err("UnsupportedPlatform".into())
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Present,
    Dpc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    DxgiChain(u64),
    KernelWindow(u64),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Stream {
    pid: u32,
    source: Source,
}

#[derive(Clone, Copy)]
struct Frame {
    qpc: i64,
    stream: Stream,
}

#[derive(Clone, Copy)]
struct Peak {
    ticks: i64,
    routine: u64,
}

impl Peak {
    fn update(self, slot: &mut Option<Self>) -> bool {
        if slot.is_none_or(|old| self.ticks > old.ticks) {
            *slot = Some(self);
            return true;
        }
        false
    }
}

#[derive(Default)]
struct Window {
    end_ms: u64,
    pid: Option<u32>,
    frames: Vec<Frame>,
    peak: Option<Peak>,
    // A late buffer can change this bin and the first interval of the
    // following bin. Save one boundary frame for bounded live replay.
    dirty: bool,
    tail: Option<Frame>,
}

impl Window {
    fn record(
        &mut self,
        sample: &mut SessionSample,
        hz: i64,
        modules: &BTreeMap<u64, Module>,
        previous: &mut Option<Frame>,
        intervals: &mut Vec<f64>,
    ) {
        sample.max_dpc_us = self.peak.map(|p| p.ticks as f64 * 1_000_000.0 / hz as f64);
        sample.max_dpc_driver = self.peak.and_then(|p| {
            let (_, module) = modules.range(..=p.routine).next_back()?;
            (p.routine < module.end).then(|| module.name.clone())
        });

        sample.frame_pid = None;
        sample.fps_avg = None;
        sample.frame_time_p99_ms = None;
        sample.frame_time_max_ms = None;
        self.dirty = false;
        if previous.is_some_and(|f| self.pid != Some(f.stream.pid)) {
            *previous = None;
        }
        self.frames.sort_unstable_by_key(|f| f.qpc);
        let mut counts = BTreeMap::new();
        for f in &self.frames {
            let (count, last) = counts.entry(f.stream).or_insert((0usize, None));
            if last.replace(f.qpc) != Some(f.qpc) {
                *count += 1;
            }
        }
        // Prefer one DXGI swap chain when it has enough distinct events.
        // A lone DXGI callback (e.g. from an auxiliary window) must not
        // suppress a usable kernel stream. Never add the providers together.
        let Some((stream, _)) = counts.into_iter().max_by_key(|&(stream, (count, _))| {
            let continued = previous.is_some_and(|f| f.stream == stream);
            let dxgi = matches!(stream.source, Source::DxgiChain(_));
            (count > 1, count > 1 || continued, dxgi, count, continued)
        }) else {
            // A stall can span many ticks. Retain the interval's start only
            // while the same target remains bound. The empty tick itself
            // has no FPS and must never inherit a previous measurement.
            self.tail = *previous;
            return;
        };
        sample.frame_pid = Some(stream.pid);
        let start = intervals.len();
        for &frame in self.frames.iter().filter(|f| f.stream == stream) {
            if let Some(prev) = previous.replace(frame)
                && prev.stream == stream
                && frame.qpc > prev.qpc
            {
                intervals.push((frame.qpc - prev.qpc) as f64 * 1000.0 / hz as f64);
            }
        }
        self.tail = *previous;
        let ms = &intervals[start..];
        if !ms.is_empty() {
            sample.fps_avg = Some(1000.0 * ms.len() as f64 / ms.iter().sum::<f64>());
            sample.frame_time_max_ms = ms.iter().copied().reduce(f64::max);
            let rank = (99 * ms.len()).div_ceil(100) - 1;
            sample.frame_time_p99_ms =
                Some(*ms.to_vec().select_nth_unstable_by(rank, f64::total_cmp).1);
        }
    }
}

struct Module {
    end: u64,
    name: String,
}

// One frame per observed event, one DPC peak per completed sample. Only
// events beyond the latest tick need temporary per-millisecond DPC buckets.
const MAX_FRAMES: usize = 1_048_576;
const MAX_PENDING_MS: usize = 8_192;
const MAX_MODULES: usize = 4_096;

#[derive(Default)]
struct Timeline {
    hz: i64,
    origin: Option<i64>,
    windows: Vec<Window>,
    pending: Vec<Frame>,
    pending_peaks: BTreeMap<u64, Peak>,
    modules: BTreeMap<u64, Module>,
    frames_seen: usize,
    overflow: bool,
}

impl Timeline {
    fn offset(&self, qpc: i64) -> Option<u64> {
        let delta = qpc.checked_sub(self.origin?)?;
        (delta >= 0).then(|| (delta as u128 * 1000).div_ceil(self.hz as u128) as u64)
    }

    fn present(&mut self, frame: Frame) {
        let Some(ms) = self.offset(frame.qpc) else {
            return;
        };
        if self.frames_seen >= MAX_FRAMES {
            self.overflow = true;
            return;
        }
        let pos = self.windows.partition_point(|w| w.end_ms < ms);
        if let Some(w) = self.windows.get_mut(pos) {
            if w.pid == Some(frame.stream.pid) {
                w.frames.push(frame);
                w.dirty = true;
                self.frames_seen += 1;
            }
        } else {
            self.pending.push(frame);
            self.frames_seen += 1;
        }
    }

    fn dpc(&mut self, qpc: i64, peak: Peak) {
        let Some(ms) = self.offset(qpc) else { return };
        let pos = self.windows.partition_point(|w| w.end_ms < ms);
        if let Some(w) = self.windows.get_mut(pos) {
            w.dirty |= peak.update(&mut w.peak);
        } else if self.pending_peaks.len() < MAX_PENDING_MS {
            let slot = self.pending_peaks.entry(ms).or_insert(peak);
            if peak.ticks > slot.ticks {
                *slot = peak;
            }
        } else {
            self.overflow = true;
        }
    }

    fn tick(&mut self, sample: &mut SessionSample, pid: Option<u32>, previous: &mut Option<Frame>) {
        let mut window = Window {
            end_ms: sample.offset_ms,
            pid,
            ..Default::default()
        };
        let end = self
            .origin
            .map(|origin| origin as i128 * 1000 + sample.offset_ms as i128 * self.hz as i128);
        self.pending.retain(|f| {
            if end.is_some_and(|end| f.qpc as i128 * 1000 > end) {
                return true;
            }
            // Between foreground windows Windows can return no PID. Never
            // borrow the desktop compositor's FPS for that interval.
            if pid == Some(f.stream.pid) {
                window.frames.push(*f);
            } else {
                self.frames_seen -= 1;
            }
            false
        });
        while self
            .pending_peaks
            .first_key_value()
            .is_some_and(|(&ms, _)| ms <= sample.offset_ms)
        {
            if let Some((_, peak)) = self.pending_peaks.pop_first() {
                peak.update(&mut window.peak);
            }
        }
        window.record(sample, self.hz, &self.modules, previous, &mut Vec::new());
        self.windows.push(window);
    }

    fn refresh_recent(
        &mut self,
        samples: &mut [SessionSample],
        previous: &mut Option<Frame>,
    ) -> Option<usize> {
        // The ETW timer has a one-second minimum, while the UI polls at
        // 100–500 ms. Correct the original bins, never the callback's tick.
        if samples.len() != self.windows.len() {
            return None;
        }
        let cutoff = self.windows.last()?.end_ms.saturating_sub(2_000);
        let lower = self.windows.len().saturating_sub(32);
        let start = lower
            + self.windows[lower..]
                .iter()
                .position(|w| w.dirty && w.end_ms >= cutoff)?;
        *previous = start.checked_sub(1).and_then(|i| self.windows[i].tail);
        let metrics = |s: &SessionSample| {
            (
                s.frame_pid,
                s.fps_avg,
                s.frame_time_p99_ms,
                s.frame_time_max_ms,
                s.max_dpc_us,
                s.max_dpc_driver.clone(),
            )
        };
        let mut first_change = None;
        let mut scratch = Vec::new();
        for (index, (window, sample)) in self.windows[start..]
            .iter_mut()
            .zip(&mut samples[start..])
            .enumerate()
        {
            let before = metrics(sample);
            scratch.clear();
            window.record(sample, self.hz, &self.modules, previous, &mut scratch);
            if before != metrics(sample) {
                first_change.get_or_insert(start + index);
            }
        }
        first_change
    }

    fn replay(&mut self, samples: &mut [SessionSample]) -> Vec<f64> {
        let mut previous = None;
        let mut intervals = Vec::new();
        for (w, sample) in self.windows.iter_mut().zip(samples) {
            w.record(
                sample,
                self.hz,
                &self.modules,
                &mut previous,
                &mut intervals,
            );
        }
        intervals
    }
}

fn lock(timeline: &Mutex<Timeline>) -> MutexGuard<'_, Timeline> {
    timeline.lock().unwrap_or_else(|err| err.into_inner())
}

// Gate both loggers, including stale-session queries. A Performance Log
// Users membership alone must never bypass the non-elevated PDH fallback.
fn permitted(
    config: &SessionConfig,
    reasons: &mut Vec<String>,
    elevated: impl FnOnce() -> Result<bool, String>,
) -> bool {
    let present = config.enable_etw_present;
    let dpc = config.enable_etw_dpc;
    let denied = if present || dpc {
        match elevated() {
            Ok(true) => None,
            Ok(false) => Some("NotElevated".to_owned()),
            Err(reason) => Some(reason),
        }
    } else {
        None
    };
    for (enabled, source, fallback) in [(present, "Present", ""), (dpc, "DPC", ":PDH")] {
        let cause = if enabled {
            denied.as_deref()
        } else {
            Some("Disabled")
        };
        if let Some(cause) = cause {
            let code = format!("ETW:{source}:{cause}{fallback}");
            if !reasons.contains(&code) {
                reasons.push(code);
            }
        }
    }
    (present || dpc) && denied.is_none()
}

pub(crate) struct Etw {
    present: Option<native::Trace>,
    dpc: Option<native::Trace>,
    timeline: Arc<Mutex<Timeline>>,
    previous: Option<Frame>,
}

impl Etw {
    pub(crate) fn start(config: &SessionConfig, reasons: &mut Vec<String>) -> Self {
        let allowed = permitted(config, reasons, native::elevated);
        let hz = if allowed {
            native::frequency().unwrap_or_default()
        } else {
            0
        };
        let timeline = Arc::new(Mutex::new(Timeline {
            hz,
            ..Default::default()
        }));
        if allowed && hz == 0 {
            reasons.push("ETW:QpcUnavailable:PDH".into());
        }
        let mut start = |enabled, kind| {
            if enabled && hz > 0 {
                native::Trace::start(kind, timeline.clone(), reasons)
            } else {
                None
            }
        };
        Self {
            present: start(config.enable_etw_present, Kind::Present),
            dpc: start(config.enable_etw_dpc, Kind::Dpc),
            timeline,
            previous: None,
        }
    }

    pub(crate) fn present_active(&self) -> bool {
        self.present.is_some()
    }
    pub(crate) fn dpc_active(&self) -> bool {
        self.dpc.is_some()
    }

    pub(crate) fn begin(&mut self) {
        lock(&self.timeline).origin = native::clock();
    }

    pub(crate) fn drain(&mut self, sample: &mut SessionSample, target_pid: Option<u32>) {
        if self.present_active() || self.dpc_active() {
            lock(&self.timeline).tick(sample, target_pid, &mut self.previous);
        }
    }

    /// Refresh the most recent completed bins in place, after the caller
    /// pushes the latest sample. Final replay still covers the entire trace.
    pub(crate) fn refresh_recent(&mut self, samples: &mut [SessionSample]) -> Option<usize> {
        lock(&self.timeline).refresh_recent(samples, &mut self.previous)
    }

    pub(crate) fn finish(
        self,
        samples: &mut [SessionSample],
        reasons: &mut Vec<String>,
    ) -> Vec<f64> {
        let present = self.present_active();
        let dpc = self.dpc_active();
        for trace in [self.present, self.dpc].into_iter().flatten() {
            trace.finish(reasons);
        }
        let mut data = lock(&self.timeline);
        let intervals = data.replay(samples);
        if data.overflow {
            reasons.push("ETW:CaptureLimit".into());
        }
        if present && !samples.is_empty() && intervals.is_empty() {
            reasons.push("ETW:Present:NoFrameIntervals".into());
        }
        if dpc && !samples.is_empty() {
            if samples.iter().all(|s| s.max_dpc_us.is_none()) {
                reasons.push("ETW:DPC:NoTimedEvents:PDH".into());
            } else if data.modules.is_empty() {
                reasons.push("ETW:DPC:NoKernelImages".into());
            }
        }
        intervals
    }
}
