use crate::{
    state::Lang,
    theme::{self, BORDER_HAIRLINE, ERR, OK, TEXT_MUTED, TEXT_PRIMARY, WARN},
};
use diag_model::{NavTab, TestCompletionSummary, TestCompletionVerdict as Verdict};
use eframe::egui::{
    self, Align, Color32, Context, Key, Label, Layout, Modifiers, RichText, Ui, vec2,
};

fn verdict_label(verdict: Verdict) -> (&'static str, Color32) {
    match verdict {
        Verdict::Passed => ("PASS", OK),
        Verdict::CompletedWithWarnings => ("WARN", WARN),
        Verdict::Failed => ("FAIL", ERR),
        Verdict::AbortedByGuard => ("ABORTED", ERR),
        Verdict::CancelledByUser => ("CANCELLED", TEXT_MUTED),
    }
}

fn elapsed(duration: f64) -> String {
    let seconds = duration.round() as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

fn title(s: &TestCompletionSummary, l: Lang) -> &str {
    l.t(
        &s.title,
        match s.target_tab {
            NavTab::Ram => "Memory test",
            NavTab::AiGpu => "Local AI GPU test",
            NavTab::Ping => "Ping spikes",
            NavTab::RmaClone => "System cloning & migration",
            NavTab::CpuDegradation => "CPU degradation test",
            NavTab::GpuVram => "GPU / VRAM test",
            NavTab::StorageScan => "Storage scan",
            NavTab::StorageBenchmark => "Storage benchmark",
            NavTab::AutoTriage => "System diagnostics",
        },
    )
}

fn label(key: &str, l: Lang) -> &str {
    l.t(
        key,
        match key {
            "容量 / 分頁" => "Memory / pages",
            "完成輪次" => "Passes",
            "錯位數" => "Mismatches",
            "顯卡 / 模式" => "GPUs / mode",
            "算數錯位" => "Arithmetic errors",
            "介面" => "Interface",
            "Gateway P95 / 丟包" => "Gateway P95/loss",
            "公網 P95 / 丟包" => "Public P95/loss",
            "歸因" => "Diagnosis",
            "警告峰值" => "Peak at warning",
            "警告項目" => "Warning",
            "異常核心" => "Failed cores",
            "WHEA 增量" => "WHEA delta",
            "最高溫" => "Peak temperature",
            "結束原因" => "Stop reason",
            "失敗原因" => "Failure",
            "裝置" => "Device",
            "掃描進度" => "Scanned",
            "損壞區塊" => "Damaged blocks",
            "慢速區塊" => "Slow blocks",
            "P95 延遲" => "P95 latency",
            "測速項目" => "Profiles",
            "目標" => "Destination",
            "完成階段" => "Completed stages",
            "結果" => "Result",
            "最高讀取" => "Peak read",
            "最高寫入" => "Peak write",
            _ => key,
        },
    )
}

fn header(ui: &mut Ui, s: &TestCompletionSummary, l: Lang) {
    let (tag, color) = verdict_label(s.verdict);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title(s, l))
                .size(16.)
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.label(
            RichText::new(tag)
                .monospace()
                .size(13.)
                .strong()
                .color(color),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(&s.finished_at_local)
                    .monospace()
                    .color(theme::TEXT_SECONDARY),
            );
        });
    });
    ui.horizontal(|ui| {
        for (key, count, color) in [
            (l.t("錯誤", "Errors"), s.error_count, ERR),
            (l.t("警告", "Warnings"), s.warning_count, WARN),
        ] {
            ui.label(RichText::new(key).size(12.).color(TEXT_MUTED));
            ui.label(
                RichText::new(count.to_string())
                    .monospace()
                    .color(if count > 0 { color } else { TEXT_PRIMARY }),
            );
            ui.add_space(4.);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(elapsed(s.duration_secs))
                    .monospace()
                    .color(TEXT_PRIMARY),
            );
            ui.label(
                RichText::new(l.t("耗時", "Elapsed"))
                    .size(12.)
                    .color(TEXT_MUTED),
            );
        });
    });
}

fn metrics(ui: &mut Ui, s: &TestCompletionSummary, l: Lang) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        theme::divider(ui);
        for (key, value) in s.highlights.iter().take(5) {
            let color = match key.as_str() {
                "損壞區塊" | "異常核心" | "錯位數" | "WHEA 增量"
                    if value.parse::<u64>().is_ok_and(|v| v > 0) =>
                {
                    ERR
                }
                "警告峰值" | "慢速區塊" if value != "0" => WARN,
                _ => TEXT_PRIMARY,
            };
            ui.horizontal(|ui| {
                ui.set_min_height(theme::ROW_HEIGHT + 2.);
                ui.label(RichText::new(label(key, l)).size(12.).color(TEXT_MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(
                        Label::new(RichText::new(value).monospace().size(12.).color(color))
                            .truncate(),
                    )
                    .on_hover_text(value);
                });
            });
            theme::divider(ui);
        }
    });
}

/// None keeps the modal open. Some(true) navigates to the full report.
pub(super) fn show(
    ctx: &Context,
    l: Lang,
    s: &TestCompletionSummary,
    enabled: &mut bool,
    details: bool,
) -> Option<bool> {
    let id = egui::Id::new("test-completion");
    let mut action = None;
    egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .frame(theme::modal_frame().stroke((1., BORDER_HAIRLINE)))
        .backdrop_color(theme::MODAL_SCRIM)
        .show(ctx, |ui| {
            ui.set_width(412.);
            ui.spacing_mut().item_spacing = vec2(7., 5.);
            header(ui, s, l);
            ui.add_space(6.);
            metrics(ui, s, l);
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.checkbox(enabled, l.t("完成時顯示彈窗", "Show on completion"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::primary(ui, l.t("關閉", "Close")).clicked() {
                        action = Some(false);
                    }
                    if details
                        && ui
                            .add(
                                egui::Button::new(l.t("查看詳情", "Details"))
                                    .min_size(vec2(76., 30.)),
                            )
                            .clicked()
                    {
                        action = Some(true);
                    }
                });
            });
        });
    let dismiss = ctx.input_mut(|i| {
        i.consume_key(Modifiers::NONE, Key::Escape) || i.consume_key(Modifiers::NONE, Key::Enter)
    });
    action.or(dismiss.then_some(false))
}
