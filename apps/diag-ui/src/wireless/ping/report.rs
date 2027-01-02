use super::*;
use crate::views::{Cell, Row, line};
use diag_model::{PingTargetKind as Target, PingTargetStats as Stats, SpikeEventRecord as Spike};
use inspection::{pair, rows, split};

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{v:.1}"))
}

fn stats(ui: &mut Ui, l: Lang, r: &Report) {
    let width = ui.available_width();
    ScrollArea::horizontal()
        .id_salt("ping.stats")
        .show(ui, |ui| {
            ui.set_width(width.max(742.));
            ui.spacing_mut().item_spacing.y = 0.;
            let weights = [112., 66., 66., 66., 66., 66., 66., 68., 80., 61.];
            line(
                ui,
                weights,
                [
                    Cell::new(l.t("延遲 · ms", "RTT · ms")),
                    Cell::number("Min"),
                    Cell::number("Avg"),
                    Cell::number("P50"),
                    Cell::number("P95"),
                    Cell::number("P99"),
                    Cell::number("Max"),
                    Cell::number("Jitter"),
                    Cell::number(l.t("丟包率", "Loss")),
                    Cell::number("Spike"),
                ],
                theme::ROW_HEIGHT,
                Row::Header,
            );
            let mut row = |name: &str, ip: &str, s: &Stats| {
                let sent = s.sent > 0;
                let loss = if sent {
                    format!("{:.2}%", s.loss_pct)
                } else {
                    "—".into()
                };
                line(
                    ui,
                    weights,
                    [
                        Cell::code(name),
                        Cell::number(number(s.min_ms)),
                        Cell::number(number(s.avg_ms)),
                        Cell::number(number(s.p50_ms)),
                        Cell::number(number(s.p95_ms)),
                        Cell::number(number(s.p99_ms)),
                        Cell::number(number(s.max_ms)),
                        Cell::number(number(s.jitter_ms)),
                        Cell::number(loss).tint(if s.loss_pct > 0. { ERR } else { TEXT_PRIMARY }),
                        Cell::number(s.spike_count.to_string()).tint(if s.spike_count > 0 {
                            WARN
                        } else {
                            TEXT_PRIMARY
                        }),
                    ],
                    theme::ROW_HEIGHT,
                    Row::Data,
                )
                .on_hover_text(format!(
                    "{name}  {ip} · {} / {} {}",
                    s.received,
                    s.sent,
                    l.t("收到 / 送出", "received / sent")
                ));
            };
            row("Gateway", &r.route.gateway, &r.gateway);
            row(&r.route.public_ip, &r.route.public_ip, &r.public);
            if let Some(stats) = &r.custom {
                row(
                    l.t("遊戲", "Game"),
                    r.route.custom_ip.as_deref().unwrap_or("—"),
                    stats,
                );
            }
        });
}

fn verdict(ui: &mut Ui, l: Lang, r: &Report, running: bool) {
    let v = &r.verdict;
    let alert = r.spike_events > 0
        || r.public.loss_pct > 0.
        || r.gateway.loss_pct > 0.
        || r.custom.as_ref().is_some_and(|s| s.loss_pct > 0.);
    ui.horizontal_wrapped(|ui| {
        let label = if r.error.is_some() {
            l.t("測試失敗 · 部分結果", "Failed · partial results")
        } else if r.cancelled {
            l.t("已取消", "Cancelled")
        } else if r.collecting_events {
            l.t("核對同期事件", "Correlating events")
        } else if running {
            l.t("側錄中", "Capturing")
        } else {
            l.t("已完成", "Complete")
        };
        if r.error.is_some() {
            ui.colored_label(ERR, label);
        } else {
            theme::section_label(ui, label);
        }
        theme::mono(
            ui,
            &format!(
                "{} · {} ms · {} {}",
                elapsed(r.elapsed_secs),
                r.config.interval_ms,
                r.samples_total,
                l.t("筆", "samples")
            ),
        );
        if r.gateway.sent < r.samples_total {
            theme::label(
                ui,
                &format!(
                    "{} {}",
                    l.t("統計僅計最近樣本", "Statistics use the latest"),
                    r.gateway.sent
                ),
            );
        }
        theme::label(
            ui,
            &format!(
                "Gateway {} · {} {}",
                r.route.gateway,
                l.t("公網", "Public"),
                r.route.public_ip
            ),
        );
    });
    if let Some(error) = &r.error {
        theme::notice(ui, ERR, error);
    } else if !v.headline.is_empty() && !r.cancelled {
        let heading = l.t(
            &v.headline,
            match v.category {
                Category::Healthy => "Stable latency",
                Category::LocalWifiOrScan => "Local Wi-Fi or scanning",
                Category::LocalLanOrCable => "LAN or cable",
                Category::LocalSystemCpuLoad => "Local CPU load",
                Category::IspOrExternalRoute => "ISP or external route",
                Category::MixedOrInconclusive => "Mixed or inconclusive",
            },
        );
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(heading).strong().color(if alert {
                WARN
            } else {
                TEXT_PRIMARY
            }));
            if v.periodic_scan_detected {
                theme::label(
                    ui,
                    l.t(
                        "疑似 WLAN-AutoConfig 週期掃描",
                        "Possible periodic WLAN-AutoConfig scan",
                    ),
                );
            }
        });
        for evidence in &v.evidence {
            theme::label(ui, evidence);
        }
        if !v.next_checks.is_empty() {
            ui.collapsing(l.t("建議覆測", "Follow-up checks"), |ui| {
                for item in &v.next_checks {
                    theme::label(ui, item);
                }
            });
        }
    }
    for warning in r
        .warnings
        .iter()
        .filter(|warning| Some(*warning) != r.error.as_ref())
    {
        theme::notice(ui, WARN, warning);
    }
}

fn rtt(l: Lang, v: Option<f64>) -> String {
    v.map_or_else(|| l.t("丟包", "Loss").into(), |ms| format!("{ms:.1}"))
}

fn latency(l: Lang, s: &Spike) -> (String, egui::Color32) {
    let both = s.target_kind == Target::Both;
    let lost = s.rtt_ms.is_none() || (both && s.public_rtt_ms.is_none());
    let mut label = rtt(l, s.rtt_ms);
    if both {
        label.push_str(" / ");
        label.push_str(&rtt(l, s.public_rtt_ms));
    }
    (label, if lost { ERR } else { WARN })
}

fn context(l: Lang, s: &Spike) -> String {
    let mut text = match &s.medium_snapshot {
        Medium::WiredLan {
            link_speed_mbps, ..
        } => {
            let errors = s.mib_delta.as_ref().map_or_else(
                || "—".into(),
                |m| format!("+{} / +{}", m.in_errors, m.out_errors),
            );
            format!("LAN {} · {errors}", inspection::speed(*link_speed_mbps))
        }
        Medium::Wifi { rssi_dbm, .. } => {
            let rssi = rssi_dbm.map_or_else(|| "—".into(), |r| r.to_string());
            let scan = if s.wifi_scan_detected {
                l.t("掃描 / 漫遊", "Scan / roam")
            } else {
                "—"
            };
            format!("Wi-Fi {rssi} dBm · {scan}")
        }
        Medium::Unknown => "—".into(),
    };
    if s.speed_dropped {
        text.push_str(l.t(" · 降速", " · Slower link"));
    }
    text
}

fn events(ui: &mut Ui, l: Lang, r: &Report) {
    theme::group_gap(ui);
    ui.horizontal_wrapped(|ui| {
        theme::section_label(
            ui,
            l.t("跳 Ping 與丟包 · 本機時間", "Spikes & loss · Local time"),
        );
        theme::mono(ui, &format!("{} / {}", r.spikes.len(), r.spike_events));
        theme::label(
            ui,
            l.t(
                "雙跳按 Gateway / 公網排列 · CPU 合計 / 最高單核",
                "Both = gateway / public · CPU total / peak core",
            ),
        );
    });
    theme::divider(ui);
    if r.spikes.is_empty() {
        theme::label(
            ui,
            l.t("暫無跳 Ping 或丟包紀錄", "No spikes or losses recorded"),
        );
        return;
    }
    rows(ui, r.spikes.len(), 48., |ui, i, row| {
        let s = &r.spikes[r.spikes.len() - 1 - i];
        let (time, rest) = split(row, row.width() * 0.20);
        let (delay, rest) = split(rest, row.width() * 0.20);
        let (link, events) = split(rest, row.width() * 0.34);
        let target = match s.target_kind {
            Target::Gateway => "Gateway",
            Target::Public => l.t("公網", "Public"),
            Target::Custom => l.t("遊戲", "Game"),
            Target::Both => l.t("雙跳", "Both"),
        };
        let stamp = s
            .timestamp_local
            .split_ascii_whitespace()
            .find(|token| token.matches(':').count() >= 2)
            .unwrap_or(&s.timestamp_local);
        pair(ui, time, stamp, target, TEXT_PRIMARY);
        let (reading, color) = latency(l, s);
        let baseline = if s.target_kind == Target::Both {
            format!(
                "P50 {} / {}",
                number(s.baseline_ms),
                number(s.public_baseline_ms)
            )
        } else {
            format!("P50 {} · Δ {}", number(s.baseline_ms), number(s.delta_ms))
        };
        let unit =
            if s.rtt_ms.is_some() || (s.target_kind == Target::Both && s.public_rtt_ms.is_some()) {
                " ms"
            } else {
                ""
            };
        pair(ui, delay, &format!("{reading}{unit}"), &baseline, color);
        let cpu = format!(
            "CPU {} / {} %",
            number(s.cpu_total_pct),
            number(s.cpu_max_core_pct)
        );
        let relevant = s.speed_dropped
            || s.wifi_scan_detected
            || s.mib_delta
                .as_ref()
                .is_some_and(|m| m.in_errors > 0 || m.out_errors > 0);
        pair(
            ui,
            link,
            &context(l, s),
            &cpu,
            if relevant { WARN } else { TEXT_PRIMARY },
        );
        let note = s.correlated_events.first().map_or("—", String::as_str);
        pair(
            ui,
            events,
            note,
            &format!(
                "{} {}",
                s.correlated_events.len(),
                l.t("同期事件", "events")
            ),
            TEXT_SECONDARY,
        );
        ui.interact(row, ui.id().with("ping-spike"), egui::Sense::hover())
            .on_hover_ui(|ui| {
                ui.set_max_width(490.);
                theme::mono(
                    ui,
                    &format!("{} · #{} · {target}", s.timestamp_local, s.seq),
                );
                theme::mono(ui, &format!("{reading}{unit} · {baseline}"));
                theme::mono(ui, &s.medium_snapshot.label());
                theme::mono(ui, &cpu);
                if let Some(m) = &s.mib_delta {
                    inspection::mib_delta(ui, l, m);
                }
                if let Some(db) = s.rssi_drop_dbm {
                    theme::mono(ui, &format!("RSSI ↓ {db} dB"));
                }
                for e in &s.correlated_events {
                    theme::label(ui, e);
                }
            });
    });
}

pub(super) fn show(ui: &mut Ui, l: Lang, r: &Report, running: bool) {
    verdict(ui, l, r, running);
    ui.add_space(6.);
    stats(ui, l, r);
    graph::show(ui, l, r);
    events(ui, l, r);
    ui.add_space(12.);
}
