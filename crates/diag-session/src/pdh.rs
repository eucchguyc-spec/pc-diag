//! One primed query per session, collected on the sampling thread.
mod activity;
mod query;

use crate::windows_target::process_names;
use std::collections::HashMap;

use diag_model::{BackgroundProcessPeak, SessionConfig, SessionSample, SessionThresholds};
use windows::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount};

pub(crate) use activity::verify_selection;
use activity::{Activity, Target};
use query::{Counter, Query};

pub(crate) struct Sampler {
    query: Option<Query>,
    target: Target,
    thresholds: SessionThresholds,
    previous: HashMap<String, u32>,
    logical_cpus: u32,
}

fn note(reasons: &mut Vec<String>, message: &str) {
    if !reasons.iter().any(|reason| reason == message) {
        reasons.push(message.to_owned());
    }
}

impl Sampler {
    pub(crate) fn new(
        config: &SessionConfig,
        expected_exe: Option<&str>,
        reasons: &mut Vec<String>,
    ) -> Self {
        let mut query = Query::open(reasons);
        let mut baseline = Activity::default();
        // Rate counters require two collection timestamps. Keep PID associations
        // from the initial collection so the first timed sample is usable.
        if let Some(q) = &mut query
            && q.collect(reasons)
        {
            q.array(Counter::ProcessId, reasons, |name, pid| {
                baseline.identify(name, pid)
            });
        }
        // SAFETY: documented group selector, no handles or out pointers.
        let logical_cpus = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
        if logical_cpus == 0 {
            note(reasons, "Active processor count unavailable");
        }
        Self {
            query,
            target: Target::selected(config, expected_exe),
            thresholds: config.thresholds.clone(),
            previous: baseline.ids,
            logical_cpus,
        }
    }

    pub(crate) fn sample(
        &mut self,
        sample: &mut SessionSample,
        reasons: &mut Vec<String>,
    ) -> Option<BackgroundProcessPeak> {
        sample.cpu_available = false;
        sample.paging_available = false;
        let mut activity = Activity::default();
        if let Some(q) = &mut self.query
            && q.collect(reasons)
        {
            system_metrics(q, sample, reasons);
            q.array(Counter::ProcessId, reasons, |name, pid| {
                activity.identify(name, pid)
            });
            q.array(Counter::ProcessCpu, reasons, |name, pct| {
                activity.cpu(&self.previous, self.logical_cpus, name, pct)
            });
            activity.snapshot_if_needed(&self.target, reasons, process_names);
            q.array(Counter::Engines, reasons, |name, pct| {
                activity.engine(name, pct)
            });
        } else {
            activity.snapshot_if_needed(&self.target, reasons, process_names);
        }
        let foreground = match self.target {
            Target::Pid(_) | Target::Selected(_, _) => None,
            _ => activity.foreground_pid(),
        };
        let runner_up = activity.populate(
            sample,
            &self.target,
            foreground,
            std::process::id(),
            &self.thresholds,
        );
        self.previous = activity.ids;
        runner_up
    }
}

fn system_metrics(q: &mut Query, sample: &mut SessionSample, reasons: &mut Vec<String>) {
    let mut core_peak = None;
    q.array(Counter::Cores, reasons, |name, utility| {
        if let Some(index) = core_index(name) {
            update_peak(&mut core_peak, index, utility);
        }
    });
    if let (Some(total), Some((index, peak))) = (q.single(Counter::Total, reasons), core_peak) {
        sample.cpu_total_pct = total.min(100.) as f32;
        sample.cpu_max_single_core_pct = peak.min(100.) as f32;
        sample.cpu_max_core_index = index;
        sample.cpu_available = true;
    } else if core_peak.is_none() {
        note(reasons, "PDH per-core utility unavailable");
    }
    sample.cpu_perf_pct = q.single(Counter::Performance, reasons).map(|n| n as f32);
    if let Some(reads) = q.single(Counter::PageReads, reasons) {
        sample.hard_page_faults_per_sec = reads;
        sample.paging_available = true;
    }
    sample.dpc_time_pct = q.single(Counter::Dpc, reasons).map(|n| n.min(100.) as f32);
    sample.interrupt_time_pct = q
        .single(Counter::Interrupt, reasons)
        .map(|n| n.min(100.) as f32);

    let mut disk_peak = None;
    q.array(Counter::Disk, reasons, |name, seconds| {
        if let Some(index) = disk_index(name) {
            update_peak(&mut disk_peak, index, seconds * 1000.);
        }
    });
    if let Some((index, ms)) = disk_peak {
        sample.max_disk_index = Some(index);
        sample.max_disk_read_ms = Some(ms);
    }

    if let Some(luid) = sample.gpu_adapter_luid.as_deref().and_then(hex) {
        let mut dedicated = None;
        q.array(Counter::Dedicated, reasons, |name, bytes| {
            if adapter_luid(name) == Some(luid) && bytes < u64::MAX as f64 {
                dedicated = Some(dedicated.unwrap_or(0u64).saturating_add(bytes as u64));
            }
        });
        sample.gpu_adapter_dedicated_bytes = dedicated;
    }
}

fn update_peak<T: Copy + Ord>(peak: &mut Option<(T, f64)>, index: T, value: f64) {
    if value.is_finite() && peak.is_none_or(|(i, v)| value > v || (value == v && index < i)) {
        *peak = Some((index, value));
    }
}

fn core_index(name: &str) -> Option<u16> {
    // Encode the group and processor number without depending on row order.
    match name.split_once(',') {
        Some((group, cpu)) => {
            let cpu = cpu.parse::<u16>().ok()?;
            let start = group.parse::<u16>().ok()?.checked_mul(64)?;
            (cpu < 64).then(|| start.checked_add(cpu)).flatten()
        }
        None => name.parse().ok(),
    }
}

fn disk_index(name: &str) -> Option<u32> {
    name.split_ascii_whitespace().next()?.parse().ok()
}

fn hex(text: &str) -> Option<u64> {
    let value = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u64::from_str_radix(value, 16).ok()
}

fn adapter_luid(instance: &str) -> Option<u64> {
    let mut parts = instance.split('_');
    if !parts.next()?.eq_ignore_ascii_case("luid") {
        return None;
    }
    let high = u32::try_from(hex(parts.next()?)?).ok()?;
    let low = u32::try_from(hex(parts.next()?)?).ok()?;
    Some((u64::from(high) << 32) | u64::from(low))
}

#[cfg(test)]
mod tests;
