use super::*;
use crate::{
    clock, jump,
    theme::{TEXT, TEXT_MUTED},
    views::{Cell, Row, line},
};
use diag_model::{AiGpuRow, GpuTelemetry, Severity};
use egui::{Align2, Color32, FontId, Sense};

fn tint(severity: Severity) -> Color32 {
    match severity {
        Severity::Info => TEXT,
        Severity::Warn => AMBER,
        Severity::Fail => RED,
    }
}

fn value(n: Option<impl std::fmt::Display>) -> String {
    n.map_or_else(|| "—".to_owned(), |v| v.to_string())
}

fn power(n: Option<f64>) -> String {
    n.map_or_else(|| "—".to_owned(), |v| format!("{v:.1}"))
}

pub(super) fn snapshot(t: &GpuTelemetry) -> String {
    format!(
        "{} °C  ·  VRAM / Hotspot  {} / {} °C  ·  {} W  ·  {} MHz",
        value(t.core_temp_c),
        value(t.memory_junction_temp_c),
        value(t.hotspot_temp_c),
        power(t.power_watts),
        value(t.graphics_clock_mhz)
    )
}

fn status(l: Lang, g: &AiGpuRow) -> String {
    let mut status = if g.paused {
        l.t("冷卻暫停", "Cooling").to_owned()
    } else {
        g.status.clone()
    };
    if !g.device.fp16 && !status.contains("FP16") {
        status.push_str(l.t("  FP16(模擬)", "  FP16 (emulated)"));
    }
    let flags = &g.reading.telemetry.throttle_reasons_flags;
    if !flags.is_empty() {
        status.push_str("  ");
        status.push_str(&flags.join(" · "));
    }
    status
}

fn summary_line(ui: &mut Ui, l: Lang, r: &Report) {
    let c = &r.config;
    ui.horizontal_wrapped(|ui| {
        let (status, ink) = match r.verdict {
            Some(Verdict::Failed) => ("FAIL", RED),
            Some(Verdict::AbortedByGuard) => ("ABORTED", RED),
            Some(Verdict::CancelledByUser) => (l.t("已停止", "Cancelled"), MUTED),
            Some(Verdict::Passed) => ("PASS", TEXT),
            Some(Verdict::CompletedWithWarnings) => ("WARN", AMBER),
            None => (l.t("執行中", "Running"), TEXT),
        };
        ui.label(RichText::new(status).monospace().color(ink));
        theme::mono(ui, &clock::get(ui).tagged(r.started_at, "%H:%M:%S"));
        theme::label(ui, mode_name(l, c.mode));
        if c.mode != Mode::PcieMatrixOnly {
            theme::mono(
                ui,
                &format!(
                    "VRAM {}% · FP16 {}% · Int4 {}%",
                    c.vram_pct,
                    c.fp16_ratio_pct,
                    100u32.saturating_sub(c.fp16_ratio_pct)
                ),
            );
        }
        theme::mono(ui, &elapsed(r.elapsed_secs));
    });
    if !r.status.is_empty() {
        ui.add(egui::Label::new(RichText::new(&r.status).color(MUTED)).truncate())
            .on_hover_text(&r.status);
    }
}

pub(super) fn tabs(ui: &mut Ui, l: Lang, tab: &mut Tab, report: Option<&Report>) {
    ui.horizontal_wrapped(|ui| {
        theme::tab_value(ui, tab, Tab::Monitor, l.t("即時監控", "Monitor"));
        theme::tab_value(ui, tab, Tab::Matrix, l.t("PCIe 頻寬矩陣", "PCIe matrix"));
        let alert = report.and_then(|r| {
            if r.error_count > 0 {
                Some(RED)
            } else if r.warning_count > 0 {
                Some(AMBER)
            } else {
                None
            }
        });
        if theme::count_tab(
            ui,
            *tab == Tab::Events,
            l.t("校驗與異常紀錄", "Checks & events"),
            report.map_or(0, |r| r.events.len()),
            alert,
        )
        .clicked()
        {
            *tab = Tab::Events;
        }
    });
}

pub(super) fn show(ui: &mut Ui, l: Lang, r: &Report, tab: &mut Tab) {
    summary_line(ui, l, r);
    tabs(ui, l, tab, Some(r));
    ui.add_space(5.);
    match tab {
        Tab::Monitor => live(ui, l, r),
        Tab::Matrix => matrix(ui, l, r),
        Tab::Events => events(ui, l, r),
    }
}

fn live(ui: &mut Ui, l: Lang, r: &Report) {
    let config = &r.config;
    if r.gpus.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            theme::section_label(ui, l.t("全卡總功耗", "Total GPU power"));
            let watts = r.total_watts;
            let limit = if config.total_enabled {
                format!("{:.0} W", config.max_total_gpu_watts)
            } else {
                l.t("關閉", "Off").into()
            };
            let ink =
                if config.total_enabled && watts.is_some_and(|v| v > config.max_total_gpu_watts) {
                    AMBER
                } else {
                    TEXT
                };
            ui.label(
                RichText::new(format!(
                    "{} W / {} {limit}",
                    power(watts),
                    l.t("熔斷線", "limit")
                ))
                .monospace()
                .color(ink),
            );
            if watts.is_none() {
                theme::label(ui, l.t("部分功耗缺值", "Incomplete readings"));
            }
            if let Some(peak) = r.peak_total_watts {
                theme::label(ui, &format!("{} {peak:.1} W", l.t("峰值", "Peak")));
            }
        });
    }
    if r.relay_ms.is_some() || r.relay_gbps.is_some() || r.max_sync_skew_ms.is_some() {
        ui.horizontal_wrapped(|ui| {
            if let Some(ms) = r.relay_ms {
                theme::label(ui, l.t("張量接力", "Tensor relay"));
                theme::mono(ui, &format!("{ms:.3} ms"));
            }
            if let Some(bw) = r.relay_gbps {
                theme::mono(ui, &format!("{bw:.3} GB/s"));
            }
            if let Some(ms) = r.max_sync_skew_ms {
                theme::label(ui, l.t("最大啟動時差", "Max start skew"));
                ui.label(
                    RichText::new(format!("{ms:.3} ms"))
                        .monospace()
                        .color(if ms >= 1. { AMBER } else { TEXT }),
                );
            }
        });
    }

    let width = ui.available_width();
    ScrollArea::horizontal()
        .id_salt("ai.monitor")
        .show(ui, |ui| {
            ui.set_width(width.max(960.));
            ui.spacing_mut().item_spacing.y = 0.;
            let weights = [54., 92., 88., 69., 67., 125., 70., 65., 92., 54., 185.];
            line(
                ui,
                weights,
                [
                    Cell::new("GPU"),
                    Cell::number(l.t("已用 MiB", "Used MiB")),
                    Cell::number("TFLOPS"),
                    Cell::number("tok/s"),
                    Cell::number(l.t("核心 °C", "Core °C")),
                    Cell::number("VRAM / Hotspot °C"),
                    Cell::number(l.t("功耗 W", "W")),
                    Cell::number(l.t("風扇 %", "Fan %")),
                    Cell::number("PCIe"),
                    Cell::number("SDC"),
                    Cell::new(l.t("狀態 / 降頻原因", "Status / throttle")),
                ],
                theme::ROW_HEIGHT,
                Row::Header,
            );
            for g in &r.gpus {
                let t = &g.reading.telemetry;
                let used = t.vram_used_bytes.map(|b| b >> 20);
                let rate = |value: f64| {
                    if config.mode == Mode::PcieMatrixOnly || (g.rounds == 0 && value == 0.) {
                        "—".to_owned()
                    } else {
                        format!("{value:.2}")
                    }
                };
                let status_ink = if g.sdc_error_count > 0 {
                    RED
                } else if g.paused {
                    AMBER
                } else {
                    TEXT
                };
                let heat = |v: Option<i32>, enabled: bool, limit: f64| {
                    if enabled && v.is_some_and(|temp| f64::from(temp) > limit) {
                        AMBER
                    } else {
                        TEXT
                    }
                };
                let hot = t
                    .hotspot_temp_c
                    .into_iter()
                    .chain(t.memory_junction_temp_c)
                    .max();
                let power_ink = if config.per_gpu_enabled
                    && t.power_watts.is_some_and(|v| v > config.max_per_gpu_watts)
                {
                    AMBER
                } else {
                    TEXT
                };
                line(
                    ui,
                    weights,
                    [
                        Cell::code(format!("#{}", g.device.gpu_index)),
                        Cell::number(value(used)),
                        Cell::number(rate(g.tflops)),
                        Cell::number(rate(g.tokens_per_sec)),
                        Cell::number(value(t.core_temp_c)).tint(heat(
                            t.core_temp_c,
                            config.core_enabled,
                            config.max_core_temp_c,
                        )),
                        Cell::number(format!(
                            "{} / {}",
                            value(t.memory_junction_temp_c),
                            value(t.hotspot_temp_c)
                        ))
                        .tint(heat(
                            hot,
                            config.vram_enabled,
                            config.max_vram_or_hotspot_temp_c,
                        )),
                        Cell::number(power(t.power_watts)).tint(power_ink),
                        Cell::number(value(t.fan_percent)),
                        Cell::number(link(&g.reading.link)),
                        Cell::number(g.sdc_error_count.to_string())
                            .tint(if g.sdc_error_count > 0 { RED } else { TEXT }),
                        Cell::code(status(l, g)).tint(status_ink),
                    ],
                    theme::ROW_HEIGHT,
                    Row::Data,
                );
            }
        });
    ui.add_space(5.);
    for g in &r.gpus {
        ui.horizontal_wrapped(|ui| {
            theme::mono(
                ui,
                &format!("#{}  {}", g.device.gpu_index, adapter_name(&g.device)),
            )
            .on_hover_text(format!("{}\n{}", g.device.name, g.device.luid));
            theme::label(ui, precision(l, &g.device));
            if config.mode != Mode::PcieMatrixOnly {
                theme::label(
                    ui,
                    &format!(
                        "{} {} MiB  ·  {} {}  ·  {} {}  ·  {} MHz",
                        l.t("已配置", "Allocated"),
                        g.allocated_mib,
                        l.t("輪次", "Rounds"),
                        g.rounds,
                        l.t("校驗", "Checks"),
                        g.checks,
                        value(g.reading.telemetry.graphics_clock_mhz)
                    ),
                );
            }
            if g.reading.telemetry.memory_junction_temp_c.is_none()
                && g.reading.telemetry.hotspot_temp_c.is_none()
            {
                theme::label(
                    ui,
                    l.t(
                        "VRAM / Hotspot 不支援此感測器或未取得讀數",
                        "VRAM / Hotspot sensor unsupported or unavailable",
                    ),
                );
            }
        });
    }
    if config.mode != Mode::PcieMatrixOnly {
        theme::label(
            ui,
            l.t(
                "TFLOPS 與 tok/s 為合成推論指標。已用 MiB 包含其他程式。",
                "TFLOPS and tok/s measure a synthetic workload. Used MiB includes other applications.",
            ),
        );
    }
}

fn whea(ui: &mut Ui, r: &Report) {
    let ink = match r.whea17_delta {
        Some(0) => TEXT,
        Some(_) => RED,
        None => TEXT_MUTED,
    };
    let prefix = if ink == RED { "ERR · " } else { "" };
    ui.label(
        RichText::new(format!("{prefix}WHEA 17 Δ {}", value(r.whea17_delta)))
            .monospace()
            .color(ink),
    );
}

fn matrix(ui: &mut Ui, l: Lang, r: &Report) {
    ui.horizontal_wrapped(|ui| {
        theme::label(
            ui,
            l.t(
                "GB/s · 橫行為來源，直列為目標。對角線顯示 H2D / D2H，跨卡經主記憶體。",
                "GB/s · Source rows, destination columns. H2D / D2H on the diagonal. Host staging between GPUs.",
            ),
        );
        whea(ui, r);
    });
    let m = &r.matrix;
    if r.events
        .iter()
        .any(|e| e.event_id == Some(17) && e.severity == Severity::Fail && e.gpu_index.is_none())
    {
        theme::notice(
            ui,
            RED,
            l.t(
                "有 WHEA 17 事件未能對應指定顯卡，請核對 PCI 裝置位置。",
                "Unassigned WHEA 17 event. Check the PCI device location.",
            ),
        );
    }
    if m.rows.is_empty() {
        theme::label(ui, l.t("尚無矩陣數據", "No matrix data yet"));
        return;
    }
    // Coordinates are selection slots. Adapter numbers may be sparse.
    let n = m.rows.len();
    let first = 120.;
    let cell = ((ui.available_width() - first) / n as f32).clamp(152., 230.);
    let width = first + cell * n as f32;
    ScrollArea::horizontal()
        .id_salt("ai.matrix")
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for row in 0..=n {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(width, theme::ROW_HEIGHT), Sense::hover());
                theme::row(ui, rect, response.hovered() && row != 0, false);
                let source = row.checked_sub(1).map(|i| &m.rows[i]);
                let (heading, ink) = match source {
                    Some(s) => {
                        let status = match s.severity {
                            Severity::Info => "",
                            Severity::Warn => " WARN",
                            Severity::Fail => " ERR",
                        };
                        (format!("GPU #{}{status}", s.gpu_index), tint(s.severity))
                    }
                    None => (l.t("來源 → 目標", "From → To").to_owned(), MUTED),
                };
                let p = ui.painter();
                p.text(
                    rect.left_center() + vec2(6., 0.),
                    Align2::LEFT_CENTER,
                    heading,
                    FontId::monospace(theme::DATA_SIZE),
                    ink,
                );
                for (col, dest) in m.rows.iter().enumerate() {
                    let (label, ink) = if let Some(s) = source {
                        (
                            m.cell(row - 1, col),
                            if row - 1 == col {
                                tint(s.severity)
                            } else {
                                TEXT
                            },
                        )
                    } else {
                        (format!("GPU #{}", dest.gpu_index), MUTED)
                    };
                    p.text(
                        rect.left_center() + vec2(first + cell * (col + 1) as f32 - 10., 0.),
                        Align2::RIGHT_CENTER,
                        label,
                        FontId::monospace(theme::DATA_SIZE),
                        ink,
                    );
                }
            }
        });
    for row in &m.rows {
        ui.horizontal_wrapped(|ui| {
            theme::mono(
                ui,
                &format!(
                    "GPU #{}  ·  {} MiB  ·  {}",
                    row.gpu_index,
                    row.size_mib,
                    link(&row.link)
                ),
            );
            if let (Some(g), Some(w)) = (row.link.max_gen, row.link.max_width) {
                theme::label(ui, &format!("{} Gen{g} x{w}", l.t("最高", "Max")));
            }
            if let (Some(g), Some(w)) = (row.link.current_gen, row.link.current_width)
                && let Some(rate) =
                    diag_core::ai_gpu::pcie_matrix::expected_pcie_bandwidth_gbps(g, w)
            {
                theme::label(
                    ui,
                    &format!("{} {rate:.2} GB/s", l.t("估計有效頻寬", "Expected payload")),
                );
            }
        });
        for reason in row.reasons.iter().take(3) {
            theme::notice(ui, tint(row.severity), reason);
        }
        if row.reasons.len() > 3 {
            theme::label(
                ui,
                &format!(
                    "+{} · {}",
                    row.reasons.len() - 3,
                    l.t("詳見校驗與異常紀錄", "See checks & events")
                ),
            );
        }
    }
}

fn events(ui: &mut Ui, l: Lang, r: &Report) {
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, clock::zone(ui, l));
        theme::mono(
            ui,
            &format!(
                "{} {}  ·  {} {}",
                l.t("錯誤", "Errors"),
                r.error_count,
                l.t("警告", "Warnings"),
                r.warning_count
            ),
        );
        whea(ui, r);
    });
    // Preserve the controls below the log and only convert timestamps for
    // visible rows. Newest-first keeps a guard abort in view on completion.
    let height = ui.available_height().clamp(160., 360.);
    ScrollArea::vertical()
        .id_salt(("ai.events", r.started_at.timestamp_millis()))
        .max_height(height)
        .auto_shrink([false, true])
        .show_rows(ui, 50., r.events.len(), |ui, range| {
            for i in range {
                let event = &r.events[r.events.len() - 1 - i];
                ui.push_id(i, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    ui.set_min_height(50.);
                    let rect =
                        egui::Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 50.));
                    theme::row(ui, rect, ui.rect_contains_pointer(rect), false);
                    event_line(ui, l, event);
                });
            }
        });
}

fn event_line(ui: &mut Ui, l: Lang, event: &diag_model::AiGpuEvent) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(clock::get(ui).plain(event.timestamp, "%H:%M:%S%.3f"))
                .monospace()
                .color(MUTED),
        );
        theme::badge(
            ui,
            match event.severity {
                Severity::Info => "INFO",
                Severity::Warn => "WARN",
                Severity::Fail => "ERR",
            },
            tint(event.severity),
        );
        if let Some(id) = event.gpu_index {
            theme::mono(ui, &format!("#{id}"));
        }
        if let Some(round) = event.round {
            theme::mono(ui, &format!("{} {round}", l.t("輪次", "Round")));
        }
        if let Some(id) = event.event_id {
            theme::mono(ui, &format!("ID {id}"));
        }
        jump::event(ui, l, Some("System"), event.record_id);
        if let Some(sample) = &event.reading {
            ui.add(
                egui::Label::new(
                    RichText::new(snapshot(&sample.telemetry))
                        .monospace()
                        .color(MUTED),
                )
                .truncate(),
            );
        }
    });
    ui.add(egui::Label::new(RichText::new(&event.message).monospace().color(TEXT)).truncate())
        .on_hover_text(&event.message);
}
