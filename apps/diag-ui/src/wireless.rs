//! One optional watcher runs independently of snapshots, exports and stress jobs.
use crate::{
    state::{Action, Lang, Page, State},
    theme::{self, ERR, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN},
};
use diag_core::{DiagController, DiagEvent, TaskHandle, wireless::WirelessWatch};
use diag_model::{
    WirelessAdapterInfo as Adapter, WirelessChange as Kind, WirelessDiagnosticsReport as Report,
    WirelessIncident as Incident,
};
use eframe::egui::{self, Align, Context, Key, Layout, Modifiers, RichText, Ui};
use std::{
    collections::VecDeque,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

mod inspection;
pub(crate) mod ping;
#[cfg(test)]
mod tests;
mod timeline;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Tab {
    #[default]
    Inspect,
    Ping,
    Watch,
}

pub(crate) enum Command {
    Inspect,
    Start,
    Stop,
    Export,
    ExportIncident(u64),
}

#[derive(Default)]
pub(crate) struct Panel {
    tab: Tab,
    pub report: Option<Arc<Report>>,
    pub status: Option<Arc<Report>>,
    pub alert: Option<Arc<Incident>>,
    pub owns_sampling: bool,
    history: VecDeque<Arc<Incident>>,
    selected: Option<u64>,
    newest: u64,
    requested: bool,
    inspection: Option<TaskHandle>,
    export: Option<TaskHandle>,
    watcher: Option<WirelessWatch>,
    started: Option<Instant>,
    stopping: bool,
    elapsed: Duration,
    error: Option<String>,
    saved: Option<std::path::PathBuf>,
}

impl Panel {
    pub(crate) fn on_ping(&self) -> bool {
        self.tab == Tab::Ping
    }
    pub(crate) fn open_ping(&mut self) {
        self.tab = Tab::Ping;
    }
    pub fn busy(&self) -> bool {
        self.inspection.is_some() || self.export.is_some() || self.watcher.is_some()
    }
    pub fn awaiting_worker(&self) -> bool {
        self.inspection.is_some()
            || self.export.is_some()
            || (self.watcher.is_some() && (self.stopping || self.status.is_none()))
    }
    pub fn shutdown(&mut self) {
        self.stopping = true;
        if let Some(w) = &self.watcher {
            w.stop();
        }
        if let Some(t) = &self.inspection {
            t.cancel();
        }
    }
    pub fn accept(&mut self, item: Arc<Incident>, show_popup: bool) {
        if let Some(existing) = self.history.iter_mut().find(|e| e.id == item.id) {
            // A short Ethernet interruption may already have recovered while
            // the alert is open. Refresh its evidence without rearming it.
            if self.alert.as_ref().is_some_and(|open| open.id == item.id) {
                self.alert = Some(item.clone());
            }
            *existing = item;
            return;
        }
        // A refreshed +/-30 s window has the same ID. Never reopen a dismissed
        // alert, even after its original row has rolled out of history.
        if item.id <= self.newest {
            return;
        }
        self.newest = item.id;
        if alarm(item.kind) && show_popup && !self.stopping {
            self.alert = Some(item.clone());
        }
        self.history.push_front(item);
        self.history.truncate(256);
    }
}

fn alarm(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::ControllerDropout
            | Kind::LanLinkFlap
            | Kind::LanSpeedDrop
            | Kind::LanControllerDropout
    )
}

pub(crate) fn dispatch(command: Command, s: &mut State, ctrl: &DiagController) -> io::Result<()> {
    let p = &mut s.wireless;
    match command {
        Command::Inspect if p.inspection.is_none() => {
            p.requested = true;
            p.error = None;
            p.inspection = Some(ctrl.start_wireless_inspection(14)?);
        }
        Command::Start if p.watcher.is_none() => {
            p.error = None;
            let watcher = ctrl.start_wireless_watch(s.completion.wireless_attention())?;
            p.status = None;
            p.stopping = false;
            p.started = Some(Instant::now());
            p.watcher = Some(watcher);
            if !s.monitor.started && s.sensors.live {
                match ctrl.set_sensor_poll_interval_ms(Some(s.monitor.interval_ms)) {
                    Ok(()) => {
                        s.monitor.started = true;
                        p.owns_sampling = true;
                    }
                    Err(e) => p.error = Some(format!("Sensors · {e}")),
                }
            }
        }
        Command::Stop => {
            if let Some(w) = &p.watcher {
                p.stopping = true;
                p.alert = None;
                w.stop();
            }
        }
        Command::Export if p.export.is_none() => {
            if let Some(report) = &p.report {
                p.export = Some(ctrl.export_wireless(report.clone())?);
                p.saved = None;
            }
        }
        Command::ExportIncident(id) if p.export.is_none() => {
            if let Some(row) = p.history.iter().find(|row| row.id == id) {
                p.export = Some(ctrl.export_wireless_incident(row.clone())?);
                p.saved = None;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn poll(s: &mut State, ctrl: &DiagController) -> Vec<DiagEvent> {
    let p = &mut s.wireless;
    let mut events = Vec::new();
    for slot in [&mut p.inspection, &mut p.export] {
        if slot.as_ref().is_some_and(TaskHandle::is_finished)
            && let Some(task) = slot.take()
        {
            events.extend(task.events.try_iter());
        }
    }
    if let Some(w) = &p.watcher {
        let done = w.is_finished();
        events.extend(w.drain());
        if done {
            p.watcher = None;
            // Suppress queued popups through this drain. Start clears the latch.
            p.elapsed = p.started.take().map_or(Duration::ZERO, |t| t.elapsed());
            if std::mem::take(&mut p.owns_sampling) {
                if let Err(e) = ctrl.set_sensor_poll_interval_ms(None) {
                    p.error = Some(e.to_string())
                }
                s.monitor.started = false;
            }
        }
    }
    events.retain(|e| match e {
        DiagEvent::Failed(msg) => {
            p.error = Some(msg.clone());
            false
        }
        DiagEvent::Saved(path) => {
            p.saved = Some(path.clone());
            false
        }
        DiagEvent::Done => false,
        _ => true,
    });
    events
}

pub(crate) fn show(ui: &mut Ui, s: &mut State) {
    let l = s.lang;
    let p = &mut s.wireless;
    let mut next = None;
    let unlocked = !s.updates.installing();
    let mut entered_ping = false;
    ui.horizontal(|ui| {
        theme::icon(ui, Page::Wireless, TEXT_SECONDARY);
        theme::title(ui, l.t("網絡與藍牙", "Network & Bluetooth"));
        if p.tab == Tab::Inspect {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        unlocked && p.report.is_some() && p.export.is_none(),
                        egui::Button::new(l.t("匯出報告", "Export report")),
                    )
                    .on_hover_text("Markdown + JSON")
                    .clicked()
                {
                    next = Some(Command::Export)
                }
                if ui
                    .add_enabled(
                        unlocked && p.inspection.is_none(),
                        egui::Button::new(l.t("重新掃描", "Rescan")),
                    )
                    .clicked()
                {
                    next = Some(Command::Inspect)
                }
                if p.inspection.is_some() {
                    ui.spinner();
                }
            });
        }
    });
    ui.add_space(6.);
    ui.horizontal_wrapped(|ui| {
        theme::tab_value(
            ui,
            &mut p.tab,
            Tab::Inspect,
            l.t("網絡與藍牙體檢", "Network & Bluetooth check"),
        );
        entered_ping = theme::tab_value(
            ui,
            &mut p.tab,
            Tab::Ping,
            l.t("跳 Ping 測試", "Ping spikes"),
        )
        .changed();
        theme::tab_value(
            ui,
            &mut p.tab,
            Tab::Watch,
            l.t("失聯哨兵", "Dropout watcher"),
        );
        if p.watcher.is_some() {
            ui.label(RichText::new(l.t("監聽中", "Listening")).color(TEXT_SECONDARY));
        }
    });
    theme::divider(ui);
    if p.on_ping() {
        if entered_ping && unlocked && s.job != Some(crate::state::Job::Ping) && s.ping.ready() {
            s.send(Action::ProbePing);
        }
        ping::show(ui, s);
        return;
    }
    if let Some(error) = &p.error {
        theme::notice(ui, WARN, error);
    }
    if let Some(path) = &p.saved {
        ui.add(
            egui::Label::new(
                RichText::new(format!("Markdown + JSON  ·  {}", path.display()))
                    .monospace()
                    .color(TEXT_SECONDARY),
            )
            .truncate(),
        )
        .on_hover_text(path.display().to_string());
    }
    if p.tab == Tab::Inspect && !p.requested && p.report.is_none() && unlocked {
        next = Some(Command::Inspect);
    }
    egui::ScrollArea::vertical()
        .id_salt(("wireless", p.tab))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(8.);
            match p.tab {
                Tab::Inspect => {
                    if let Some(report) = &p.report {
                        inspection::show(ui, l, report);
                    } else if p.error.is_none() {
                        theme::label(
                            ui,
                            l.t(
                                "正在讀取裝置、電源設定與事件紀錄…",
                                "Reading devices, power settings and event logs…",
                            ),
                        );
                    }
                }
                Tab::Ping => {}
                Tab::Watch => {
                    let prefs = &mut s.completion.settings;
                    ui.horizontal_wrapped(|ui| {
                        if p.watcher.is_some() {
                            if ui
                                .add_enabled(
                                    !p.stopping,
                                    egui::Button::new(l.t("停止監聽", "Stop watching")),
                                )
                                .clicked()
                            {
                                next = Some(Command::Stop)
                            }
                            ui.ctx().request_repaint_after(Duration::from_secs(1));
                        } else if ui
                            .add_enabled_ui(unlocked, |ui| {
                                theme::primary(ui, l.t("開始監聽", "Start watching"))
                            })
                            .inner
                            .clicked()
                        {
                            next = Some(Command::Start)
                        }
                        let seconds = p.started.map_or(p.elapsed, |t| t.elapsed()).as_secs();
                        theme::mono(
                            ui,
                            &format!(
                                "{:02}:{:02}:{:02}",
                                seconds / 3600,
                                seconds / 60 % 60,
                                seconds % 60
                            ),
                        );
                        ui.add_space(10.);
                        ui.checkbox(&mut prefs.popup, l.t("失聯時彈窗", "Dropout popup"));
                        ui.checkbox(
                            &mut prefs.flash,
                            l.t("背景閃爍工作列", "Flash in background"),
                        );
                        theme::label(ui, l.t("與鈴鐺同步", "Shared with alerts"));
                    });
                    if let Some(cmd) = watch(ui, l, p, unlocked) {
                        next = Some(cmd)
                    }
                }
            }
            ui.add_space(16.);
        });
    timeline::take(ui.ctx(), s);
    if let Some(cmd) = next {
        s.send(Action::Wireless(cmd));
    }
}

fn link(l: Lang, list: &[Adapter]) -> &str {
    if list.iter().any(Adapter::online) {
        l.t("在線", "Present")
    } else if list.is_empty() {
        l.t("未偵測到", "Not detected")
    } else {
        l.t("未就緒", "Unavailable")
    }
}

fn watch(ui: &mut Ui, l: Lang, p: &mut Panel, unlocked: bool) -> Option<Command> {
    let mut next = None;
    if let Some(r) = &p.status {
        ui.horizontal_wrapped(|ui| {
            if !r.inventory_available {
                theme::label(
                    ui,
                    l.t("無法讀取控制器狀態", "Controller state unavailable"),
                );
                return;
            }
            inspection::lan_status(ui, l, &r.lan_adapters);
            for (name, list) in [
                ("Wi-Fi", &r.wifi_adapters),
                ("Bluetooth", &r.bluetooth_adapters),
            ] {
                theme::label(ui, name);
                ui.label(RichText::new(link(l, list)).monospace().color(
                    if list.iter().any(Adapter::online) {
                        TEXT_PRIMARY
                    } else {
                        WARN
                    },
                ));
                ui.add_space(14.);
            }
            theme::label(ui, &r.collected_at_local);
        });
        for w in &r.warnings {
            theme::notice(ui, WARN, w);
        }
    }
    theme::group_gap(ui);
    theme::section_label(ui, l.t("即時事件 · 本機時間", "Live events · Local time"));
    theme::divider(ui);
    if p.history.is_empty() {
        theme::label(
            ui,
            l.t(
                "尚無事件。失聯、斷線或降速時自動記錄前後 30 秒。",
                "No events. Dropouts, link loss and speed drops capture ±30 seconds.",
            ),
        );
    }
    for row in &p.history {
        let open = p.selected == Some(row.id);
        let severe = alarm(row.kind);
        let response = ui
            .horizontal(|ui| {
                ui.set_min_height(26.);
                ui.label(
                    RichText::new(&row.timestamp_local)
                        .monospace()
                        .color(TEXT_MUTED),
                );
                ui.label(
                    RichText::new(&row.trigger).color(if row.kind == Kind::LanSpeedDrop {
                        WARN
                    } else if severe {
                        ERR
                    } else {
                        TEXT_SECONDARY
                    }),
                );
                ui.add(
                    egui::Label::new(RichText::new(&row.detail).monospace().color(TEXT_SECONDARY))
                        .truncate(),
                )
                .on_hover_text(&row.detail);
            })
            .response;
        if severe {
            let hit = ui
                .interact(
                    response.rect,
                    ui.id().with(("dropout", row.id)),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if hit.clicked() {
                p.selected = (!open).then_some(row.id);
            }
            if hit.hovered() {
                ui.painter()
                    .hline(hit.rect.x_range(), hit.rect.bottom(), (1., TEXT_MUTED));
            }
        }
        if open && let Some(snapshot) = &row.snapshot {
            ui.push_id(row.id, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            unlocked && p.export.is_none(),
                            egui::Button::new(l.t("匯出現場快照", "Export capture")),
                        )
                        .on_hover_text("Markdown + JSON")
                        .clicked()
                    {
                        next = Some(Command::ExportIncident(row.id))
                    }
                    theme::label(
                        ui,
                        if snapshot.window_complete {
                            l.t("前後 30 秒", "±30 s")
                        } else {
                            l.t("後段未收集完整", "Trailing window incomplete")
                        },
                    );
                    if snapshot.new_usb_43 {
                        ui.colored_label(WARN, "USB Code 43");
                    }
                });
                let t = &snapshot.temperatures;
                ui.horizontal_wrapped(|ui| {
                    for (name, temp) in [
                        ("CPU", t.cpu_c),
                        ("GPU", t.gpu_c),
                        ("Board", t.board_c),
                        ("System", t.system_c),
                    ] {
                        theme::label(ui, name);
                        theme::mono(
                            ui,
                            &temp.map_or_else(|| "N/A".into(), |x| format!("{x:.1} °C")),
                        );
                        ui.add_space(8.);
                    }
                });
                for w in &snapshot.warnings {
                    theme::notice(ui, WARN, w)
                }
                if let Some(prior) = &snapshot.previous_lan {
                    ui.horizontal_wrapped(|ui| {
                        theme::label(ui, l.t("異常前", "Before incident"));
                        theme::mono(
                            ui,
                            &format!(
                                "{} · {}",
                                prior.name,
                                inspection::speed(prior.link_speed_mbps)
                            ),
                        )
                        .on_hover_text(&prior.instance_id);
                        if let Some(ms) = row.lan_recovery_ms {
                            theme::label(
                                ui,
                                &format!(
                                    "{} {:.2} s",
                                    l.t("恢復耗時", "Recovered in"),
                                    ms as f64 / 1000.
                                ),
                            );
                        }
                    });
                }
                if let Some(delta) = &snapshot.lan_mib_delta {
                    inspection::mib_delta(ui, l, delta);
                } else if snapshot.previous_lan.is_some() {
                    theme::label(
                        ui,
                        l.t("LAN 計數變化未能取得", "LAN counter changes unavailable"),
                    );
                }
                inspection::devices(
                    ui,
                    l,
                    &snapshot.lan,
                    &snapshot.wifi,
                    &snapshot.bluetooth,
                    &snapshot.usb_anomalies,
                );
                inspection::events(ui, l, &snapshot.events);
                theme::group_gap(ui);
            });
        }
        theme::divider(ui);
    }
    next
}

pub(crate) fn alert(ctx: &Context, s: &mut State) {
    let Some(item) = s.wireless.alert.clone() else {
        return;
    };
    let l = s.lang;
    let mut details = false;
    let mut close = false;
    let id = egui::Id::new("wireless-incident");
    egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .frame(theme::modal_frame().stroke((1., theme::BORDER_HAIRLINE)))
        .backdrop_color(theme::MODAL_SCRIM)
        .show(ctx, |ui| {
            ui.set_width(412.);
            ui.horizontal(|ui| {
                theme::title(ui, l.t("失聯哨兵", "Dropout watcher"));
                ui.colored_label(ERR, "ALERT");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    theme::mono(ui, &item.timestamp_local);
                });
            });
            theme::divider(ui);
            ui.label(RichText::new(&item.trigger).strong().color(TEXT_PRIMARY));
            ui.label(
                RichText::new(&item.detail)
                    .monospace()
                    .color(TEXT_SECONDARY),
            );
            theme::group_gap(ui);
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut s.completion.settings.popup,
                    l.t("失聯時彈窗", "Dropout popup"),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = theme::primary(ui, l.t("關閉", "Close")).clicked();
                    details = ui.button(l.t("查看詳情", "Details")).clicked();
                });
            });
        });
    if details
        || close
        || ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Enter)
                || i.consume_key(Modifiers::NONE, Key::Escape)
        })
    {
        s.wireless.alert = None;
        if details {
            s.wireless.selected = Some(item.id);
            s.wireless.tab = Tab::Watch;
            s.send(Action::Go(Page::Wireless, None));
        }
        ctx.request_repaint();
    }
}
