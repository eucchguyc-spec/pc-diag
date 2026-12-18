use super::*;
use diag_model::{BenchMetric, BenchProfileResult};
use egui::{Align2, FontId, Rect, Sense, pos2};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Unit {
    #[default]
    Mb,
    Gb,
    Iops,
    Us,
}

impl Unit {
    pub(super) const ALL: [Self; 4] = [Self::Mb, Self::Gb, Self::Iops, Self::Us];
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Mb => "MB/s",
            Self::Gb => "GB/s",
            Self::Iops => "IOPS",
            Self::Us => "μs",
        }
    }
    pub(super) fn value(self, m: &BenchMetric) -> f64 {
        match self {
            Self::Mb => m.mb_per_sec,
            Self::Gb => m.mb_per_sec / 1000.,
            Self::Iops => m.iops,
            Self::Us => m.latency_avg_us,
        }
    }
    pub(super) fn live(self, p: &BenchProgress, profile: BenchProfileKind) -> Option<f64> {
        match self {
            Self::Mb => Some(p.mb_per_sec),
            Self::Gb => Some(p.mb_per_sec / 1000.),
            Self::Iops => Some(p.mb_per_sec * 1e6 / f64::from(profile.block_bytes())),
            Self::Us => None, // In-flight latency cannot be inferred from throughput.
        }
    }
    fn format(self, n: f64) -> String {
        match self {
            Self::Iops => format!("{n:.0}"),
            Self::Gb => format!("{n:.3}"),
            _ => format!("{n:.2}"),
        }
    }
    fn secondary(self, m: &BenchMetric) -> String {
        match self {
            Self::Mb | Self::Gb => format!("{:.0} IOPS", m.iops),
            _ => format!("{:.2} MB/s", m.mb_per_sec),
        }
    }
}

pub(super) struct Matrix<'a> {
    pub config: &'a BenchConfig,
    pub unit: Unit,
    pub last: Option<&'a DriveBenchmarkReport>,
    pub progress: Option<&'a BenchProgress>,
    pub running: bool,
    pub ready: bool,
    pub key_width: f32,
    pub lang: Lang,
}

struct Cell<'a> {
    metric: Option<&'a BenchMetric>,
    active: Option<&'a BenchProgress>,
    value: Option<f64>,
    color: Color32,
}

fn find(
    rows: &[BenchProfileResult],
    kind: BenchProfileKind,
    writing: bool,
) -> Option<&BenchMetric> {
    let row = rows.iter().find(|row| row.profile == kind)?;
    if writing {
        row.write.as_ref()
    } else {
        row.read.as_ref()
    }
}

impl Matrix<'_> {
    fn sample(&self, k: BenchProfileKind, writing: bool) -> Cell<'_> {
        let active = self
            .progress
            .filter(|p| p.profile == Some(k) && p.writing == writing);
        let m = if self.config.mode == BenchMode::ReadOnlyRaw && writing {
            None
        } else if self.running {
            self.progress.and_then(|p| find(&p.completed, k, writing))
        } else {
            self.last.and_then(|r| find(&r.profiles, k, writing))
        };
        let value = match active {
            Some(p) => self.unit.live(p, k),
            None => m.map(|m| self.unit.value(m)),
        }
        .filter(|n| n.is_finite() && *n >= 0.);
        Cell {
            metric: m,
            active,
            value,
            color: if writing {
                theme::charts::WRITE
            } else {
                theme::charts::READ
            },
        }
    }

    pub(super) fn show(&self, ui: &mut Ui) -> Option<BenchProfileKind> {
        let width =
            (ui.available_width() - self.key_width - 2. * ui.spacing().item_spacing.x) * 0.5;
        let height = ((ui.ctx().content_rect().height() - 440.) * 0.25).clamp(54., 102.);
        let l = self.lang;
        let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
        theme::row(ui, header, false, false);
        let p = ui.painter_at(header);
        if let Some(progress) = self.progress {
            p.text(
                pos2(header.left() + self.key_width * 0.5, header.center().y),
                Align2::CENTER_CENTER,
                format!("{:.1}%", progress.progress_pct),
                FontId::monospace(12.),
                TEXT,
            );
        }
        let kinds = self.config.preset.profiles();
        let peak = [false, true].map(|write| {
            kinds
                .iter()
                .filter_map(|k| self.sample(*k, write).value)
                .fold(0., f64::max)
        });
        for (i, caption) in [l.t("讀取", "Read"), l.t("寫入", "Write")]
            .into_iter()
            .enumerate()
        {
            let center = header.left()
                + self.key_width
                + (i + 1) as f32 * ui.spacing().item_spacing.x
                + (i as f32 + 0.5) * width;
            p.text(
                pos2(center, header.center().y),
                Align2::CENTER_CENTER,
                format!("{caption}  ·  {}", self.unit.label()),
                FontId::proportional(theme::SECTION_SIZE),
                MUTED,
            );
        }
        let mut chosen = None;
        for &kind in kinds {
            ui.push_id(kind, |ui| {
                ui.horizontal(|ui| {
                    if self.trigger(ui, kind, height) {
                        chosen = Some(kind);
                    }
                    for (i, writing) in [false, true].into_iter().enumerate() {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(width, height), Sense::hover());
                        let cell = self.sample(kind, writing);
                        theme::row(ui, rect, response.hovered(), cell.active.is_some());
                        if let Some(m) = cell.metric {
                            response.on_hover_ui(|ui| {
                                let rows = if self.running {
                                    self.progress.map(|p| p.completed.as_slice())
                                } else {
                                    self.last.map(|r| r.profiles.as_slice())
                                };
                                if let Some(row) = rows.and_then(|v| v.iter().find(|r| r.profile == kind)) {
                                    ui.label(format!("{}   ·   {} {}",kind.label(),row.actual_threads,l.t("執行緒","threads")));
                                }
                                theme::mono(ui, &format!(
                                    "{:.2} MB/s  ·  {:.0} IOPS\nAvg {:.2} μs  ·  P99 {:.2} μs\n{} B  ·  {} ms",
                                    m.mb_per_sec, m.iops, m.latency_avg_us, m.latency_p99_us, m.bytes_transferred, m.elapsed_ms
                                ));
                            });
                        }
                        self.paint(ui, rect, cell, peak[i]);
                    }
                });
            });
        }
        chosen
    }

    fn trigger(&self, ui: &mut Ui, kind: BenchProfileKind, height: f32) -> bool {
        let active = self.progress.is_some_and(|p| p.profile == Some(kind));
        let button = ui.add_enabled(
            self.ready,
            Button::new("")
                .min_size(vec2(self.key_width, height))
                .frame(false)
                .selected(active),
        );
        button.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, self.ready, kind.label())
        });
        let hover = button.hovered() || button.has_focus();
        theme::row(ui, button.rect, hover, active);
        let p = ui.painter_at(button.rect);
        let (first, second) = kind.label().split_once(' ').unwrap_or((kind.label(), ""));
        let center = button.rect.center();
        let spacing = (height * 0.14).clamp(10., 13.);
        if self.ready {
            let tip = pos2(button.rect.left() + 10., center.y);
            let ink = if hover {
                theme::ACCENT
            } else {
                theme::TEXT_SECONDARY
            };
            p.add(egui::Shape::convex_polygon(
                vec![tip - vec2(2., 4.), tip + vec2(4., 0.), tip + vec2(-2., 4.)],
                ink,
                egui::Stroke::NONE,
            ));
        }
        let color = if self.ready || active { TEXT } else { MUTED };
        p.text(
            center - vec2(0., spacing),
            Align2::CENTER_CENTER,
            first,
            FontId::monospace(14.),
            color,
        );
        p.text(
            center + vec2(0., spacing),
            Align2::CENTER_CENTER,
            second,
            FontId::monospace(12.),
            MUTED,
        );
        let tip = format!(
            "{} · {} {}",
            kind.label(),
            self.lang.t("寫入", "Writes"),
            write_budget(self.config, true)
        );
        button.on_hover_text(tip).clicked()
    }

    fn paint(&self, ui: &Ui, r: Rect, c: Cell<'_>, peak: f64) {
        let p = ui.painter_at(r);
        let active = c.active.is_some();
        let title = c.value.map_or_else(|| "—".into(), |x| self.unit.format(x));
        let center = r.center();
        p.text(
            center
                - vec2(
                    0.,
                    if c.metric.is_some() || active {
                        r.height() * 0.135
                    } else {
                        0.
                    },
                ),
            Align2::CENTER_CENTER,
            title,
            FontId::monospace((r.height() * 0.4).clamp(24., 28.)),
            if c.value.is_some() {
                TEXT
            } else {
                theme::TEXT_MUTED
            },
        );
        let secondary = if let Some(v) = c.active {
            format!("Pass {}/{}  ·  {:.2} MB/s", v.pass, v.passes, v.mb_per_sec)
        } else if let Some(m) = c.metric {
            format!(
                "{}  ·  Avg/P99 {:.2}/{:.2} μs",
                self.unit.secondary(m),
                m.latency_avg_us,
                m.latency_p99_us
            )
        } else {
            return;
        };
        let text_size = if secondary.chars().count() as f32 * 7.0 > r.width() - 10. {
            11.
        } else {
            12.
        };
        p.text(
            center + vec2(0., r.height() * 0.21),
            Align2::CENTER_CENTER,
            secondary,
            FontId::monospace(text_size),
            if active { TEXT } else { MUTED },
        );
        if peak > 0.
            && let Some(value) = c.value
        {
            let ratio = (value / peak).clamp(0., 1.) as f32;
            let start = pos2(r.left(), r.bottom() - 2.);
            let width = r.width();
            p.rect_filled(
                Rect::from_min_size(start, vec2(width * ratio, 2.)),
                0.,
                c.color,
            );
        }
    }
}
