//! Live telemetry. Channel identity comes from the board decoder only.
use super::*;
use crate::sensors::CYAN;
use diag_model::{KernelSensorSnapshot, TempReading};

fn number(value: Option<f32>, unit: &str) -> String {
    match value {
        Some(n) if n.is_finite() && unit == "V" => format!("{n:.3} V"),
        Some(n) if n.is_finite() => format!("{n:.1} {unit}"),
        _ => "N/A".into(),
    }
}

fn period(ms: u64) -> String {
    if ms.is_multiple_of(1000) {
        format!("{}s", ms / 1000)
    } else {
        format!("{ms}ms")
    }
}

fn summary_values(p: &KernelSensorSnapshot) -> [String; 4] {
    // Unmapped fan/thermistor channels must never be promoted to CPU_FAN or VRM.
    let vrm = p
        .board_temps
        .iter()
        .find(|t| t.label.eq_ignore_ascii_case("VRM") || t.label.eq_ignore_ascii_case("VRM MOS"));
    let fan = p
        .fans
        .iter()
        .find(|f| f.label.eq_ignore_ascii_case("CPU_FAN"));
    [
        number(p.cpu_package_temp_c, "°C"),
        number(p.cpu_package_power_w, "W"),
        number(vrm.map(|v| v.celsius), "°C"),
        fan.map_or_else(|| "N/A".into(), |f| format!("{} RPM", f.rpm)),
    ]
}

pub(super) fn summary(ui: &mut Ui, s: &State) {
    let Some(p) = s.sensors.reading() else { return };
    let labels = [
        "CPU Package",
        s.lang.t("封裝功耗", "Package power"),
        "VRM",
        "CPU_FAN",
    ];
    let values = summary_values(p);
    ui.separator();
    ui.columns(4, |cols| {
        for ((ui, label), value) in cols.iter_mut().zip(labels).zip(values) {
            ui.spacing_mut().item_spacing.y = 2.;
            theme::label(ui, label);
            let color = if value == "N/A" { MUTED } else { CYAN };
            ui.label(RichText::new(value).monospace().size(17.).color(color));
        }
    });
}

pub(super) fn panel(ui: &mut Ui, s: &mut State) {
    let l = s.lang;
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        if !s.sensors.status.is_active() || s.sensors.pending.is_some() {
            let (caption, color) = s.sensors.label(l);
            ui.horizontal_wrapped(|ui| {
                if s.sensors.blocked() {
                    if ui
                        .add_enabled(
                            !s.sensors.checking,
                            egui::Button::new(l.t("重新檢查服務", "Recheck services")),
                        )
                        .clicked()
                    {
                        s.send(Action::RecheckGate);
                    }
                } else {
                    ui.add_enabled_ui(s.sensors.can_toggle(), |ui| {
                        if ui
                            .button(
                                l.t("啟用核心感測器 (PawnIO)", "Enable kernel sensors (PawnIO)"),
                            )
                            .clicked()
                        {
                            s.send(Action::Pawnio(true));
                        }
                    });
                }
                ui.label(RichText::new(caption).size(13.).color(color));
            });
            return;
        }
        let chip = s
            .sensors
            .reading()
            .and_then(|m| m.superio_chip.as_deref())
            .unwrap_or("N/A");
        let subtitle = format!("Super I/O   {chip}");
        let sample_time = s
            .sensors
            .reading()
            .map(|sample| crate::clock::get(ui).tagged(sample.sampled_at_utc, "%H:%M:%S"));
        let poll = format!(
            "{} ({})",
            l.t("即時輪詢", "Live"),
            period(s.sensors.interval_ms)
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("KERNEL SENSORS & COOLING")
                    .size(15.)
                    .strong()
                    .color(TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.checkbox(&mut s.sensors.live, poll).changed() && s.monitor.started {
                    s.actions.push(Action::SensorPeriod(
                        s.sensors.live.then_some(s.monitor.interval_ms),
                    ));
                }
                if ui.available_width() > 475.
                    && let Some(time) = sample_time
                {
                    ui.label(RichText::new(time).monospace().size(12.).color(MUTED));
                }
                ui.add_space(7.);
                ui.add(
                    egui::Label::new(RichText::new(&subtitle).monospace().size(13.).color(MUTED))
                        .truncate(),
                )
                .on_hover_text(&subtitle);
            });
        });
        ui.separator();
        let Some(p) = s.sensors.reading() else {
            theme::label(ui, l.t("等待讀數", "Awaiting sample"));
            return;
        };
        ui.spacing_mut().item_spacing.x = 20.;
        ui.columns(3, |cols| {
            for col in cols.iter_mut() {
                col.spacing_mut().item_spacing.y = 4.;
            }
            cpu(&mut cols[0], p, l);
            fans(&mut cols[1], p, l);
            board(&mut cols[2], p, l);
        });
    });
}

fn header(ui: &mut Ui, label: &str, unit: &str) {
    line(
        ui,
        [73., 27.],
        [Cell::new(label), Cell::number(unit)],
        26.,
        Row::Header,
    );
}
fn metric(ui: &mut Ui, label: &str, value: String, color: Color32) -> Response {
    let color = if value == "N/A" { MUTED } else { color };
    line(
        ui,
        [55., 45.],
        [Cell::new(label), Cell::number(value).tint(color)],
        23.,
        Row::Data,
    )
}
fn cpu(ui: &mut Ui, p: &KernelSensorSnapshot, l: Lang) {
    header(ui, l.t("CPU 核心感測", "CPU sensors"), &p.cpu_vendor);
    for (label, value, unit) in [
        (l.t("封裝溫度", "Package"), p.cpu_package_temp_c, "°C"),
        (l.t("最高核心溫度", "Max core"), p.cpu_max_core_temp_c, "°C"),
        (l.t("封裝功耗", "Package power"), p.cpu_package_power_w, "W"),
        ("Vcore", p.cpu_vcore_v, "V"),
    ] {
        metric(
            ui,
            label,
            number(value, unit),
            if unit == "°C" { CYAN } else { TEXT },
        );
    }
    if !p.cpu_core_temps.is_empty() {
        ui.collapsing(
            RichText::new(format!(
                "{}  ·  {}",
                l.t("各核心溫度", "Core temperatures"),
                p.cpu_core_temps.len()
            ))
            .color(BLUE),
            |ui| {
                temperatures(ui, &p.cpu_core_temps, "Core");
            },
        );
    }
}
fn fans(ui: &mut Ui, p: &KernelSensorSnapshot, l: Lang) {
    header(ui, l.t("風扇轉速", "Fan speed"), "RPM");
    let peak = p.fans.iter().map(|f| f.rpm).max().unwrap_or(0);
    if peak == 0 {
        metric(ui, "Fan", "N/A".into(), MUTED);
        return;
    }
    for fan in &p.fans {
        let response = metric(ui, &fan.label, fan.rpm.to_string(), GREEN);
        let r = response.rect;
        let left = r.left() + 7.;
        let right = r.right() - 7.;
        let y = r.bottom() - 0.5;
        let end = left + (right - left) * fan.rpm as f32 / peak as f32;
        ui.painter().hline(left..=right, y, (2., theme::OUTLINE));
        ui.painter()
            .hline(left..=end, y, (2., GREEN.gamma_multiply(0.75)));
        response.on_hover_text(format!("{}   /   {peak} RPM", fan.rpm));
    }
}
fn temperatures(ui: &mut Ui, items: &[TempReading], fallback: &str) {
    if items.is_empty() {
        metric(ui, fallback, "N/A".into(), MUTED);
    }
    for t in items {
        metric(ui, &t.label, number(Some(t.celsius), "°C"), CYAN);
    }
}
fn board(ui: &mut Ui, p: &KernelSensorSnapshot, l: Lang) {
    header(ui, l.t("主機板與記憶體", "Board & memory"), "°C");
    temperatures(ui, &p.board_temps, l.t("主機板", "Motherboard"));
    ui.separator();
    temperatures(ui, &p.dimm_temps, "DIMM");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generic_channels_stay_unmapped_and_missing_values_are_explicit() {
        let mut p = KernelSensorSnapshot {
            fans: vec![diag_model::FanReading {
                label: "Fan #1".into(),
                rpm: 803,
            }],
            board_temps: vec![TempReading {
                label: "TMPIN1".into(),
                celsius: 50.,
            }],
            ..Default::default()
        };
        assert_eq!(summary_values(&p), ["N/A"; 4]);
        p.fans[0].label = "CPU_FAN".into();
        p.board_temps[0].label = "VRM MOS".into();
        p.cpu_package_temp_c = Some(38.);
        assert_eq!(summary_values(&p), ["38.0 °C", "N/A", "50.0 °C", "803 RPM"]);
        assert_eq!(period(1000), "1s");
        assert_eq!(period(1250), "1250ms");
    }
}
