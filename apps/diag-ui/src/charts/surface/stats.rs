use super::*;
use std::collections::VecDeque;

fn capacity(bytes: u64) -> String {
    let n = bytes as f64;
    match bytes {
        0..1_000 => format!("{bytes} B"),
        1_000..1_000_000 => format!("{:.1} kB", n / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", n / 1e6),
        1_000_000_000..1_000_000_000_000 => format!("{:.1} GB", n / 1e9),
        _ => format!("{:.2} TB", n / 1e12),
    }
}

fn duration(seconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn eta(left: u64, bytes_per_second: f64) -> String {
    if bytes_per_second <= 0. || !bytes_per_second.is_finite() {
        return "—".into();
    }
    let seconds = (left as f64 / bytes_per_second).ceil();
    if seconds.is_finite() && seconds < u64::MAX as f64 {
        duration(seconds as u64)
    } else {
        "—".into()
    }
}

#[derive(Default)]
pub(super) struct Rate {
    // Time of checkpoint, covered bytes and actually read bytes. Large
    // unallocated ranges advance the former without increasing device I/O.
    samples: VecDeque<(u64, u64, u64)>,
}

impl Rate {
    fn update(&mut self, ms: u64, covered: u64, read: u64, running: bool) -> Option<(f64, f64)> {
        let samples = &mut self.samples;
        if !running
            || samples
                .back()
                .is_some_and(|&(time, c, r)| ms < time || covered < c || read < r)
        {
            samples.clear();
        }
        if !running {
            return None;
        }
        while samples
            .front()
            .is_some_and(|&(time, _, _)| ms - time > 5000)
        {
            samples.pop_front();
        }
        if samples.back().is_some_and(|last| last.0 == ms) {
            samples.pop_back();
        }
        samples.push_back((ms, covered, read));
        let &(time, c, r) = samples.front()?;
        if time == ms {
            return None;
        }
        let seconds = (ms - time) as f64 / 1000.;
        Some(((covered - c) as f64 / seconds, (read - r) as f64 / seconds))
    }
}

fn row(ui: &mut Ui, items: &[(&str, String, f32, Color32)]) -> egui::Response {
    let total: f32 = items.iter().map(|v| v.2).sum();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 41.), Sense::hover());
    let mut left = rect.left();
    for (label, text, weight, color) in items {
        let right = left + rect.width() * weight / total;
        let top = Rect::from_min_max(pos2(left, rect.top()), pos2(right - 4., rect.top() + 17.));
        let bottom = Rect::from_min_max(
            pos2(left, top.bottom() + 1.),
            pos2(right - 4., rect.bottom()),
        );
        fitted(
            ui.painter(),
            top,
            label,
            FontId::proportional(theme::SECTION_SIZE),
            MUTED,
        );
        fitted(
            ui.painter(),
            bottom,
            text,
            FontId::monospace(theme::DATA_SIZE),
            *color,
        );
        left = right;
    }
    response
}

pub(super) fn show(
    ui: &mut Ui,
    m: &SurfaceMap,
    rate: &mut Rate,
    l: Lang,
    active: bool,
    paused: bool,
) {
    let progress = (m.bytes_processed as f64 / m.bytes_total.max(1) as f64).clamp(0., 1.);
    ui.add(
        egui::ProgressBar::new(progress as f32)
            .desired_height(4.)
            .fill(theme::DATA_SERIES),
    );
    let running = active && !paused && !m.cooling && m.status == ScanStatus::Scanning;
    let rates = rate.update(m.elapsed_ms, m.bytes_processed, m.bytes_scanned, running);
    let remaining = eta(
        m.bytes_total.saturating_sub(m.bytes_processed),
        rates.filter(|r| r.1 > 0.).map_or(0., |r| r.0),
    );
    let speed = if (active && !running) || m.elapsed_ms == 0 || m.bytes_scanned == 0 {
        None
    } else {
        Some(rates.map_or(m.speed_mbps, |r| r.1 / 1e6))
    };
    let temp = value(m.temperature_c.map(|n| format!("{n} °C")));
    let metrics = [
        (
            l.t("已處理 / 總容量", "Covered / total"),
            format!(
                "{} / {}",
                capacity(m.bytes_processed),
                capacity(m.bytes_total)
            ),
            180.,
            TEXT,
        ),
        (
            l.t("已用時間 / 預估剩餘", "Elapsed / ETA"),
            format!("{} / {}", duration(m.elapsed_ms / 1000), remaining),
            186.,
            TEXT,
        ),
        (
            l.t("主掃描進度", "Main pass"),
            format!("{:.2}%", progress * 100.),
            81.,
            TEXT,
        ),
        (
            l.t("速度", "Read rate"),
            value(
                speed
                    .filter(|v| v.is_finite() && *v >= 0.)
                    .map(|v| format!("{v:.1} MB/s")),
            ),
            128.,
            TEXT,
        ),
        (
            if m.cooling {
                l.t("冷卻中", "Cooling")
            } else {
                l.t("溫度", "Temp")
            },
            temp,
            83.,
            if m.cooling { AMBER } else { TEXT },
        ),
        (
            l.t("複驗誤報", "False alarms"),
            m.reverified_false_positives.to_string(),
            95.,
            TEXT,
        ),
        (
            "P50 / P95  (ms)",
            format!(
                "{} / {}",
                value(
                    m.p50_ms
                        .filter(|v| v.is_finite())
                        .map(|n| format!("{n:.2}"))
                ),
                value(
                    m.p95_ms
                        .filter(|v| v.is_finite())
                        .map(|n| format!("{n:.2}"))
                )
            ),
            158.,
            TEXT,
        ),
    ];
    let response = if ui.available_width() >= 930. {
        row(ui, &metrics)
    } else {
        let first = row(ui, &metrics[..3]);
        row(ui, &metrics[3..]);
        first
    };
    response.on_hover_ui(|ui| {
        theme::mono(ui, &format!("{} / {} B", m.bytes_processed, m.bytes_total));
        theme::mono(
            ui,
            &format!("{}  {} B", l.t("實際讀取", "Read"), m.bytes_scanned),
        );
        if let Some(sector) = m.sector_size.filter(|&s| s > 0) {
            let end = m
                .bytes_processed
                .checked_sub(1)
                .map(|b| format!("0 – {}", b / u64::from(sector)));
            theme::mono(ui, &format!("LBA  {}   ·   {} B", value(end), sector));
        }
    });
    if m.mode == ScanMode::AllocatedOnly && m.bytes_processed > m.bytes_scanned {
        theme::label(
            ui,
            &format!(
                "{} {}  ·  {} {}",
                l.t("主掃描讀取", "Main pass read"),
                capacity(m.bytes_scanned),
                l.t("跳過未分配範圍", "Unallocated skipped"),
                capacity(m.bytes_processed - m.bytes_scanned)
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_capacity_and_elapsed_time() {
        assert_eq!(capacity(537_575_555_072), "537.6 GB");
        assert_eq!(capacity(4_000_787_030_016), "4.00 TB");
        assert_eq!(duration(3671), "01:01:11");
    }
    #[test]
    fn five_second_average_ignores_pauses_and_stale_samples() {
        let mut rate = Rate::default();
        assert_eq!(rate.update(0, 0, 0, true), None);
        rate.update(1000, 600, 0, true);
        let (covered, read) = rate.update(6000, 1000, 200, true).unwrap();
        assert_eq!((covered, read), (80., 40.));
        assert_eq!(eta(401, covered), "00:00:06");
        assert_eq!(rate.update(6010, 1000, 200, false), None);
        assert_eq!(rate.update(7100, 1000, 200, true), None);
        assert_eq!(rate.update(7200, 1000, 200, true), Some((0., 0.)));
        for speed in [0., -1., f64::NAN, f64::INFINITY, f64::MIN_POSITIVE] {
            assert_eq!(eta(401, speed), "—");
        }
        assert_eq!(rate.update(7000, 0, 0, true), None);
    }
}
