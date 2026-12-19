use super::*;
use diag_model::{CoreDegradationResult, DegradationAnomaly};

fn status(r: &Report, l: Lang) -> (&'static str, Color32) {
    if r.overall_passed {
        return (l.t("本次通過", "Pass"), GREEN);
    }
    if !r.anomalies.is_empty() {
        return (l.t("發現異常", "Anomalies detected"), RED);
    }
    match r.stop_reason.as_str() {
        "Cancelled" => (l.t("已停止", "Stopped"), AMBER),
        "PackageTemperatureLimit" => (l.t("達到溫度上限", "Package limit"), RED),
        "PackageTemperatureLost" => (l.t("封裝溫度訊號中斷", "Package reading lost"), AMBER),
        "CpuTelemetryTimeout" => (l.t("核心感測器讀取逾時", "Sensor timeout"), AMBER),
        "CpuTelemetryUnavailable" => (l.t("核心感測器連線中斷", "Sensor connection lost"), AMBER),
        "IncompleteCoverage" => (
            l.t("部分已選核心未測試", "Some selected cores untested"),
            AMBER,
        ),
        "CompletedWheaUnavailable" => (
            l.t(
                "已完成負載，未能核對 WHEA",
                "Workloads complete, WHEA unavailable",
            ),
            AMBER,
        ),
        "WorkerUnavailable" => (l.t("工作程序未能完成", "Worker incomplete"), AMBER),
        "StartupTimeout" | "WorkerTimeout" => (l.t("工作程序逾時", "Worker timeout"), AMBER),
        _ => (l.t("未完成驗證", "Inconclusive"), AMBER),
    }
}

fn banner(ui: &mut Ui, r: &Report, progress: Option<&Progress>, l: Lang) {
    let temp = |v: Option<f32>| v.map_or("N/A".into(), |t| format!("{t:.1} °C"));
    let live = progress.is_some();
    section(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if let Some(p) = progress {
                theme::badge(
                    ui,
                    &format!(
                        "{}  {}/{}",
                        l.t("輪次", "Pass"),
                        p.loop_index,
                        passes(r.config.loops)
                    ),
                    MUTED,
                );
                title(ui, workload(l, p.workload));
                let detail = if p.active_cores.is_empty() {
                    l.t("準備中", "Preparing").to_owned()
                } else {
                    format!(
                        "{}  {:.1} / {} s",
                        l.t("本階段", "Stage"),
                        p.stage_elapsed_ms as f64 / 1000.,
                        p.stage_total_secs
                    )
                };
                ui.label(mono(detail, MUTED));
            } else {
                let (text, tint) = status(r, l);
                theme::badge(ui, text, tint).on_hover_text(&r.stop_reason);
                ui.label(mono(
                    format!(
                        "{}/{}  ·  {}",
                        r.completed_loops,
                        passes(r.config.loops),
                        clock(r.actual_duration_secs as u64)
                    ),
                    TEXT,
                ));
                if !r.stop_reason.is_empty() && !matches!(r.stop_reason.as_str(),"PassCompletedWithErrors"|"Completed"|"Cancelled"){
                    ui.label(mono(&r.stop_reason, MUTED));
                }
            }
            ui.add_space(8.);
            let label = if live {
                l.t("封裝", "Package")
            } else {
                l.t("封裝峰值", "Peak package")
            };
            let reading = progress.map_or(r.peak_pkg_temp_c, |p| p.package_temp_c);
            ui.label(mono(
                format!("{label}  {}", temp(reading)),
                if reading.is_none() { AMBER } else { TEXT },
            ));
            let (whea,tint)=whea_summary(r);
            ui.label(mono(whea,tint)).on_hover_text(l.t(
                "已記錄的 WHEA 事件，包含未能配對至物理核心的記錄。— 表示未知，+ 表示最少數目。",
                "Recorded WHEA events, including those with no core mapping. A dash means unknown, + denotes a minimum."
            ));
            if let Some(warning) = r.warnings.first() {
                theme::badge(
                    ui,
                    &format!("{} {}", l.t("警告", "Warnings"), r.warnings.len()),
                    AMBER,
                )
                .on_hover_text(if r.warnings.len() == 1 {
                    warning.to_owned()
                } else {
                    r.warnings.join("\n")
                });
            }
        });
        if let Some(p) = progress {
            let fraction =
                (p.stage_elapsed_ms as f32 / 1000. / p.stage_total_secs.max(1) as f32).min(1.);
            ui.add(
                egui::ProgressBar::new(fraction)
                    .desired_width(ui.available_width())
                    .desired_height(4.)
                    .fill(theme::DATA_SERIES),
            );
        } else {
            theme::label(ui,l.t("結果僅反映本次負載。異常核心編號按工作綁定或 WHEA APIC ID 標記。","Evidence for this run only. Core attribution follows worker affinity or WHEA APIC ID."));
        }
    });
}

fn sampled(c: &CoreDegradationResult) -> bool {
    c.verified_blocks > 0 && matches!(c.verdict, Verdict::Pass | Verdict::Untested)
}

fn verified_label(l: Lang, report: &Report) -> &'static str {
    if report.overall_passed && report.whea_available {
        "PASS"
    } else {
        l.t("已取樣", "SAMPLED")
    }
}

fn whea_count(count: u64, available: bool) -> String {
    if available {
        count.to_string()
    } else if count == 0 {
        "—".into()
    } else {
        // The provider failed after delivering at least this many records.
        format!("{count}+")
    }
}

fn whea_summary(report: &Report) -> (String, Color32) {
    let mut corrected = 0;
    let mut fatal = 0;
    for event in &report.anomalies {
        match event.kind.as_str() {
            "WheaCorrected19" => corrected += 1,
            "WheaFatal18" => fatal += 1,
            _ => {}
        }
    }
    let complete = report.whea_available && report.stop_reason != "EvidenceLimit";
    let tint = if corrected > 0 || fatal > 0 {
        RED
    } else if !complete {
        AMBER
    } else {
        MUTED
    };
    (
        format!(
            "WHEA 19/18  {} / {}",
            whea_count(corrected, complete),
            whea_count(fatal, complete)
        ),
        tint,
    )
}

#[test]
fn whea_summary_includes_unmapped_records_and_keeps_incomplete_counts() {
    let mut r = Report::default();
    assert!(whea_summary(&r).0.ends_with("— / —"));
    r.anomalies.push(DegradationAnomaly {
        kind: "WheaCorrected19".into(),
        ..Default::default()
    });
    assert!(whea_summary(&r).0.ends_with("1+ / —"));
    r.whea_available = true;
    assert!(whea_summary(&r).0.ends_with("1 / 0"));
    r.stop_reason = "EvidenceLimit".into();
    assert!(whea_summary(&r).0.ends_with("1+ / —"));
}

fn panel(
    ui: &mut Ui,
    c: &CoreDegradationResult,
    report: &Report,
    active: bool,
    l: Lang,
    width: f32,
) {
    let map = &report.topology;
    let (r, response) = ui.allocate_exact_size(vec2(width, 84.), Sense::hover());
    let painter = ui.painter_at(r);
    let (state, tint) = match c.verdict {
        Verdict::Fail => ("FAIL", RED),
        _ if active => (l.t("運算中", "RUN"), TEXT),
        _ if sampled(c) => (verified_label(l, report), MUTED),
        Verdict::Skipped => (l.t("略過", "SKIP"), TEXT_MUTED),
        Verdict::Pass | Verdict::Untested => (l.t("未測", "IDLE"), TEXT_MUTED),
    };
    let failed = c.verdict == Verdict::Fail;
    let emphasis = active || failed;
    theme::row(ui, r, response.hovered(), false);
    let text = |y: f32, left: bool, size: f32, txt: &str, color: Color32| {
        painter.text(
            pos2(
                if left {
                    r.left() + 10.
                } else {
                    r.right() - 10.
                },
                r.top() + y,
            ),
            if left {
                Align2::LEFT_CENTER
            } else {
                Align2::RIGHT_CENTER
            },
            txt,
            FontId::monospace(size),
            color,
        )
    };
    let id = map
        .cores
        .iter()
        .find(|v| v.core_index == c.core_index)
        .map_or_else(|| format!("#{}", c.core_index), |v| label(map, v));
    let drawn = text(14., true, 13., &id, TEXT);
    if c.is_favored {
        star(ui, drawn.right_center() + vec2(10., 0.), 6.);
    }
    let mark = text(14., false, theme::DATA_SIZE, state, tint);
    if emphasis {
        painter.circle_filled(
            mark.left_center() - vec2(8., 0.),
            3.,
            if failed { RED } else { theme::DATA_SERIES },
        );
    }
    let freq = c
        .peak_freq_mhz
        .map_or("— MHz".into(), |n| format!("{n:.0} MHz"));
    let perf = c.peak_perf_pct.map_or("— %".into(), |n| format!("{n:.1}%"));
    text(
        35.,
        true,
        theme::DATA_SIZE,
        &freq,
        if c.peak_freq_mhz.is_some() {
            TEXT
        } else {
            MUTED
        },
    );
    text(
        35.,
        false,
        theme::DATA_SIZE,
        &perf,
        if c.thermal_throttled { AMBER } else { MUTED },
    );
    let errors = c.checksum_errors.saturating_add(c.exceptions_caught);
    let ids = apic(&c.apic_ids);
    text(54., true, theme::DATA_SIZE, &format!("APIC {ids}"), MUTED);
    text(
        54.,
        false,
        theme::DATA_SIZE,
        &format!("CRC {}", c.checksum_errors),
        if c.checksum_errors > 0 { RED } else { MUTED },
    );
    text(
        72.,
        true,
        theme::DATA_SIZE,
        &format!(
            "WHEA {}/{}",
            whea_count(c.whea_19_count, report.whea_available),
            whea_count(c.whea_18_count, report.whea_available)
        ),
        if c.whea_19_count > 0 || c.whea_18_count > 0 {
            RED
        } else {
            MUTED
        },
    );
    text(
        72.,
        false,
        theme::DATA_SIZE,
        &format!("EXC {}", c.exceptions_caught),
        if c.exceptions_caught > 0 { RED } else { MUTED },
    );
    response.on_hover_text(format!(
        "{} #{}   ·   APIC {}\n{}  {}   ·   {}  {}\n{}  {}   ·   {}  {}\n{}",
        l.t("物理核心", "Physical core"),
        c.core_index,
        ids,
        l.t("已驗證區塊", "Verified blocks"),
        c.verified_blocks,
        l.t("運算異常", "Compute faults"),
        errors,
        l.t("峰值倍頻", "Peak ratio"),
        c.peak_ratio.map_or("—".into(), |n| format!("{n:.1}×")),
        l.t("溫度降頻", "Thermal throttle"),
        if c.thermal_throttled {
            l.t("是", "Yes")
        } else {
            l.t("未觀察到", "Not observed")
        },
        if report.whea_available {
            l.t(
                "CRC 校驗錯位 · WHEA 19/18 · EXC 工作者例外",
                "CRC mismatch · WHEA 19/18 · EXC worker exception",
            )
        } else {
            l.t(
                "WHEA 19/18 記錄不完整。— 表示未知，+ 表示已確認的最低數目。",
                "WHEA 19/18 coverage incomplete. A dash means unknown and + marks a minimum count.",
            )
        }
    ));
}

fn anomaly(ui: &mut Ui, e: &DegradationAnomaly, l: Lang) {
    let elapsed = crate::clock::get(ui).tagged(e.timestamp_utc, "%H:%M:%S%.3f");
    let source = format!(
        "{} {} · APIC {}",
        l.t("物理核心", "Core"),
        e.physical_core.map_or("—".into(), |n| format!("#{n}")),
        e.apic_id.map_or("—".into(), |n| n.to_string())
    );
    let text = format!(
        "{} {} · {} · {source}",
        l.t("輪次", "Pass"),
        e.loop_index,
        workload(l, e.workload)
    );
    ui.horizontal(|ui| {
        ui.label(mono(format!("{elapsed} ·"), TEXT_MUTED));
        ui.label(mono(text, TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            crate::jump::event(ui, l, e.channel.as_deref(), e.event_record_id);
        });
    });
    let details = format!("{}   ·   {}", e.kind, e.detail);
    ui.horizontal(|ui| {
        let mark = ui.allocate_space(vec2(10., 18.)).1;
        ui.painter().circle_filled(mark.center(), 3., RED);
        ui.add(egui::Label::new(mono(&details, MUTED)).truncate())
            .on_hover_text(details);
    });
}

pub(super) fn show(ui: &mut Ui, r: &Report, progress: Option<&Progress>, l: Lang) {
    banner(ui, r, progress, l);
    if !r.anomalies.is_empty() {
        section(ui, |ui| {
            ui.horizontal(|ui| {
                title(ui, l.t("異常明細", "Anomalies"));
                theme::badge(ui, &r.anomalies.len().to_string(), RED);
            });
            theme::divider(ui);
            ui.spacing_mut().item_spacing.y = 0.;
            egui::ScrollArea::vertical()
                .id_salt("cpu.faults")
                .max_height(138.)
                .show_rows(ui, 54., r.anomalies.len(), |ui, range| {
                    for i in range {
                        ui.push_id(i, |ui| {
                            let row = Rect::from_min_size(
                                ui.cursor().min,
                                vec2(ui.available_width(), 54.),
                            );
                            theme::row(ui, row, ui.rect_contains_pointer(row), false);
                            ui.set_min_height(54.);
                            anomaly(ui, &r.anomalies[r.anomalies.len() - 1 - i], l)
                        });
                    }
                });
        });
    }
    ui.spacing_mut().item_spacing.y = 5.;
    ui.horizontal_wrapped(|ui| {
        title(ui, l.t("核心體質矩陣", "Core results"));
        let checked = r.core_results.iter().filter(|c| sampled(c)).count();
        let failed = r
            .core_results
            .iter()
            .filter(|c| c.verdict == Verdict::Fail)
            .count();
        ui.label(mono(format!("{checked} {}", verified_label(l, r)), MUTED))
            .on_hover_text(l.t(
                "已取樣表示該核心有已驗證區塊。完整結論以本次測試結果為準。",
                "Sampled cores have verified blocks. See the run result for the final verdict.",
            ));
        ui.label(mono(
            format!("{failed} FAIL"),
            if failed == 0 { TEXT_MUTED } else { RED },
        ));
        ui.add_space(8.);
        theme::label(ui, l.t(
            "峰值頻率及效能   ·   CRC 錯位   ·   WHEA 19/18   ·   EXC 例外",
            "Peak clock and performance   ·   CRC mismatch   ·   WHEA 19/18   ·   EXC exception",
        ));
    });
    let gap = 14.;
    ui.spacing_mut().item_spacing.x = gap;
    theme::divider(ui);
    let width = ui.available_width();
    let cols = (((width + gap) / 172.).floor() as usize).clamp(1, 10);
    let cell = (width + gap) / cols as f32 - gap;
    for row in r.core_results.chunks(cols) {
        ui.horizontal(|ui| {
            for c in row {
                panel(
                    ui,
                    c,
                    r,
                    progress.is_some_and(|p| p.active_cores.contains(&c.core_index)),
                    l,
                    cell,
                );
            }
        });
    }
}
