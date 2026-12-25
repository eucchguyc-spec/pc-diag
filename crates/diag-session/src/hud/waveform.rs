//! A bounded slice of the collector's corrected bins. The HUD is latest-only,
//! so reconstructing the slice avoids losing samples when the compositor lags.
use diag_model::SessionReport;

#[derive(Clone, Debug, PartialEq)]
pub struct Waveform {
    pub(super) seconds: u8,
    max_gap_ms: u32,
    points: Vec<Point>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    age_ms: u32,
    values: [Option<f32>; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Metric {
    Fps,
    P99,
    Cpu,
    Gpu,
}

impl Metric {
    pub(super) const ALL: [Self; 4] = [Self::Fps, Self::P99, Self::Cpu, Self::Gpu];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Fps => "FPS",
            Self::P99 => "P99",
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
        }
    }

    pub(super) fn ceiling(self, wave: &Waveform) -> f32 {
        let steps: &[f32] = match self {
            Self::Fps => &[
                30., 60., 90., 120., 144., 180., 240., 300., 360., 480., 600., 1000.,
            ],
            Self::P99 => &[
                8., 12., 17., 25., 34., 50., 75., 100., 150., 250., 500., 1000.,
            ],
            Self::Cpu | Self::Gpu => return 100.,
        };
        let peak = wave
            .points
            .iter()
            .filter_map(|p| p.values[self as usize])
            .fold(0., f32::max);
        steps
            .iter()
            .copied()
            .find(|&v| v >= peak)
            .unwrap_or_else(|| (peak / 100.).ceil() * 100.)
    }
}

impl Waveform {
    pub fn from_report(report: &SessionReport, seconds: u8) -> Option<Self> {
        if !matches!(seconds, 5 | 10 | 30) {
            return None;
        }
        let last = report.samples.last()?;
        let pid = last.target_pid.filter(|_| !last.target_missing)?;
        let step = report.config.interval_ms.clamp(100, 500);
        let span = u32::from(seconds) * 1000;
        let mut points = Vec::with_capacity((span / step + 2) as usize);
        let percent = |x: &f32| (0.0..=100.0).contains(x);
        for sample in report.samples.iter().rev().take((span / 100 + 1) as usize) {
            let Some(age) = last.offset_ms.checked_sub(sample.offset_ms) else {
                break;
            };
            if age > u64::from(span) || sample.target_missing || sample.target_pid != Some(pid) {
                break;
            }
            let timed = report.etw_present_active && sample.frame_pid == Some(pid);
            let timing = |value: Option<f64>| {
                value
                    .map(|v| v as f32)
                    .filter(|v| timed && v.is_finite() && *v > 0.)
            };
            points.push(Point {
                age_ms: age as u32,
                values: [
                    timing(sample.fps_avg),
                    timing(sample.frame_time_p99_ms),
                    sample
                        .cpu_available
                        .then_some(sample.cpu_total_pct)
                        .filter(percent),
                    sample.gpu_3d_pct.filter(percent),
                ],
            });
        }
        points.reverse();
        Some(Self {
            seconds,
            max_gap_ms: step * 3 / 2,
            points,
        })
    }

    // Each physical column retains the whole vertical range intersected by
    // its line segments. A short spike survives even at 30 s / 100 ms.
    pub(super) fn columns(&self, metric: Metric, ceiling: f32, bins: &mut [Option<(f32, f32)>]) {
        bins.fill(None);
        if bins.len() < 2 {
            return;
        }
        let right = (bins.len() - 1) as f32;
        let mut previous: Option<(u32, f32, f32)> = None;
        let mut accumulate = |x: usize, a: f32, b: f32| {
            let (lo, hi) = bins[x].get_or_insert((a, a));
            *lo = lo.min(a).min(b);
            *hi = hi.max(a).max(b);
        };
        for point in &self.points {
            let Some(value) = point.values[metric as usize] else {
                previous = None;
                continue;
            };
            let x = right * (1. - point.age_ms as f32 / (f32::from(self.seconds) * 1000.));
            let y = (value / ceiling).clamp(0., 1.);
            if let Some((age, px, py)) = previous
                && age.saturating_sub(point.age_ms) <= self.max_gap_ms
                && x > px
            {
                let at = |pos: f32| py + (y - py) * ((pos - px) / (x - px)).clamp(0., 1.);
                for i in px.round() as usize..=x.round() as usize {
                    accumulate(i, at(i as f32 - 0.5), at(i as f32 + 0.5));
                }
            } else {
                accumulate(x.round() as usize, y, y);
            }
            previous = Some((point.age_ms, x, y));
        }
    }
}

#[cfg(test)]
mod tests;
