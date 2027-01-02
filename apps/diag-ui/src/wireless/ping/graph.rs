//! Draw the latest minute. Keep unresponsive hosts as gaps so a loss
//! never becomes a zero-latency point or a fabricated line segment.
use super::*;
use diag_model::PingSample as Sample;
use egui::{Align2, FontId, Pos2, Rect, Sense, Shape, pos2, vec2};
use theme::charts::{READ, WRITE};

fn limit(baseline: Option<f64>, delta: f64) -> Option<f64> {
    baseline.map(|value| (value + delta).max(20.))
}

fn points(sample: &Sample, delta: f64) -> [(Option<f64>, Option<f64>); 2] {
    [
        (
            sample.gateway_rtt_ms,
            limit(sample.gateway_baseline_ms, delta),
        ),
        (
            sample.public_rtt_ms,
            limit(sample.public_baseline_ms, delta),
        ),
    ]
}

fn hover_slot(x: f32, rect: Rect, count: usize) -> usize {
    let t = ((x - rect.left()) / rect.width().max(1.)).clamp(0., 1.);
    (t * count.saturating_sub(1) as f32).round() as usize
}

fn clock(ui: &Ui, s: &Sample) -> String {
    u64::try_from(s.timestamp_ms)
        .ok()
        .filter(|&v| v < 253_402_300_800_000)
        .and_then(|ms| std::time::UNIX_EPOCH.checked_add(Duration::from_millis(ms)))
        .map_or_else(
            || format!("#{}", s.seq),
            |stamp| crate::clock::get(ui).plain(stamp.into(), "%H:%M:%S%.3f"),
        )
}

fn reading(l: Lang, value: Option<f64>) -> String {
    value.map_or_else(|| l.t("逾時", "Timeout").into(), |v| format!("{v:.3} ms"))
}

fn tip(ui: &mut Ui, l: Lang, s: &Sample, custom: bool) {
    theme::mono(
        ui,
        &format!(
            "#{} · {} {}",
            s.seq,
            clock(ui, s),
            crate::clock::zone(ui, l)
        ),
    );
    for (name, ms) in [
        ("Gateway", s.gateway_rtt_ms),
        (l.t("公網", "Public"), s.public_rtt_ms),
        (l.t("遊戲", "Game"), s.custom_rtt_ms),
    ]
    .into_iter()
    .take(if custom { 3 } else { 2 })
    {
        ui.label(
            RichText::new(format!("{name}  {}", reading(l, ms)))
                .monospace()
                .color(if ms.is_some() { TEXT_PRIMARY } else { ERR }),
        );
    }
}

pub(super) fn show(ui: &mut Ui, l: Lang, r: &Report) {
    let count = (60_000 / r.config.interval_ms.max(1)).clamp(1, 600) as usize;
    let samples = &r.samples[r.samples.len().saturating_sub(count)..];
    let Some(first) = samples.first() else {
        return;
    };
    let n = samples.len();
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(READ, "━  Gateway");
        ui.colored_label(WRITE, l.t("━  公網", "━  Public"));
        theme::label(
            ui,
            l.t(
                "虛線 · Spike 門檻    紅點 · 逾時",
                "Dashed · spike threshold    Red · timeout",
            ),
        );
        theme::label(
            ui,
            &format!(
                "{}  {} → {}",
                crate::clock::zone(ui, l),
                clock(ui, first),
                clock(ui, &samples[n - 1])
            ),
        );
    });
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), 168.), Sense::hover());
    if !ui.is_rect_visible(area) || area.width() < 90. {
        return;
    }
    let rect = Rect::from_min_max(area.min + vec2(52., 12.), area.max - vec2(9., 14.));
    let painter = ui.painter_at(area);
    let delta = r.config.spike_delta_ms;
    let peak = samples
        .iter()
        .flat_map(|s| points(s, delta))
        .flat_map(|(ms, threshold)| [ms, threshold])
        .flatten()
        .fold(10., f64::max);
    let max = (peak * 1.08 / 4.).ceil() * 4.;
    let x = |i: usize| {
        if n == 1 {
            rect.center().x
        } else {
            rect.left() + rect.width() * i as f32 / (n - 1) as f32
        }
    };
    let y = |v: f64| rect.bottom() - rect.height() * (v / max).clamp(0., 1.) as f32;
    for tick in 0..=4 {
        let amount = max * f64::from(tick) / 4.;
        painter.hline(rect.x_range(), y(amount), (1., theme::BORDER_HAIRLINE));
        painter.text(
            pos2(rect.left() - 9., y(amount)),
            Align2::RIGHT_CENTER,
            format!("{amount:.0}"),
            FontId::monospace(11.),
            TEXT_MUTED,
        );
    }
    // Submit each contiguous series once. Two heights distinguish coincident losses.
    for (channel, color) in [READ, WRITE].into_iter().enumerate() {
        let mut line = Vec::<Pos2>::with_capacity(n);
        let mut thresholds = Vec::<Pos2>::with_capacity(n);
        let flush = |path: &mut Vec<Pos2>| {
            if path.len() > 1 {
                painter.line(std::mem::take(path), (1.5, color));
            } else if let Some(point) = path.pop() {
                painter.circle_filled(point, 1.8, color);
            }
        };
        for (i, sample) in samples.iter().enumerate() {
            let (rtt, threshold) = points(sample, delta)[channel];
            if let Some(v) = threshold {
                thresholds.push(pos2(x(i), y(v)));
            }
            if let Some(v) = rtt {
                line.push(pos2(x(i), y(v)));
            } else {
                flush(&mut line);
                painter.circle_filled(pos2(x(i), rect.top() + channel as f32 * 7.), 2.7, ERR);
            }
        }
        flush(&mut line);
        if thresholds.len() > 1 {
            painter.extend(Shape::dashed_line(
                &thresholds,
                (1., color.gamma_multiply(0.55)),
                5.,
                4.,
            ));
        }
    }
    if let Some(pos) = response.hover_pos().filter(|pos| rect.contains(*pos)) {
        let i = hover_slot(pos.x, rect, n).min(n - 1);
        painter.vline(x(i), rect.y_range(), (1., TEXT_SECONDARY));
        for (idx, color) in [READ, WRITE].into_iter().enumerate() {
            if let Some(v) = points(&samples[i], delta)[idx].0 {
                painter.circle_filled(pos2(x(i), y(v)), 3., color);
            }
        }
        response.on_hover_ui_at_pointer(|ui| tip(ui, l, &samples[i], r.custom.is_some()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_sample_is_exact_for_endpoints_singletons_and_a_loss() {
        let r = Rect::from_min_size(pos2(50., 3.), vec2(120., 26.));
        assert_eq!(hover_slot(90., r, 1), 0);
        assert_eq!(hover_slot(0., r, 3), 0);
        assert_eq!(hover_slot(110., r, 3), 1);
        assert_eq!(hover_slot(200., r, 3), 2);
        let s = Sample {
            gateway_baseline_ms: Some(1.),
            public_baseline_ms: Some(90.),
            public_rtt_ms: Some(3.251),
            ..Default::default()
        };
        assert_eq!(
            points(&s, 10.),
            [(None, Some(20.)), (Some(3.251), Some(100.))]
        );
        assert_eq!(reading(Lang::Zh, s.gateway_rtt_ms), "逾時");
        assert_eq!(reading(Lang::En, s.public_rtt_ms), "3.251 ms");
    }
}
