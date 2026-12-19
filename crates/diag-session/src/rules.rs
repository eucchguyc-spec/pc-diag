//! Causal previews and final, time-aligned replay of a completed recording.
//! All decisions use measured samples or input evidence. No hardware reads.
use chrono::TimeDelta;
use diag_model::{
    DiagnosticTag as Tag, RawEventRecord, SessionConfig, SessionReport, SessionSample,
    SessionSpikeEvent, SessionSummary, SessionThresholds,
};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

fn positive(n: f64) -> bool {
    n.is_finite() && n > 0.0
}

fn frame_stats(summary: &mut SessionSummary, frames: &[f64]) -> Option<f64> {
    let mut valid: Vec<_> = frames.iter().copied().filter(|&ms| positive(ms)).collect();
    let count = valid.len();
    summary.frame_count = count;
    summary.max_frame_time_ms = valid.iter().copied().reduce(f64::max);
    summary.fps_avg = None;
    summary.fps_1_percent_low = None;
    if count == 0 {
        return None;
    }
    // Weight each measured interval once, including partially filled ticks.
    let mean = valid.iter().sum::<f64>() / count as f64;
    let slow = count.div_ceil(100);
    valid.select_nth_unstable_by(slow - 1, |a, b| b.total_cmp(a));
    let slow_mean = valid[..slow].iter().sum::<f64>() / slow as f64;
    summary.fps_avg = Some(1000. / mean).filter(|&n| positive(n));
    summary.fps_1_percent_low = Some(1000. / slow_mean).filter(|&n| positive(n));
    positive(mean).then_some(mean)
}

type Evidence<'a> = (Tag, &'a RawEventRecord);

/// The caller has already filtered by provider, ID and pre-recording baseline.
/// Bind once to the nearest UTC tick. Prefer the earlier tick on an exact tie.
/// This keeps late log writes inside the two-second margin on the final tick.
fn aligned_events(report: &SessionReport) -> BTreeMap<usize, Vec<Evidence<'_>>> {
    let mut aligned = BTreeMap::<_, Vec<_>>::new();
    let summary = &report.summary;
    if report.samples.is_empty()
        || (summary.silent_tdr_events.is_empty() && summary.session_storage_events.is_empty())
    {
        return aligned;
    }
    // UTC can jump during a recording. Keep output ordered by monotonic sample
    // number, building the time index only when events actually exist.
    let mut times = report
        .samples
        .iter()
        .enumerate()
        .map(|(i, s)| (s.timestamp_utc, i))
        .collect::<Vec<_>>();
    times.sort_unstable();
    let margin = TimeDelta::seconds(2);
    for (tag, events) in [
        (Tag::SilentTdr, &summary.silent_tdr_events),
        (Tag::StorageReadStall, &summary.session_storage_events),
    ] {
        for event in events {
            let at = event.timestamp_utc;
            if report.started_at_utc - at > margin || at - report.ended_at_utc > margin {
                continue;
            }
            let after = times.partition_point(|&(time, _)| time < at);
            if let Some(&(_, index)) = times[after.saturating_sub(1)..(after + 1).min(times.len())]
                .iter()
                .min_by_key(|&&(time, _)| (time - at).abs())
            {
                aligned.entry(index).or_default().push((tag, event));
            }
        }
    }
    aligned
}

pub(crate) fn analyze(report: &mut SessionReport, frames: &[f64], ram_base_clock: bool) {
    let frame_mean = frame_stats(&mut report.summary, frames);
    // With multiple foreground processes, retain the overall FPS summary
    // but never judge a slow window against a different process's cadence.
    let mut targets = report
        .samples
        .iter()
        .filter(|s| s.frame_time_max_ms.is_some_and(positive))
        .map(|s| s.frame_pid.or(s.target_pid));
    let switched = targets
        .next()
        .is_some_and(|first| targets.any(|pid| pid != first));
    // A started logger can still yield no timed DPC/ISR events.
    let timed_dpc = report.etw_dpc_active
        && report
            .samples
            .iter()
            .any(|s| s.max_dpc_us.is_some_and(positive));
    let events = aligned_events(report);
    let detector = Detector {
        config: &report.config,
        timed_dpc,
        ram_base_clock,
        frame_mean: frame_mean.filter(|_| !switched),
    };
    let spikes: Vec<_> = (0..report.samples.len())
        .filter_map(|i| {
            detector.detect(
                &report.samples[..=i],
                events.get(&i).map_or(&[], Vec::as_slice),
            )
        })
        .collect();
    report.spikes = spikes;
    let summary = &mut report.summary;
    summary.sample_count = report.samples.len();
    summary.spike_count = report.spikes.len().try_into().unwrap_or(u32::MAX);
    summary.tag_counts.clear();
    for tag in report.spikes.iter().flat_map(|spike| &spike.tags) {
        let count = summary.tag_counts.entry(*tag).or_default();
        *count = count.saturating_add(1);
    }
}

/// ETW buffers can arrive after the current tick. The completed report is
/// authoritative and uses all intervals instead of the causal estimate.
pub(crate) fn live(
    samples: &[SessionSample],
    config: &SessionConfig,
    etw_dpc_active: bool,
    ram_base_clock: bool,
) -> Option<SessionSpikeEvent> {
    Detector {
        config,
        timed_dpc: etw_dpc_active,
        ram_base_clock,
        frame_mean: None,
    }
    .detect(samples, &[])
}

struct Detector<'a> {
    config: &'a SessionConfig,
    timed_dpc: bool,
    ram_base_clock: bool,
    frame_mean: Option<f64>,
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (total, n) = values
        .filter(|&x| positive(x))
        .fold((0., 0), |(sum, n), x| (sum + x, n + 1));
    (n > 0).then(|| total / f64::from(n))
}

impl Detector<'_> {
    fn detect(
        &self,
        samples: &[SessionSample],
        events: &[Evidence<'_>],
    ) -> Option<SessionSpikeEvent> {
        let (s, prior) = samples.split_last()?;
        let t = &self.config.thresholds;
        let mut spike = SessionSpikeEvent {
            timestamp_utc: s.timestamp_utc,
            offset_ms: s.offset_ms,
            ..Default::default()
        };
        // A rolling, strictly preceding 2 s baseline. The fixed bound also
        // keeps preview work constant if wall time jumps or ticks are missed.
        let recent = prior
            .iter()
            .rev()
            .take(20)
            .take_while(|p| s.offset_ms.saturating_sub(p.offset_ms) <= 2000);
        let perf = mean(recent.clone().filter_map(|p| p.cpu_perf_pct.map(f64::from)));
        gpu_and_clocks(&mut spike, s, t, perf);
        if let Some(max) = s.frame_time_max_ms.filter(|&x| positive(x)) {
            let baseline = self.frame_mean.or_else(|| {
                mean(
                    recent
                        .take_while(|p| {
                            p.frame_pid.or(p.target_pid) == s.frame_pid.or(s.target_pid)
                        })
                        .filter_map(|p| p.fps_avg.map(|n| 1000. / n)),
                )
                .or_else(|| s.fps_avg.filter(|&n| positive(n)).map(|n| 1000. / n))
            });
            if let Some(ms) = baseline.filter(|&ms| max > ms * t.frame_spike_factor) {
                spike.tags.push(Tag::FrameTimeSpike);
                spike
                    .trigger_metrics
                    .insert("frame_time_max_ms".into(), max.to_string());
                spike
                    .trigger_metrics
                    .insert("frame_time_avg_ms".into(), ms.to_string());
            }
        }
        cpu_and_io(&mut spike, s, self.config, self.timed_dpc);
        // Record the static DIMM condition once, independent of measured reads.
        if self.ram_base_clock && prior.is_empty() {
            spike.tags.extend([Tag::RamBaseClock, Tag::MemoryPaging]);
            spike
                .trigger_metrics
                .insert("memory_tag".into(), "RamBaseClock".into());
        }
        for (i, &(tag, event)) in events.iter().enumerate() {
            spike.tags.push(tag);
            let m = &mut spike.trigger_metrics;
            m.insert(
                format!("event_{i}"),
                format!("{}/{}", event.provider, event.event_id),
            );
            m.insert(format!("event_{i}_utc"), event.timestamp_utc.to_rfc3339());
            if let Some(code) = event.fields.get("Code").or_else(|| event.fields.get("P1")) {
                m.insert(format!("event_{i}_code"), code.clone());
            }
        }
        spike.tags.sort_unstable();
        spike.tags.dedup();
        (!spike.tags.is_empty()).then_some(spike)
    }
}

fn gpu_and_clocks(
    spike: &mut SessionSpikeEvent,
    s: &SessionSample,
    t: &SessionThresholds,
    perf: Option<f64>,
) {
    let m = &mut spike.trigger_metrics;
    // Compare like scopes only. QueryVideoMemoryInfo is process-local, while
    // the LUID-matched PDH counter measures dedicated usage for the adapter.
    for (metric, used, limit) in [
        (
            "vram_ratio",
            s.gpu_vram_usage_bytes,
            s.gpu_vram_budget_bytes,
        ),
        (
            "adapter_vram_ratio",
            s.gpu_adapter_dedicated_bytes,
            s.gpu_adapter_capacity_bytes,
        ),
    ] {
        if let Some((used, limit)) = used.zip(limit.filter(|&n| n != 0)) {
            let ratio = used as f64 / limit as f64;
            if ratio >= t.vram_ratio {
                spike.tags.push(Tag::VramSpillover);
                m.insert(metric.into(), ratio.to_string());
                if let Some(copy) = s.gpu_copy_pct.filter(|&n| n.is_finite() && n >= t.copy_pct) {
                    m.insert("gpu_copy_pct".into(), copy.to_string());
                }
            }
        }
    }
    if let Some(raw) = s
        .gpu_throttle_raw
        .filter(|&raw| diag_gpu::throttle_active(raw))
    {
        spike.tags.push(Tag::ThrottleActive);
        m.insert("gpu_throttle_raw".into(), format!("0x{raw:X}"));
    }
    if let Some((baseline, current)) =
        perf.zip(s.cpu_perf_pct.map(f64::from).filter(|&p| positive(p)))
    {
        let drop_pct = 100. * (baseline - current) / baseline;
        if drop_pct >= f64::from(t.cpu_perf_drop_pct) {
            spike.tags.push(Tag::ThrottleActive);
            m.insert("cpu_perf_pct".into(), current.to_string());
            m.insert("cpu_perf_baseline_pct".into(), baseline.to_string());
            m.insert("cpu_perf_drop_pct".into(), drop_pct.to_string());
        }
    }
    // Prefer the paired sensors before rounding either value to a degree.
    let delta = s
        .gpu_thermal_delta_c
        .or_else(|| Some(f64::from(s.gpu_hotspot_temp_c?) - f64::from(s.gpu_core_temp_c?)));
    if let Some(delta) = delta.filter(|&d| d.is_finite() && d >= f64::from(t.thermal_delta_c)) {
        spike.tags.push(Tag::ThermalDeltaHigh);
        m.insert("thermal_delta_c".into(), delta.to_string());
    }
}

fn cpu_and_io(
    spike: &mut SessionSpikeEvent,
    s: &SessionSample,
    config: &SessionConfig,
    timed_dpc: bool,
) {
    let t = &config.thresholds;
    let m = &mut spike.trigger_metrics;
    if let Some(us) = s.max_dpc_us.filter(|&us| us.is_finite() && us >= t.dpc_us) {
        spike.tags.push(Tag::DpcSpike);
        m.insert("max_dpc_us".into(), us.to_string());
        if let Some(name) = &s.max_dpc_driver {
            m.insert("dpc_driver".into(), name.clone());
        }
    } else if !timed_dpc
        && let Some(pct) = s.dpc_time_pct.filter(|&p| p.is_finite() && p >= t.dpc_pct)
    {
        spike.tags.push(Tag::DpcSpike);
        m.insert("dpc_time_pct".into(), pct.to_string());
    }
    if s.paging_available
        && s.hard_page_faults_per_sec.is_finite()
        && s.hard_page_faults_per_sec >= t.page_reads_per_sec
    {
        spike.tags.push(Tag::MemoryPaging);
        m.insert(
            "hard_page_faults_per_sec".into(),
            s.hard_page_faults_per_sec.to_string(),
        );
    }
    if let Some(ms) = s
        .max_disk_read_ms
        .filter(|&ms| ms.is_finite() && ms >= t.disk_read_ms)
    {
        spike.tags.push(Tag::StorageReadStall);
        m.insert("max_disk_read_ms".into(), ms.to_string());
        if let Some(index) = s.max_disk_index {
            m.insert("max_disk_index".into(), index.to_string());
        }
    }
    if s.cpu_available
        && s.cpu_max_single_core_pct.is_finite()
        && s.cpu_max_single_core_pct >= t.single_core_pct
        && (0.0..t.cpu_total_below_pct).contains(&s.cpu_total_pct)
    {
        spike.tags.push(Tag::CpuSingleCoreBottleneck);
        m.insert("cpu_total_pct".into(), s.cpu_total_pct.to_string());
        m.insert(
            "cpu_max_single_core_pct".into(),
            s.cpu_max_single_core_pct.to_string(),
        );
        m.insert(
            "cpu_max_core_index".into(),
            s.cpu_max_core_index.to_string(),
        );
    }
    if let Some(bg) = &s.top_background_process
        && s.target_pid != Some(bg.pid)
        && s.frame_pid != Some(bg.pid)
        && config.target_pid != Some(bg.pid)
        && ((bg.cpu_available && bg.cpu_pct.is_finite() && bg.cpu_pct >= t.background_cpu_pct)
            || (bg.gpu_available && bg.gpu_pct.is_finite() && bg.gpu_pct >= t.background_gpu_pct))
    {
        spike.tags.push(Tag::BackgroundContention);
        m.insert("bg_proc".into(), bg.name.clone());
        m.insert("bg_pid".into(), bg.pid.to_string());
        if bg.cpu_available && bg.cpu_pct.is_finite() {
            m.insert("bg_cpu_pct".into(), bg.cpu_pct.to_string());
        }
        if bg.gpu_available && bg.gpu_pct.is_finite() {
            m.insert("bg_gpu_pct".into(), bg.gpu_pct.to_string());
        }
    }
}
