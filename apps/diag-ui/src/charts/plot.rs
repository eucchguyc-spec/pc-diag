//! Shared monotonic time axis. Invalid counters break a polyline instead of
//! being replaced with a zero or interpolated through a sampling gap.
use crate::{
    state::Lang,
    theme::{self, AMBER, BORDER_HAIRLINE, MUTED, TEXT},
};
use diag_model::{SessionSample, SessionSpikeEvent};
use eframe::egui::{
    self, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Ui, pos2, vec2,
};

#[derive(Clone, Copy)]
enum Metric {
    Frame,
    Cpu,
    AdapterVram,
    LocalVram,
    DpcTime,
    DpcPct,
    Disk,
}

impl Metric {
    fn traces(samples: &[SessionSample]) -> [Self; 5] {
        // One source and unit per series. A transient failure in the adapter
        // counter must not appear as a sudden drop to the tool's DXGI usage.
        let vram = if samples.iter().any(|s| Self::AdapterVram.get(s).is_some())
            || !samples.iter().any(|s| Self::LocalVram.get(s).is_some())
        {
            Self::AdapterVram
        } else {
            Self::LocalVram
        };
        let dpc = if samples.iter().any(|s| Self::DpcTime.get(s).is_some()) {
            Self::DpcTime
        } else {
            Self::DpcPct
        };
        [Self::Frame, Self::Cpu, vram, dpc, Self::Disk]
    }

    fn label(self, l: Lang) -> &'static str {
        match self {
            Self::Frame => l.t("幀時間峰值", "Frame time max"),
            Self::Cpu => l.t("CPU 單核峰值", "CPU max core"),
            Self::AdapterVram => l.t("全卡顯存", "Adapter VRAM"),
            Self::LocalVram => l.t("本程式顯存", "App VRAM"),
            Self::DpcTime => "DPC / ISR",
            Self::DpcPct => "DPC · PDH",
            Self::Disk => l.t("磁碟讀取", "Disk read"),
        }
    }

    fn color(self) -> Color32 {
        match self {
            Self::Frame => theme::charts::READ,
            Self::Cpu => theme::charts::CPU,
            Self::AdapterVram | Self::LocalVram => theme::charts::VRAM,
            Self::DpcTime | Self::DpcPct => AMBER,
            Self::Disk => theme::charts::WRITE,
        }
    }
    fn percent(self) -> bool {
        matches!(
            self,
            Self::Cpu | Self::AdapterVram | Self::LocalVram | Self::DpcPct
        )
    }

    fn get(self, s: &SessionSample) -> Option<f64> {
        let ratio = |used: Option<u64>, budget: Option<u64>| {
            Some(used? as f64 * 100. / budget.filter(|&n| n > 0)? as f64)
        };
        let v = match self {
            Self::Frame => s.frame_time_max_ms?,
            Self::Cpu => {
                if s.cpu_available {
                    f64::from(s.cpu_max_single_core_pct)
                } else {
                    return None;
                }
            }
            Self::AdapterVram => {
                ratio(s.gpu_adapter_dedicated_bytes, s.gpu_adapter_capacity_bytes)?
            }
            Self::LocalVram => ratio(s.gpu_vram_usage_bytes, s.gpu_vram_budget_bytes)?,
            Self::DpcTime => s.max_dpc_us? / 1000.,
            Self::DpcPct => f64::from(s.dpc_time_pct?),
            Self::Disk => s.max_disk_read_ms?,
        };
        (v.is_finite() && v >= 0.).then_some(v)
    }

    fn format(self, n: f64) -> String {
        if self.percent() {
            format!("{n:.1}%")
        } else {
            format!("{n:.2} ms")
        }
    }
    fn scale(self, peak: f64) -> f64 {
        let base = match self {
            Self::Frame => 20.,
            Self::DpcPct => 5.,
            Self::DpcTime | Self::Disk => 1.,
            _ => 100.,
        };
        if peak <= base {
            return base;
        }
        let order = 10_f64.powf(peak.log10().floor());
        (peak / order).ceil() * order
    }
}

#[derive(Clone, Copy)]
struct TimeRange {
    start: u64,
    end: u64,
}

impl TimeRange {
    fn new(
        last_ms: u64,
        duration_secs: u32,
        window_secs: u32,
        active: bool,
        selected: Option<u64>,
    ) -> Self {
        let total = if active {
            last_ms.max(u64::from(duration_secs) * 1000)
        } else {
            last_ms
        };
        let width = if window_secs == 0 {
            total
        } else {
            u64::from(window_secs) * 1000
        }
        .max(1);
        let start = selected.map_or_else(
            || last_ms.saturating_sub(width),
            |t| {
                t.saturating_sub(width / 2)
                    .min(last_ms.saturating_sub(width))
            },
        );
        Self {
            start,
            end: start.saturating_add(width),
        }
    }
    fn contains(self, ms: u64) -> bool {
        (self.start..=self.end).contains(&ms)
    }
    fn x(self, ms: u64, r: Rect) -> f32 {
        r.left()
            + r.width()
                * (ms.saturating_sub(self.start) as f32 / (self.end - self.start).max(1) as f32)
    }
    fn time(self, x: f32, r: Rect) -> u64 {
        let f = ((x - r.left()) / r.width().max(1.)).clamp(0., 1.);
        self.start
            .saturating_add(((self.end - self.start) as f64 * f as f64).round() as u64)
    }
    fn visible(self, samples: &[SessionSample]) -> &[SessionSample] {
        let start = samples.partition_point(|s| s.offset_ms < self.start);
        let end = samples.partition_point(|s| s.offset_ms <= self.end);
        samples.get(start..end).unwrap_or_default()
    }
}

fn nearest(samples: &[SessionSample], ms: u64, tolerance: u64) -> Option<&SessionSample> {
    let i = samples.partition_point(|s| s.offset_ms < ms);
    let s = samples[i.saturating_sub(1)..(i + 1).min(samples.len())]
        .iter()
        .min_by_key(|s| s.offset_ms.abs_diff(ms))?;
    (s.offset_ms.abs_diff(ms) <= tolerance).then_some(s)
}

fn segment(p: &Painter, points: Vec<Pos2>, bottom: f32, color: Color32) {
    if points.is_empty() {
        return;
    }
    if points.len() == 1 {
        p.circle_filled(points[0], 1.8, color);
        return;
    }
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(points.len() * 2);
    mesh.indices.reserve((points.len() - 1) * 6);
    for pt in &points {
        let n = mesh.vertices.len() as u32;
        mesh.colored_vertex(*pt, color.gamma_multiply(0.08));
        mesh.colored_vertex(pos2(pt.x, bottom), color.gamma_multiply(0.01));
        if n > 0 {
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n, n - 1, n + 1);
        }
    }
    p.add(Shape::mesh(mesh));
    p.add(Shape::line(points, (1.45, color)));
}

pub(super) struct Plot<'a> {
    pub samples: &'a [SessionSample],
    pub spikes: &'a [SessionSpikeEvent],
    pub interval_ms: u32,
    pub duration_secs: u32,
    pub window_secs: u32,
    pub active: bool,
    pub lang: Lang,
}
const ROW: f32 = 58.;

impl Plot<'_> {
    pub fn show(&self, ui: &mut Ui, selected: &mut Option<u64>) {
        let last = self.samples.last().map_or(0, |s| s.offset_ms);
        let range = TimeRange::new(
            last,
            self.duration_secs,
            self.window_secs,
            self.active,
            *selected,
        );
        let samples = range.visible(self.samples);
        let rows = Metric::traces(self.samples);
        let height = ROW * rows.len() as f32;
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), height + 42.),
            egui::Sense::click(),
        );
        if !ui.is_rect_visible(rect) {
            return;
        }
        let graph = Rect::from_min_max(
            rect.min + vec2(188., 14.),
            pos2(rect.right() - 22., rect.top() + 14. + height),
        );
        if !graph.is_positive() {
            return;
        }
        let p = ui.painter_at(rect);
        let hover = response.hover_pos().filter(|pt| graph.contains(*pt));
        let interval = u64::from(self.interval_ms).max(1);
        let chosen = hover.and_then(|pt| nearest(samples, range.time(pt.x, graph), interval));
        if response.clicked() {
            *selected = chosen
                .map(|s| s.offset_ms)
                .filter(|ms| Some(*ms) != *selected);
        }
        let cursor = chosen.or_else(|| selected.and_then(|ms| nearest(samples, ms, interval)));
        let readout = cursor.or_else(|| samples.last());
        let ticks = if graph.width() > 600. { 6 } else { 4 };
        for n in 0..=ticks {
            let x = graph.left() + n as f32 / ticks as f32 * graph.width();
            p.vline(
                x,
                graph.bottom()..=graph.bottom() + 4.,
                (1., BORDER_HAIRLINE),
            );
            let ms = range.time(x, graph);
            let align = if n == 0 {
                Align2::LEFT_TOP
            } else if n == ticks {
                Align2::RIGHT_TOP
            } else {
                Align2::CENTER_TOP
            };
            p.text(
                pos2(x, graph.bottom() + 7.),
                align,
                format!("{:.1} s", ms as f64 / 1000.),
                FontId::monospace(12.),
                MUTED,
            );
        }
        let mut last_marker = None;
        for e in self.spikes.iter().filter(|e| range.contains(e.offset_ms)) {
            let x = range.x(e.offset_ms, graph);
            if last_marker.is_some_and(|last: f32| (x - last).abs() < 3.) {
                continue;
            }
            p.vline(x, graph.y_range(), (1., AMBER.gamma_multiply(0.23)));
            p.circle_filled(pos2(x, graph.top() - 5.), 2.5, AMBER);
            last_marker = Some(x);
        }
        if let Some(s) = cursor {
            let x = range.x(s.offset_ms, graph);
            p.vline(x, graph.y_range(), (1., TEXT.gamma_multiply(0.66)));
        }
        for (i, m) in rows.into_iter().enumerate() {
            let top = graph.top() + i as f32 * ROW;
            let row = Rect::from_min_size(pos2(graph.left(), top), vec2(graph.width(), ROW));
            p.hline(rect.x_range(), row.top(), (1., BORDER_HAIRLINE));
            let c = m.color();
            p.circle_filled(pos2(rect.left() + 5., top + 17.), 3., c);
            p.text(
                pos2(rect.left() + 17., top + 17.),
                Align2::LEFT_CENTER,
                m.label(self.lang),
                FontId::proportional(13.),
                MUTED,
            );
            let value = readout
                .and_then(|s| m.get(s))
                .map_or_else(|| "—".into(), |n| m.format(n));
            p.text(
                pos2(rect.left() + 17., top + 38.),
                Align2::LEFT_CENTER,
                value,
                FontId::monospace(14.),
                TEXT,
            );
            let Some(peak) = samples.iter().filter_map(|s| m.get(s)).reduce(f64::max) else {
                let empty = if self.samples.is_empty() {
                    self.lang.t("等待取樣", "Waiting for samples")
                } else {
                    self.lang.t("無讀數", "No data")
                };
                p.text(
                    row.center(),
                    Align2::CENTER_CENTER,
                    empty,
                    FontId::proportional(12.),
                    MUTED,
                );
                continue;
            };
            let scale = m.scale(peak);
            let axis = if m.percent() {
                format!("{scale:.0}%")
            } else {
                format!("{scale:.0}")
            };
            p.text(
                pos2(graph.left() - 10., top + 4.),
                Align2::RIGHT_TOP,
                axis,
                FontId::monospace(11.5),
                MUTED,
            );
            p.text(
                pos2(graph.left() - 10., row.bottom() - 4.),
                Align2::RIGHT_BOTTOM,
                "0",
                FontId::monospace(11.5),
                MUTED,
            );
            let track = row.shrink2(vec2(0., 6.));
            let y = |n: f64| track.bottom() - track.height() * (n / scale).clamp(0., 1.) as f32;
            let mut points = Vec::with_capacity(samples.len());
            let mut prev = None;
            for sample in samples {
                let gap =
                    prev.is_some_and(|t| sample.offset_ms.saturating_sub(t) > interval * 3 / 2);
                let n = m.get(sample);
                if gap || n.is_none() {
                    segment(&p, std::mem::take(&mut points), track.bottom(), c);
                }
                if let Some(n) = n {
                    points.push(pos2(range.x(sample.offset_ms, graph), y(n)));
                }
                prev = Some(sample.offset_ms);
            }
            segment(&p, points, track.bottom(), c);
            if let Some(s) = cursor
                && let Some(n) = m.get(s)
            {
                let pt = pos2(range.x(s.offset_ms, graph), y(n));
                p.circle_filled(pt, 4., theme::BG_CANVAS);
                p.circle_stroke(pt, 3.1, (1.8, c));
            }
        }
        p.hline(rect.x_range(), graph.bottom(), (1., BORDER_HAIRLINE));
        if let Some(s) = chosen {
            response.on_hover_ui_at_pointer(|ui| {
                theme::mono(
                    ui,
                    &format!(
                        "{} ms   ·   {}",
                        s.offset_ms,
                        crate::clock::get(ui).tagged(s.timestamp_utc, "%H:%M:%S%.3f")
                    ),
                );
                for m in rows {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(m.label(self.lang)).color(m.color()));
                        theme::mono(ui, &m.get(s).map_or_else(|| "—".into(), |v| m.format(v)));
                    });
                }
                if let Some(spike) = self.spikes.iter().find(|e| e.offset_ms == s.offset_ms) {
                    for tag in &spike.tags {
                        theme::mono(ui, &format!("{tag:?}"));
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_preserves_missing_data_and_does_not_mix_scope_or_units() {
        let mut first = SessionSample {
            max_dpc_us: Some(1750.),
            cpu_available: false,
            gpu_adapter_dedicated_bytes: Some(60),
            gpu_adapter_capacity_bytes: Some(80),
            ..Default::default()
        };
        let second = SessionSample {
            dpc_time_pct: Some(3.5),
            gpu_vram_usage_bytes: Some(0),
            gpu_vram_budget_bytes: Some(80),
            ..Default::default()
        };
        let rows = Metric::traces(&[first.clone(), second.clone()]);
        assert_eq!(rows[1].get(&first), None);
        assert_eq!(rows[2].get(&first), Some(75.));
        assert_eq!(rows[2].get(&second), None);
        assert_eq!(rows[3].get(&first), Some(1.75));
        assert_eq!(rows[3].get(&second), None);
        let fallback = Metric::traces(std::slice::from_ref(&second));
        assert_eq!(fallback[2].get(&second), Some(0.));
        assert_eq!(fallback[3].get(&second), Some(3.5));
        first.gpu_adapter_capacity_bytes = Some(0);
        assert_eq!(rows[2].get(&first), None);
    }

    #[test]
    fn rolling_axis_and_hover_do_not_bridge_missed_ticks() {
        let samples = [200, 400, 1400, 1600].map(|offset_ms| SessionSample {
            offset_ms,
            ..Default::default()
        });
        assert_eq!(nearest(&samples, 300, 200).unwrap().offset_ms, 200);
        assert!(nearest(&samples, 900, 200).is_none());
        let last = TimeRange::new(1600, 30, 1, true, None);
        assert_eq!(last.visible(&samples).len(), 2);
        let selection = TimeRange::new(1600, 30, 1, true, Some(200));
        assert_eq!(selection.visible(&samples).len(), 2);
        assert!(nearest(&[], 200, 200).is_none());
        let rect = Rect::from_min_size(pos2(10., 4.), vec2(550., 60.));
        assert_eq!(last.time(last.x(1400, rect), rect), 1400);
    }
}
