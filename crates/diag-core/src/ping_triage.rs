//! Deterministic latency analysis. All time and local evidence come from the caller.
use diag_model::{
    ActiveNetworkMedium as Medium, PingDiagnosisCategory as Category,
    PingDiagnosisVerdict as Verdict, PingLocalSnapshot, PingRoute, PingSample,
    PingTargetKind as Target, PingTargetStats as Stats, PingTestConfig, PingTestMode,
    PingTestReport, SpikeEventRecord as Spike,
};
use std::collections::VecDeque;

mod diagnosis;
pub use diagnosis::{diagnose, periodic_scan_detected};
#[cfg(test)]
mod tests;

fn median(ordered: &[f64]) -> Option<f64> {
    let n = ordered.len();
    if n == 0 {
        return None;
    }
    Some((ordered[(n - 1) / 2] + ordered[n / 2]) * 0.5)
}

fn valid(rtt: Option<f64>) -> Option<f64> {
    rtt.filter(|v| v.is_finite() && *v >= 0.)
}

/// P50 uses the ordinary sample median. Tail percentiles use nearest rank.
/// Timeout samples count towards loss, never as zero-millisecond responses.
pub fn target_stats(samples: impl IntoIterator<Item = Option<f64>>, spike_count: u64) -> Stats {
    let mut sent = 0;
    let mut values = Vec::new();
    for rtt in samples {
        sent += 1;
        if let Some(ms) = valid(rtt) {
            values.push(ms);
        }
    }
    let n = values.len();
    let mut s = Stats {
        sent,
        received: n as u64,
        spike_count,
        ..Stats::default()
    };
    if sent > 0 {
        s.loss_pct = 100. * (sent - s.received) as f64 / sent as f64;
    }
    if n == 0 {
        return s;
    }
    s.avg_ms = Some(values.iter().sum::<f64>() / n as f64);
    if n >= 2 {
        s.jitter_ms =
            Some(values.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (n - 1) as f64);
    }
    values.sort_unstable_by(f64::total_cmp);
    s.min_ms = values.first().copied();
    s.max_ms = values.last().copied();
    s.p50_ms = median(&values);
    s.p95_ms = Some(values[(95 * n).div_ceil(100) - 1]);
    s.p99_ms = Some(values[(99 * n).div_ceil(100) - 1]);
    s
}

pub fn is_spike(rtt: Option<f64>, baseline: Option<f64>, delta: f64) -> bool {
    valid(rtt).is_none_or(|r| r >= 20. && baseline.is_some_and(|b| r >= b + delta))
}

#[derive(Default)]
struct Baseline(VecDeque<f64>);
impl Baseline {
    fn advance(&mut self, rtt: Option<f64>) -> Option<f64> {
        let mut sorted = [0.; 30];
        let used = &mut sorted[..self.0.len()];
        for (d, s) in used.iter_mut().zip(&self.0) {
            *d = *s;
        }
        used.sort_unstable_by(f64::total_cmp);
        let before = median(used);
        if let Some(r) = valid(rtt) {
            if self.0.len() == 30 {
                self.0.pop_front();
            }
            self.0.push_back(r);
        }
        before
    }
}

/// Only provider metadata enters the report. Never include XML payloads.
#[derive(Clone, Debug)]
pub struct NearbyEvent {
    pub timestamp_ms: i64,
    pub label: String,
    pub wifi_scan_or_roam: bool,
}

pub fn correlate(spike: &mut Spike, events: &[NearbyEvent]) {
    for e in events {
        let gap = spike.timestamp_ms.abs_diff(e.timestamp_ms);
        if gap > 5000 {
            continue;
        }
        if e.wifi_scan_or_roam {
            if gap > 3000 || !matches!(spike.medium_snapshot, Medium::Wifi { .. }) {
                continue;
            }
            spike.wifi_scan_detected = true;
        }
        if spike.correlated_events.len() < 16 && !spike.correlated_events.contains(&e.label) {
            spike.correlated_events.push(e.label.clone());
        }
    }
}

pub struct PingWindow {
    cfg: PingTestConfig,
    route: PingRoute,
    mode: PingTestMode,
    duration: u64,
    baseline: [Baseline; 3],
    previous: Option<PingLocalSnapshot>,
    samples: VecDeque<PingSample>,
    spikes: VecDeque<Spike>,
    total: u64,
}
impl PingWindow {
    pub fn new(cfg: PingTestConfig, route: PingRoute, mode: PingTestMode, duration: u64) -> Self {
        Self {
            cfg,
            route,
            mode,
            duration,
            baseline: Default::default(),
            previous: None,
            samples: VecDeque::new(),
            spikes: VecDeque::new(),
            total: 0,
        }
    }

    pub fn push(
        &mut self,
        mut s: PingSample,
        local: PingLocalSnapshot,
        local_time: impl FnOnce(i64) -> String,
    ) {
        let custom = self.route.custom_ip.is_some();
        s.gateway_rtt_ms = valid(s.gateway_rtt_ms);
        s.public_rtt_ms = valid(s.public_rtt_ms);
        s.custom_rtt_ms = valid(s.custom_rtt_ms).filter(|_| custom);
        s.gateway_baseline_ms = self.baseline[0].advance(s.gateway_rtt_ms);
        s.public_baseline_ms = self.baseline[1].advance(s.public_rtt_ms);
        s.custom_baseline_ms = self.baseline[2].advance(s.custom_rtt_ms);
        let delta = self.cfg.spike_delta_ms;
        let g = is_spike(s.gateway_rtt_ms, s.gateway_baseline_ms, delta);
        let p = is_spike(s.public_rtt_ms, s.public_baseline_ms, delta);
        let c = custom && is_spike(s.custom_rtt_ms, s.custom_baseline_ms, delta);
        if g || p || c {
            let speed_dropped = matches!(local.medium, Medium::WiredLan { .. })
                && self
                    .route
                    .medium
                    .speed()
                    .zip(local.medium.speed())
                    .is_some_and(|(a, b)| b < a);
            let rssi = |m: &Medium| match m {
                Medium::Wifi { rssi_dbm, .. } => *rssi_dbm,
                _ => None,
            };
            let rssi_drop_dbm = self
                .previous
                .as_ref()
                .and_then(|v| rssi(&v.medium))
                .zip(rssi(&local.medium))
                .map(|(a, b)| a.saturating_sub(b).max(0));
            let mib_delta = if matches!(local.medium, Medium::WiredLan { .. }) {
                local
                    .mib
                    .zip(self.previous.as_ref().and_then(|v| v.mib))
                    .map(|(a, b)| a.delta(&b))
            } else {
                None
            };
            let time = local_time(s.timestamp_ms);
            let mut add = |target_kind, rtt_ms: Option<f64>, baseline_ms: Option<f64>| {
                self.spikes.push_back(Spike {
                    seq: s.seq,
                    timestamp_ms: s.timestamp_ms,
                    timestamp_local: time.clone(),
                    target_kind,
                    rtt_ms,
                    baseline_ms,
                    delta_ms: rtt_ms.zip(baseline_ms).map(|(v, b)| v - b),
                    public_rtt_ms: s.public_rtt_ms,
                    public_baseline_ms: s.public_baseline_ms,
                    medium_snapshot: local.medium.clone(),
                    mib_delta,
                    speed_dropped,
                    rssi_drop_dbm,
                    cpu_total_pct: local.cpu_total_pct,
                    cpu_max_core_pct: local.cpu_max_core_pct,
                    ..Default::default()
                });
            };
            if g {
                add(
                    if p { Target::Both } else { Target::Gateway },
                    s.gateway_rtt_ms,
                    s.gateway_baseline_ms,
                );
            } else if p {
                add(Target::Public, s.public_rtt_ms, s.public_baseline_ms);
            }
            if c {
                add(Target::Custom, s.custom_rtt_ms, s.custom_baseline_ms);
            }
        }
        self.previous = Some(local);
        self.total += 1;
        self.samples.push_back(s);
        if self.samples.len() > self.cfg.max_ring_samples.clamp(1, 36000)
            && let Some(expired) = self.samples.pop_front()
        {
            while self.spikes.front().is_some_and(|v| v.seq <= expired.seq) {
                self.spikes.pop_front();
            }
        }
    }

    pub fn pending_range(&self, after: u64, cutoff: i64) -> Option<(i64, i64, u64)> {
        let last = self.spikes.back()?;
        if last.seq <= after {
            return None;
        }
        let mut pending = self
            .spikes
            .iter()
            .rev()
            .take_while(|s| s.seq > after)
            .filter(|s| s.timestamp_ms <= cutoff);
        let end = pending.next()?;
        let start = pending.last().unwrap_or(end);
        Some((
            start.timestamp_ms.saturating_sub(5000),
            end.timestamp_ms.saturating_add(5000),
            end.seq,
        ))
    }
    pub fn attach(&mut self, after: u64, through: u64, events: &[NearbyEvent]) {
        for spike in self
            .spikes
            .iter_mut()
            .rev()
            .take_while(|s| s.seq > after)
            .filter(|s| s.seq <= through)
        {
            correlate(spike, events);
        }
    }
    pub fn report(&self, elapsed_secs: f64, live: bool) -> PingTestReport {
        let count = |target| {
            self.spikes
                .iter()
                .filter(|s| {
                    s.target_kind == target
                        || (s.target_kind == Target::Both && target != Target::Custom)
                })
                .count() as u64
        };
        let gateway = target_stats(
            self.samples.iter().map(|s| s.gateway_rtt_ms),
            count(Target::Gateway),
        );
        let public = target_stats(
            self.samples.iter().map(|s| s.public_rtt_ms),
            count(Target::Public),
        );
        let custom = self.route.custom_ip.is_some().then(|| {
            target_stats(
                self.samples.iter().map(|s| s.custom_rtt_ms),
                count(Target::Custom),
            )
        });
        let verdict = diagnose(&self.route, &gateway, &public, &self.spikes);
        let ns = if live { 600 } else { usize::MAX };
        let ne = if live { 256 } else { usize::MAX };
        PingTestReport {
            config: self.cfg.clone(),
            route: self.route.clone(),
            mode: self.mode,
            duration_secs: self.duration,
            elapsed_secs,
            samples: self
                .samples
                .iter()
                .skip(self.samples.len().saturating_sub(ns))
                .cloned()
                .collect(),
            spikes: self
                .spikes
                .iter()
                .skip(self.spikes.len().saturating_sub(ne))
                .cloned()
                .collect(),
            gateway,
            public,
            custom,
            verdict,
            samples_total: self.total,
            spike_events: self.spikes.len() as u64,
            current_medium: self
                .previous
                .as_ref()
                .map_or_else(|| self.route.medium.clone(), |v| v.medium.clone()),
            warnings: self.route.warnings.clone(),
            ..Default::default()
        }
    }
}
