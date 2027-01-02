//! A passive route preview is independent of the active ICMP job. A user
//! finishing background capture requests a report, not task cancellation.
mod graph;
mod report;
#[cfg(test)]
mod tests;

use super::inspection;
use crate::{
    state::{Action, Job, Lang, State},
    theme::{self, ERR, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN},
};
use diag_core::{DiagController, DiagEvent, TaskHandle};
use diag_model::{
    ActiveNetworkMedium as Medium, PingDiagnosisCategory as Category, PingRoute as Route,
    PingTestConfig as Config, PingTestMode as Mode, PingTestReport as Report,
};
use eframe::egui::{self, Align, Button, Layout, RichText, ScrollArea, Ui};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Panel {
    pub config: Config,
    pub mode: Mode,
    pub progress: Option<Arc<Report>>,
    pub report: Option<Arc<Report>>,
    finish: Option<Arc<AtomicBool>>,
    preview: Option<Route>,
    probing: Option<JoinHandle<Result<Route, String>>>,
    preview_error: Option<String>,
    dirty: Option<Instant>,
    saving: Option<TaskHandle>,
    temporary: bool,
}

impl Panel {
    pub fn ready(&self) -> bool {
        self.probing.is_none() && self.config.validate().is_ok()
    }

    pub fn probe(&mut self) -> io::Result<()> {
        if self.ready() {
            self.preview = None;
            self.preview_error = None;
            let cfg = self.config.clone();
            self.probing = Some(
                std::thread::Builder::new()
                    .name("ping-route-preview".into())
                    .spawn(move || diag_core::network_ping::preview(&cfg))?,
            );
        }
        Ok(())
    }

    pub fn begin(&mut self, finish: Arc<AtomicBool>) {
        self.finish = Some(finish);
        self.progress = None;
        self.report = None;
        self.preview_error = None;
    }

    pub fn finish(&self) -> bool {
        if self.mode == Mode::BackgroundMonitor
            && let Some(flag) = &self.finish
        {
            return !flag.swap(true, Ordering::AcqRel);
        }
        false
    }

    pub fn finishing(&self) -> bool {
        self.finish
            .as_ref()
            .is_some_and(|v| v.load(Ordering::Acquire))
    }

    pub fn fraction(&self) -> Option<f64> {
        let progress = self.progress.as_deref()?;
        (progress.duration_secs > 0).then(|| progress.elapsed_secs / progress.duration_secs as f64)
    }

    pub fn accept(&mut self, report: Arc<Report>) {
        self.preview = Some(report.route.clone());
        self.report = Some(report);
        self.progress = None;
    }

    pub fn retire(&mut self) {
        self.progress = None;
        self.finish = None;
    }

    pub fn writing(&self) -> bool {
        self.saving.is_some()
    }
    pub fn pending(&self) -> bool {
        self.probing.is_some() || self.dirty.is_some() || self.writing()
    }

    pub fn poll(
        &mut self,
        ctrl: &DiagController,
        allow: bool,
        available: bool,
        closing: bool,
    ) -> bool {
        let mut repaint = false;
        if self.probing.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(worker) = self.probing.take()
        {
            repaint = true;
            match worker
                .join()
                .unwrap_or_else(|_| Err("Ping:RoutePreview".into()))
            {
                Ok(route) => self.preview = Some(route),
                Err(e) => self.preview_error = Some(e),
            }
        }
        if self.saving.as_ref().is_some_and(TaskHandle::is_finished)
            && let Some(task) = self.saving.take()
        {
            self.temporary = task
                .events
                .try_iter()
                .any(|event| matches!(event, DiagEvent::Failed(_)));
            repaint = true;
        }
        if available
            && self.saving.is_none()
            && self
                .dirty
                .is_some_and(|due| closing || Instant::now() >= due)
        {
            self.dirty = None;
            if allow && let Ok(task) = ctrl.save_ping(&self.config) {
                self.saving = Some(task);
            } else {
                self.temporary = true;
                repaint = true;
            }
        }
        repaint
    }
}

fn elapsed(secs: f64) -> String {
    let n = secs as u64;
    format!("{:02}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
}
pub(crate) fn summary(r: &Report) -> String {
    format!(
        "{} · {} samples · {} Spike",
        elapsed(r.elapsed_secs),
        r.samples_total,
        r.spike_events
    )
}

fn medium(l: Lang, m: &Medium) -> String {
    match m {
        Medium::WiredLan {
            link_speed_mbps, ..
        } => format!("LAN {}", inspection::speed(*link_speed_mbps)),
        Medium::Wifi {
            rssi_dbm,
            link_speed_mbps,
            ..
        } => format!(
            "Wi-Fi · {} dBm · {}",
            rssi_dbm.map_or_else(|| "—".into(), |v| v.to_string()),
            inspection::speed(*link_speed_mbps)
        ),
        Medium::Unknown => l.t("介面未確認", "Unknown interface").into(),
    }
}

fn route(ui: &mut Ui, l: Lang, r: &Route, current: &Medium) {
    let preview = r.public_ip.parse::<std::net::Ipv4Addr>().is_err();
    let tag = if preview {
        l.t("預設路由 · ", "Default · ")
    } else {
        ""
    };
    // On a split route the physical reading belongs to the gateway path.
    // Keep link speed or signal visible alongside the routing qualification.
    let mut channel = match current {
        Medium::Wifi {
            rssi_dbm: Some(dbm),
            ..
        } if ui.available_width() < 480. && r.split_route => {
            format!("Wi-Fi · {dbm} dBm")
        }
        _ => medium(l, current),
    };
    if r.split_route {
        channel.push_str(l.t(" · 分流", " · Split route"));
    }
    let label = format!("{tag}{channel} · Gateway {}", r.gateway);
    let ink = if r.split_route { WARN } else { TEXT_PRIMARY };
    ui.add(egui::Label::new(RichText::new(label).monospace().color(ink)).truncate())
        .on_hover_ui(|ui| {
            if preview {
                theme::label(ui,l.t(
                    "預覽只查詢本機路由表。開始測試時才解析域名及核對實際通道。",
                    "Preview uses the local route table. DNS and route verification run at test start."
                ));
            }
            theme::mono(ui, &current.label());
            theme::mono(
                ui,
                &format!(
                    "LUID {:#x} · ifIndex {}",
                    r.interface_luid, r.interface_index
                ),
            );
            if let Some(enabled) = r.lan_eee_enabled {
                theme::label(ui, if enabled { "EEE On" } else { "EEE Off" });
            }
            for warning in &r.warnings {
                theme::notice(ui, WARN, warning);
            }
        });
}

fn header(ui: &mut Ui, s: &mut State, running: bool) {
    let l = s.lang;
    let idle = !s.busy() && !s.updates.installing();
    ui.horizontal(|ui| {
        let commands = if running && s.ping.mode == Mode::BackgroundMonitor {
            218.
        } else if !running {
            326.
        } else {
            110.
        };
        ui.allocate_ui(
            egui::vec2((ui.available_width() - commands).max(100.), 30.),
            |ui| {
                let p = &s.ping;
                if running && let Some(report) = p.progress.as_deref() {
                    route(ui, l, &report.route, &report.current_medium);
                } else if p.probing.is_some() || running {
                    ui.spinner();
                    theme::label(ui, l.t("偵測目前通道", "Detecting route"));
                } else if let Some(preview) = &p.preview {
                    route(ui, l, preview, &preview.medium);
                } else if let Some(err) = &p.preview_error {
                    ui.add(egui::Label::new(RichText::new(err).color(WARN)).truncate())
                        .on_hover_text(err);
                } else {
                    theme::label(ui, l.t("開始時自動偵測通道", "Detect route at start"));
                }
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if running {
                let finishing = s.ping.finishing()
                    || s.ping
                        .progress
                        .as_ref()
                        .is_some_and(|p| p.collecting_events);
                let finish_label = if finishing {
                    l.t("結算報告中", "Finalizing")
                } else {
                    l.t("完成並結算報告", "Finish & report")
                };
                if s.ping.mode == Mode::BackgroundMonitor
                    && ui
                        .add_enabled_ui(!s.stopping && !finishing, |ui| {
                            theme::primary(ui, finish_label)
                        })
                        .inner
                        .clicked()
                {
                    s.send(Action::FinishPing);
                }
                let stop = if s.stopping {
                    l.t("正在停止", "Stopping")
                } else {
                    l.t("停止", "Stop")
                };
                if ui
                    .add_enabled(!s.stopping, Button::new(stop))
                    .on_hover_text(l.t(
                        "取消測試，不顯示完成彈窗",
                        "Cancel without a completion alert",
                    ))
                    .clicked()
                {
                    s.send(Action::StopPing);
                }
            } else {
                if ui
                    .add_enabled_ui(idle && s.ping.ready(), |ui| {
                        theme::primary(ui, l.t("開始測試", "Start test"))
                    })
                    .inner
                    .clicked()
                {
                    s.send(Action::StartPing);
                }
                if ui
                    .add_enabled(
                        idle && s.ping.report.is_some(),
                        Button::new(l.t("匯出報告", "Export report")),
                    )
                    .on_hover_text("Markdown + JSON")
                    .clicked()
                {
                    s.send(Action::ExportPing);
                }
                if ui
                    .add_enabled(
                        s.ping.ready() && !s.updates.installing(),
                        Button::new(l.t("偵測通道", "Detect route")),
                    )
                    .clicked()
                {
                    s.send(Action::ProbePing);
                }
            }
        });
    });
}

fn optional(ui: &mut Ui, field: &mut Option<String>, hint: &str) {
    let mut input = field.clone().unwrap_or_default();
    if ui
        .add(
            egui::TextEdit::singleline(&mut input)
                .desired_width(160.)
                .hint_text(hint)
                .char_limit(254),
        )
        .changed()
    {
        *field = (!input.is_empty()).then_some(input);
    }
}

fn settings(ui: &mut Ui, l: Lang, p: &mut Panel) {
    let c = &mut p.config;
    let before = c.clone();
    ui.horizontal_wrapped(|ui| {
        for (mode, label) in [
            (Mode::Quick1Min, l.t("1 分鐘快測", "1 min quick")),
            (Mode::Standard3Min, l.t("3 分鐘驗收", "3 min standard")),
            (
                Mode::BackgroundMonitor,
                l.t("背景長駐側錄", "Background monitor"),
            ),
        ] {
            theme::tab_value(ui, &mut p.mode, mode, label);
        }
        ui.add_space(10.);
        theme::label(ui, l.t("取樣", "Interval"));
        for ms in [100, 200, 500, 1000] {
            theme::tab_value(ui, &mut c.interval_ms, ms, &format!("{ms} ms"));
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.menu_button(l.t("公網目標", "Public target"), |ui| {
            for target in ["1.1.1.1", "8.8.8.8", "223.5.5.5"] {
                if ui
                    .selectable_label(c.public_target == target, target)
                    .clicked()
                {
                    c.public_target = target.into();
                    ui.close();
                }
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut c.public_target)
                .desired_width(130.)
                .hint_text("IPv4 / DNS")
                .char_limit(254),
        );
        theme::label(ui, l.t("遊戲", "Game"));
        optional(
            ui,
            &mut c.custom_game_target,
            l.t("選填 IP / 域名", "Optional IP / DNS"),
        );
        theme::label(ui, "Spike");
        ui.add(
            egui::DragValue::new(&mut c.spike_delta_ms)
                .range(0.1..=60000.)
                .speed(1.)
                .prefix("+")
                .suffix(" ms"),
        );
        theme::label(
            ui,
            &format!("{} {} ms", l.t("逾時", "Timeout"), c.timeout_ms()),
        );
    });
    egui::CollapsingHeader::new(l.t("閘道與樣本上限", "Gateway & sample limit"))
        .id_salt("ping.extra")
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                theme::label(ui, "Gateway");
                optional(
                    ui,
                    &mut c.gateway_override,
                    l.t("自動 · IPv4", "Auto · IPv4"),
                );
                theme::label(ui, l.t("保留樣本", "Keep samples"));
                ui.add(egui::DragValue::new(&mut c.max_ring_samples).range(1..=36000));
                theme::mono(
                    ui,
                    &format!(
                        "≈ {:.1} min",
                        c.max_ring_samples as f64 * f64::from(c.interval_ms) / 60000.
                    ),
                );
            });
        });
    if *c != before {
        if c.gateway_override != before.gateway_override
            || c.public_target != before.public_target
            || c.custom_game_target != before.custom_game_target
        {
            p.preview = None;
            p.preview_error = None;
        }
        p.dirty = c
            .validate()
            .is_ok()
            .then(|| Instant::now() + Duration::from_millis(350));
    }
    if let Err(error) = c.validate() {
        theme::notice(
            ui,
            WARN,
            format!(
                "{} · {error}",
                l.t("設定無效，未儲存", "Invalid setting, not saved")
            ),
        );
    } else if p.temporary {
        theme::notice(
            ui,
            WARN,
            l.t("設定僅本次有效", "Settings apply to this session only"),
        );
    }
}

pub(crate) fn show(ui: &mut Ui, s: &mut State) {
    let l = s.lang;
    let running = s.job == Some(Job::Ping);
    header(ui, s, running);
    let p = &mut s.ping;
    let data = if running {
        p.progress.clone()
    } else {
        p.report.clone()
    };
    let help = l.t(
        "同時量度閘道與公網。紅點代表逾時，虛線為近 30 個有效樣本的中位數加上 Spike 門檻。",
        "Measures gateway and public latency together. Red dots mark timeouts. Dashed lines show the rolling spike thresholds.",
    );
    ScrollArea::vertical()
        .id_salt(("ping", running, data.is_some()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 8.).max(1.));
            if !running {
                ui.add_enabled_ui(p.probing.is_none() && !s.updates.installing(), |ui| {
                    settings(ui, l, p);
                });
            }
            if let Some(r) = data {
                report::show(ui, l, &r, running);
            } else if !running {
                theme::group_gap(ui);
                theme::label(ui, help);
            }
        });
}
