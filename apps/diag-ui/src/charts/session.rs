use super::{divider, fitted, plot::Plot, stat, subheading, value};
use crate::{
    state::{Action, Job, Lang, State},
    theme::{self, AMBER, MUTED, RED, TEXT},
};
use diag_model::{SessionReport, SessionSpikeEvent};
use eframe::egui::{self, Align, Align2, FontId, Layout, Rect, RichText, Ui, pos2, vec2};

pub(super) struct SessionView {
    search: String,
    window: u32,
    pinned: Option<u64>,
}

impl Default for SessionView {
    fn default() -> Self {
        Self {
            search: String::new(),
            window: 30,
            pinned: None,
        }
    }
}

mod target;
pub(crate) use target::WindowGallery;

fn setup(ui: &mut Ui, s: &mut State, search: &mut String, pinned: &mut Option<u64>) {
    let l = s.lang;
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add_enabled_ui(!s.busy(), |ui| target::show(ui, s, search));
        ui.horizontal(|ui| {
            let size = vec2((ui.available_width() - 154.).max(1.), 32.);
            ui.allocate_ui_with_layout(
                size,
                Layout::left_to_right(Align::Center).with_main_wrap(true),
                |ui| {
                    ui.add_enabled_ui(!s.busy(), |ui| {
                        theme::label(ui, l.t("時長", "Duration"));
                        egui::ComboBox::from_id_salt("session-duration")
                            .width(82.)
                            .selected_text(format!("{} s", s.session_config.duration_secs))
                            .show_ui(ui, |ui| {
                                for secs in [30, 60, 120] {
                                    ui.selectable_value(
                                        &mut s.session_config.duration_secs,
                                        secs,
                                        format!("{secs} s"),
                                    );
                                }
                            });
                        ui.add_space(6.);
                        theme::label(ui, l.t("取樣間隔", "Interval"));
                        ui.add(
                            egui::DragValue::new(&mut s.session_config.interval_ms)
                                .range(100..=500)
                                .speed(1.)
                                .suffix(" ms"),
                        )
                        .on_hover_text("100–500 ms");
                        ui.add_space(6.);
                        theme::label(ui, "ETW");
                        ui.checkbox(&mut s.session_config.enable_etw_present, "Present");
                        ui.checkbox(&mut s.session_config.enable_etw_dpc, "DPC / ISR");
                    });
                    if !s.admin {
                        theme::badge(ui, "PDH", AMBER);
                    }
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if s.job == Some(Job::Session) {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(l.t("停止錄製", "Stop recording")).color(RED),
                            )
                            .min_size(vec2(100., 32.)),
                        )
                        .clicked()
                    {
                        s.send(Action::StopSession);
                    }
                } else {
                    ui.add_enabled_ui(
                        !s.busy() && s.picker.is_none() && !s.gallery.visible,
                        |ui| {
                            if theme::primary(ui, l.t("開始錄製", "Start recording")).clicked()
                            {
                                *pinned = None;
                                s.send(Action::StartSession);
                            }
                        },
                    );
                }
            });
        });
    });
}

fn overview(ui: &mut Ui, report: Option<&SessionReport>, active: bool, l: Lang) {
    let summary = report.map(|r| &r.summary);
    let samples = report.map_or(&[][..], |r| r.samples.as_slice());
    let last = samples.last();
    let fps = if active {
        last.and_then(|s| s.fps_avg)
    } else {
        summary.and_then(|s| s.fps_avg)
    };
    let low = summary.and_then(|s| s.fps_1_percent_low);
    ui.columns(5, |c| {
        stat(
            &mut c[0],
            l.t("錄製時間", "Elapsed"),
            &format!("{:.1} s", last.map_or(0, |s| s.offset_ms) as f64 / 1000.),
            TEXT,
        );
        stat(
            &mut c[1],
            l.t("取樣數", "Samples"),
            &samples.len().to_string(),
            TEXT,
        );
        stat(
            &mut c[2],
            if active {
                l.t("當前 FPS", "Current FPS")
            } else {
                l.t("平均 FPS", "Average FPS")
            },
            &value(fps.map(|n| format!("{n:.1}"))),
            TEXT,
        );
        stat(
            &mut c[3],
            "1% Low",
            &value(low.map(|n| format!("{n:.1}"))),
            TEXT,
        );
        let spikes = report.map_or(0, |r| r.spikes.len());
        stat(
            &mut c[4],
            l.t("尖峰數", "Spikes"),
            &spikes.to_string(),
            if spikes == 0 {
                theme::TEXT_MUTED
            } else {
                AMBER
            },
        );
    });
}

const SPIKE_ROW: f32 = theme::ROW_HEIGHT;

fn row(ui: &mut Ui, spike: &SessionSpikeEvent, selected: &mut Option<u64>) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), SPIKE_ROW), egui::Sense::click());
    let active = *selected == Some(spike.offset_ms);
    if response.clicked() {
        *selected = (!active).then_some(spike.offset_ms);
    }
    let tags = spike
        .tags
        .iter()
        .map(|t| format!("{t:?}"))
        .collect::<Vec<_>>()
        .join("   ");
    let metrics = spike
        .trigger_metrics
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("   ");
    let offset = format!("{} ms", spike.offset_ms);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            format!("{offset}  {tags}"),
        )
    });
    let p = ui.painter_at(rect);
    theme::row(ui, rect, response.hovered() || response.has_focus(), active);
    p.circle_filled(pos2(rect.left() + 8., rect.center().y), 3., AMBER);
    p.text(
        pos2(rect.left() + 98., rect.center().y),
        Align2::RIGHT_CENTER,
        offset,
        FontId::monospace(theme::DATA_SIZE),
        MUTED,
    );
    let split = rect.left() + (rect.width() * 0.4).max(306.);
    let section = |x, y| Rect::from_min_max(pos2(x, rect.top()), pos2(y, rect.bottom()));
    fitted(
        &p,
        section(rect.left() + 120., split - 12.),
        &tags,
        FontId::monospace(theme::DATA_SIZE),
        MUTED,
    );
    fitted(
        &p,
        section(split, rect.right() - 8.),
        &metrics,
        FontId::monospace(theme::DATA_SIZE),
        TEXT,
    );
    response.on_hover_ui(|ui| {
        ui.set_max_width(460.);
        let clock = crate::clock::get(ui);
        theme::mono(
            ui,
            &clock.tagged(spike.timestamp_utc, "%Y-%m-%d %H:%M:%S%.3f"),
        );
        theme::mono(ui, &spike.timestamp_utc.to_rfc3339());
        theme::mono(ui, &tags);
        for (k, v) in &spike.trigger_metrics {
            theme::mono(ui, &format!("{k} = {v}"));
        }
    });
}

fn timeline(
    ui: &mut Ui,
    spikes: &[SessionSpikeEvent],
    selected: &mut Option<u64>,
    l: Lang,
    focus_row: Option<usize>,
) {
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            subheading(ui, l.t("尖峰時間軸", "Spike timeline"));
            ui.label(
                RichText::new(spikes.len().to_string())
                    .monospace()
                    .size(theme::DATA_SIZE)
                    .color(if spikes.is_empty() {
                        theme::TEXT_MUTED
                    } else {
                        AMBER
                    }),
            );
        });
        if spikes.is_empty() {
            theme::label(ui, l.t("沒有尖峰記錄", "No recorded spikes"));
            return;
        }
        let split = (ui.available_width() * 0.4).max(306.);
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 19.), egui::Sense::hover());
        for (x, title) in [
            (16., l.t("時間偏移", "Offset")),
            (120., l.t("標籤", "Tags")),
            (split, l.t("觸發數值", "Trigger metrics")),
        ] {
            ui.painter().text(
                pos2(rect.left() + x, rect.center().y),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(12.),
                MUTED,
            );
        }
        divider(ui);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 1.;
            let mut area = egui::ScrollArea::vertical()
                .id_salt("spike-table")
                .min_scrolled_height(186.)
                .max_height(260.)
                .auto_shrink([false, true]);
            if let Some(i) = focus_row {
                area = area
                    .vertical_scroll_offset(i as f32 * (SPIKE_ROW + ui.spacing().item_spacing.y));
                ui.scroll_to_cursor(Some(Align::Center));
            }
            area.show_rows(ui, SPIKE_ROW, spikes.len(), |ui, range| {
                for i in range {
                    let e = &spikes[spikes.len() - i - 1];
                    ui.push_id(e.offset_ms, |ui| row(ui, e, selected));
                }
            });
        });
        if let Some(event) = selected.and_then(|t| spikes.iter().find(|e| e.offset_ms == t)) {
            divider(ui);
            ui.horizontal_wrapped(|ui| {
                let clock = crate::clock::get(ui);
                theme::mono(
                    ui,
                    &clock.tagged(event.timestamp_utc, "%Y-%m-%d %H:%M:%S%.3f"),
                )
                .on_hover_text(event.timestamp_utc.to_rfc3339());
                for tag in &event.tags {
                    theme::badge(ui, &format!("{tag:?}"), AMBER);
                }
            });
            for (key, value) in &event.trigger_metrics {
                theme::mono(ui, &format!("{key} = {value}"));
            }
        }
    });
}

impl SessionView {
    pub fn show(&mut self, ui: &mut Ui, s: &mut State) {
        let l = s.lang;
        let active = s.job == Some(Job::Session);
        ui.horizontal(|ui| {
            theme::title(ui, l.t("FPS 錄製", "FPS Session"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (text, color) = if active {
                    if s.recording
                        .as_ref()
                        .and_then(|r| r.samples.last())
                        .is_some_and(|sample| sample.target_missing)
                    {
                        (
                            l.t("錄製中 · 找不到目標程序", "Recording · target unavailable"),
                            AMBER,
                        )
                    } else {
                        (l.t("錄製中", "Recording"), theme::OK)
                    }
                } else if let Some(report) = &s.recording {
                    if report.cancelled {
                        (l.t("已停止", "Stopped"), AMBER)
                    } else {
                        (l.t("已完成", "Complete"), MUTED)
                    }
                } else {
                    (l.t("待機", "Idle"), MUTED)
                };
                theme::badge(ui, text, color);
            });
        });
        theme::group_gap(ui);
        setup(ui, s, &mut self.search, &mut self.pinned);
        let report = s.recording.as_deref();
        let config = report.map_or(&s.session_config, |r| &r.config);
        let spikes = report.map_or(&[][..], |r| r.spikes.as_slice());
        let samples = report.map_or(&[][..], |r| r.samples.as_slice());
        let focus_row = s
            .focus
            .take()
            .and_then(|tag| spikes.iter().position(|e| e.tags.contains(&tag)))
            .map(|index| {
                self.pinned = Some(spikes[index].offset_ms);
                spikes.len() - index - 1
            });
        theme::group_gap(ui);
        theme::section().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !active && let Some(context) = target::previous_settings(s) {
                ui.add(egui::Label::new(RichText::new(&context).size(13.).color(AMBER)).truncate())
                    .on_hover_text(context);
                ui.add_space(4.);
            }
            overview(ui, report, active, l);
            theme::group_gap(ui);
            ui.horizontal(|ui| {
                subheading(ui, l.t("效能波形", "Performance"));
                if let Some(t) = self.pinned {
                    theme::mono(ui, &format!("{t} ms"));
                    if ui.button(l.t("取消固定", "Unpin")).clicked() {
                        self.pinned = None;
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (secs, label) in [(0, l.t("全部", "All")), (30, "30 s"), (10, "10 s")] {
                        theme::tab_value(ui, &mut self.window, secs, label);
                    }
                });
            });
            Plot {
                samples,
                spikes,
                interval_ms: config.interval_ms,
                duration_secs: config.duration_secs,
                window_secs: self.window,
                active,
                lang: l,
            }
            .show(ui, &mut self.pinned);
            if let Some(report) = report
                && !report.degraded_reasons.is_empty()
            {
                ui.collapsing(
                    format!(
                        "{}  {}",
                        l.t("降級來源", "Degraded sources"),
                        report.degraded_reasons.len()
                    ),
                    |ui| {
                        for reason in &report.degraded_reasons {
                            theme::mono(ui, reason);
                        }
                    },
                );
            }
        });
        theme::group_gap(ui);
        timeline(ui, spikes, &mut self.pinned, l, focus_row);
    }
}
