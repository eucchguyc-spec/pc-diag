//! Event-driven display. Snapshots, filters and list geometry are independent
//! of PnP collection. No native calls or periodic repaints originate here.
mod card;
mod table;
#[cfg(test)]
mod tests;
use crate::{
    jump,
    state::{Action, Lang, State},
    theme::{self, AMBER, BLUE, BORDER_HAIRLINE, GREEN, Glyph, MUTED, RED, TEXT, TEXT_MUTED},
};
use diag_model::{
    DeviceEntry as Device, DeviceHealthStatus as Status, DevicesDriversReport as Report,
    NativeJumpTarget as Target, UmdfBootEvidence, UsbEventAnomaly as Event,
};
use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Layout, Rect, RichText, Sense, Ui, pos2, vec2,
};
use std::sync::Arc;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum View {
    #[default]
    All,
    Problems,
    Usb,
    Drivers,
}

impl View {
    fn includes(self, d: &Device) -> bool {
        match self {
            Self::All => true,
            Self::Problems => d.is_abnormal(),
            Self::Usb => d.is_usb(),
            Self::Drivers => d.has_driver(),
        }
    }
    fn label(self, l: Lang) -> &'static str {
        match self {
            Self::All => l.t("全部裝置", "All devices"),
            Self::Problems => l.t("僅異常裝置", "Problems"),
            Self::Usb => l.t("USB 裝置與異常", "USB & events"),
            Self::Drivers => l.t("驅動程式清單", "Drivers"),
        }
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    pub report: Option<Arc<Report>>,
    pub pending: bool,
    error: Option<String>,
    mode: View,
    query: String,
    rows: Vec<usize>,
    issues: Vec<usize>,
    events: Vec<usize>,
    focus: Option<String>,
    collapsed: bool,
    dirty: bool,
    top: bool,
    #[cfg(debug_assertions)]
    recorded: bool,
}

impl Panel {
    pub(crate) fn focus_tag(&mut self, tag: diag_model::DiagnosticTag) {
        use diag_model::DiagnosticTag::*;
        self.mode = match tag {
            UsbErrorOrDisconnect | UsbPnpChurn => View::Usb,
            DeviceProblemCode | MissingDeviceDriver => View::Problems,
            _ => View::All,
        };
        self.query = if tag == MissingDeviceDriver {
            "Code 28".into()
        } else {
            String::new()
        };
        self.changed();
    }
    pub fn fail(&mut self, reason: String) {
        self.pending = false;
        self.error = Some(reason);
    }
    pub fn accept(&mut self, r: Arc<Report>) {
        if self.report.as_ref().is_some_and(|old| Arc::ptr_eq(old, &r)) {
            return;
        }
        self.error = None;
        self.pending = false;
        if r.live_delta
            .as_ref()
            .is_some_and(|d| !d.newly_problem_ids.is_empty())
        {
            self.collapsed = false;
            self.top = true;
            self.focus = r
                .live_delta
                .as_ref()
                .and_then(|d| d.newly_problem_ids.first().cloned());
        }
        self.report = Some(r);
        self.dirty = true;
    }
    #[cfg(debug_assertions)]
    pub(crate) fn preview(&mut self, report: Report, view: View, q: &str, recorded: bool) {
        *self = Self {
            mode: view,
            query: q.into(),
            recorded,
            ..Default::default()
        };
        self.accept(Arc::new(report));
    }
    fn changed(&mut self) {
        self.dirty = true;
        self.top = true;
        self.collapsed = false;
        self.focus = None;
    }
    fn rebuild(&mut self, r: &Report) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.rows.clear();
        self.issues.clear();
        self.events.clear();
        let q = self.query.trim();
        for (i, d) in r.devices.iter().enumerate() {
            if self.mode.includes(d) && d.matches_query(q) {
                self.rows.push(i);
                if d.is_abnormal() {
                    self.issues.push(i);
                }
            }
        }
        if self.mode == View::Usb {
            let q = q.to_lowercase();
            for (i, event) in r.recent_usb_events.iter().enumerate() {
                if q.is_empty()
                    || event_matches(event, &q)
                    || self.rows.iter().any(|&i| related(event, &r.devices[i]))
                {
                    self.events.push(i);
                }
            }
        }
    }
    fn selected(&self, r: &Report) -> usize {
        self.focus
            .as_ref()
            .and_then(|id| {
                self.issues
                    .iter()
                    .position(|i| r.devices[*i].instance_id.eq_ignore_ascii_case(id))
            })
            .unwrap_or(0)
    }
}

fn related(ev: &Event, d: &Device) -> bool {
    ev.device_instance_id
        .as_deref()
        .is_some_and(|id| !id.is_empty() && id.eq_ignore_ascii_case(&d.instance_id))
}

fn umdf_context(e: &Event) -> Option<&UmdfBootEvidence> {
    let evidence = e.umdf_boot.as_ref()?;
    let (channel, id) = event_record(e)?;
    (e.kind == "DriverLoadFailed219"
        && e.event_id == 219
        && channel.eq_ignore_ascii_case("System")
        && evidence.retry_record_id != 0
        && evidence.retry_record_id != id)
        .then_some(evidence)
}

fn likely_boot_timing(e: &Event) -> bool {
    umdf_context(e).is_some_and(|b| b.current_status == Some(Status::Healthy))
}

fn event_title(e: &Event, l: Lang) -> &str {
    match e.kind.as_str() {
        "DriverLoadFailed219" if likely_boot_timing(e) => l.t("疑似開機時序", "Likely boot timing"),
        "DriverLoadFailed219" => l.t("驅動載入失敗", "Driver load failed"),
        "DeviceStartFailed411" => l.t("裝置啟動失敗", "Start failed"),
        "UsbDescriptorFailed" => l.t("描述元錯誤", "Descriptor error"),
        "UsbDisconnectStorm" => l.t("反覆斷連", "Repeated drops"),
        "UsbPortReset" if e.event_id == 120 => l.t("開始重設", "Reset started"),
        "UsbPortReset" if e.event_id == 122 => l.t("重設失敗", "Reset failed"),
        "UsbPortReset" => l.t("USB 重設", "USB reset"),
        "UsbHubError" => l.t("USB 集線器異常", "USB hub issue"),
        "UsbRemoved" => l.t("裝置已移除", "Device removed"),
        _ => &e.kind,
    }
}

fn event_matches(e: &Event, q: &str) -> bool {
    [
        Some(e.kind.as_str()),
        Some(event_title(e, Lang::Zh)),
        Some(event_title(e, Lang::En)),
        Some(&e.summary),
        Some(&e.channel),
        e.device_name.as_deref(),
        e.device_instance_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|s| s.to_lowercase().contains(q))
        || e.event_id.to_string() == q
        || event_record(e).is_some_and(|(_, n)| n.to_string() == q.trim_start_matches('#'))
        || umdf_context(e).is_some_and(|b| {
            "umdf 10118".contains(q)
                || "驅動載入失敗".contains(q)
                || "driver load failed".contains(q)
                || [b.boot_record_id, b.retry_record_id]
                    .iter()
                    .any(|id| id.to_string() == q.trim_start_matches('#'))
        })
        || e.vid
            .as_ref()
            .is_some_and(|v| format!("vid_{v}").to_ascii_lowercase().contains(q))
        || e.pid
            .as_ref()
            .is_some_and(|p| format!("pid_{p}").to_ascii_lowercase().contains(q))
}

fn event_record(e: &Event) -> Option<(&str, u64)> {
    if e.channel.is_empty() || e.channel.eq_ignore_ascii_case("live") {
        return None;
    }
    e.event_record_id
        .filter(|&n| n != 0)
        .map(|id| (e.channel.as_str(), id))
}

fn status(d: &Device, l: Lang) -> (String, Color32) {
    match d.status {
        Status::Problem { problem_code, .. } => (
            format!("Code {problem_code}"),
            if problem_code == 28 { AMBER } else { RED },
        ),
        Status::Disabled => (l.t("已停用 · 22", "Disabled · 22").into(), MUTED),
        Status::Unknown => (l.t("未知", "Unknown").into(), MUTED),
        Status::NotStarted => (l.t("未啟動", "Not started").into(), AMBER),
        Status::Healthy
            if d.usb_detail
                .as_ref()
                .is_some_and(|u| u.has_disconnect_storm) =>
        {
            (l.t("閃斷", "Storm").into(), RED)
        }
        Status::Healthy if d.usb_error() => (l.t("USB 異常", "USB alert").into(), AMBER),
        Status::Healthy => (l.t("正常", "OK").into(), GREEN),
    }
}

fn warning(p: &Panel, r: &Report, l: Lang) -> Option<(String, Color32)> {
    if let Some(error) = &p.error {
        return Some((error.clone(), RED));
    }
    if !r.inventory_complete {
        return Some((l.t("清單不完整", "Partial inventory").into(), AMBER));
    }
    let delta = r.live_delta.as_ref()?;
    if let Some(d) = r.devices.iter().find(|d| {
        delta
            .newly_problem_ids
            .iter()
            .any(|i| i.eq_ignore_ascii_case(&d.instance_id))
    }) {
        return Some((
            format!(
                "{}  ·  {}  ·  {}",
                l.t("新增異常", "New problem"),
                status(d, l).0,
                d.friendly_name
            ),
            RED,
        ));
    }
    if delta.newly_connected_ids.is_empty() && delta.disconnected_ids.is_empty() {
        return None;
    }
    let usb = delta
        .newly_connected_ids
        .iter()
        .chain(&delta.disconnected_ids)
        .all(|id| id.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("USB\\")));
    let title = if usb { "USB" } else { l.t("變更", "Changes") };
    Some((
        format!(
            "{title}  +{}  /  −{}",
            delta.newly_connected_ids.len(),
            delta.disconnected_ids.len()
        ),
        BLUE,
    ))
}

fn controls(ui: &mut Ui, p: &Panel, l: Lang, actions: &mut Vec<Action>) {
    let report = p.report.as_deref();
    let mut active = report.is_some_and(|r| r.auto_refresh_enabled);
    let compact = ui.available_width() < 915.;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.;
        theme::title(ui, l.t("裝置與驅動程式", "Devices & Drivers"));
        #[cfg(debug_assertions)]
        if p.recorded {
            ui.label(
                RichText::new(l.t("已擷取", "Recorded"))
                    .size(theme::DATA_SIZE)
                    .color(MUTED),
            );
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_enabled(
                    !p.pending,
                    Button::new(
                        RichText::new(if p.pending {
                            l.t("掃描中", "Scanning")
                        } else {
                            l.t("重新掃描", "Rescan")
                        })
                        .color(BLUE),
                    )
                    .min_size(vec2(88., 31.)),
                )
                .clicked()
            {
                actions.push(Action::RefreshDevices);
            }
            ui.separator();
            if ui
                .add_enabled(
                    !p.pending,
                    egui::Checkbox::new(&mut active, l.t("即時熱插拔監聽", "Watch hot-plug")),
                )
                .changed()
            {
                actions.push(Action::WatchDevices(active));
            }
            let state = if active {
                l.t("監聽中 (事件驅動)", "Event-driven")
            } else if p.pending {
                l.t("連接中", "Connecting")
            } else {
                l.t("已暫停", "Off")
            };
            let c = if active { GREEN } else { MUTED };
            ui.label(RichText::new(state).color(MUTED).size(theme::DATA_SIZE));
            let (rect, _) = ui.allocate_exact_size(vec2(8., 12.), Sense::hover());
            ui.painter().circle_filled(rect.center(), 3., c);
            if let Some(r) = report
                && !compact
                && r.warnings.is_empty()
                && p.error.is_none()
                && warning(p, r, l).is_none()
            {
                ui.label(
                    RichText::new(crate::clock::get(ui).tagged(r.collected_at_utc, "%H:%M:%S"))
                        .monospace()
                        .size(theme::DATA_SIZE)
                        .color(MUTED),
                );
            }
            if let Some(r) = report {
                if !r.warnings.is_empty() {
                    theme::badge(
                        ui,
                        &format!("{} {}", l.t("警告", "Notes"), r.warnings.len()),
                        AMBER,
                    )
                    .on_hover_text(r.warnings.join("\n"));
                }
                if let Some((message, c)) = warning(p, r, l) {
                    // Anchor the dot to this label, not to the adjacent watcher.
                    let mut label = egui::text::LayoutJob::default();
                    label.append(
                        &message,
                        12.,
                        egui::TextFormat::simple(FontId::proportional(theme::DATA_SIZE), MUTED),
                    );
                    let response = ui.add(egui::Label::new(label).truncate());
                    ui.painter()
                        .circle_filled(response.rect.left_center() + vec2(3., 0.), 3., c);
                    response.on_hover_text(message);
                }
            }
        });
    });
}

fn summary(ui: &mut Ui, r: &Report, l: Lang) {
    let h = if ui.available_height() < 510. {
        52.
    } else {
        66.
    };
    let total = ui.available_width();
    let w = total / 4.;
    let (area, _) = ui.allocate_exact_size(vec2(total, h), Sense::hover());
    let painter = ui.painter_at(area);
    let alarm = |n| {
        if n > 0 {
            RED
        } else if !r.inventory_complete {
            AMBER
        } else {
            TEXT_MUTED
        }
    };
    for (i, (label, n, c)) in [
        (
            l.t("問題裝置", "Problems"),
            r.problem_device_count,
            alarm(r.problem_device_count),
        ),
        (
            l.t("USB 異常 / 斷連", "USB errors / drops"),
            r.usb_error_count,
            alarm(r.usb_error_count),
        ),
        (
            l.t("漏裝驅動 · Code 28", "Missing · Code 28"),
            r.missing_driver_count,
            if r.missing_driver_count > 0 {
                AMBER
            } else {
                alarm(0)
            },
        ),
        (
            l.t("已連接裝置", "Connected devices"),
            r.total_devices,
            TEXT,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let b = Rect::from_min_size(area.min + vec2(i as f32 * w, 0.), vec2(w, h));
        if i > 0 {
            painter.vline(b.left(), b.shrink(6.).y_range(), (1., BORDER_HAIRLINE));
        }
        let x = b.left() + if i == 0 { 8. } else { 20. };
        let title_y = b.center().y - 15.;
        let alert = c == RED || c == AMBER;
        if alert {
            painter.circle_filled(pos2(x + 3., title_y), 3., c);
        }
        painter.text(
            pos2(x + if alert { 12. } else { 0. }, title_y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(theme::SECTION_SIZE),
            MUTED,
        );
        painter.text(
            pos2(x, b.center().y + 10.),
            Align2::LEFT_CENTER,
            n.to_string(),
            FontId::monospace(if h < 60. { 24. } else { 26. }),
            if n == 0 && !alert { TEXT_MUTED } else { TEXT },
        );
    }
}

fn filters(ui: &mut Ui, p: &mut Panel, r: &Report, l: Lang) {
    let compact = ui.available_width() < 916.;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        ui.spacing_mut().interact_size.y = 30.;
        for mode in [View::All, View::Problems, View::Usb, View::Drivers] {
            let selected = p.mode == mode;
            if theme::tab(ui, selected, mode.label(l)).clicked() && !selected {
                p.mode = mode;
                p.changed();
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clear = !p.query.is_empty();
            if clear && ui.button(l.t("清除", "Clear")).clicked() {
                p.query.clear();
                p.changed();
            }
            let w = (ui.available_width() - if compact { 82. } else { 136. }).clamp(118., 344.);
            let hint = if compact {
                l.t("名稱、ID、.sys", "Name, ID, .sys")
            } else {
                l.t("裝置名稱、VID、Code 43、.sys", "Name, VID, Code 43, .sys")
            };
            let edit = ui.add_sized(
                vec2(w, 30.),
                egui::TextEdit::singleline(&mut p.query)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY),
            );
            crate::find::focus(ui, crate::state::Page::Devices, &edit);
            if edit.changed() {
                p.changed();
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                p.query.clear();
                p.changed();
            }
            p.rebuild(r);
            let (icon, _) = ui.allocate_exact_size(vec2(19., 30.), Sense::hover());
            theme::glyph(
                ui.painter(),
                icon.shrink2(vec2(0., 6.)),
                Glyph::Lookup,
                MUTED,
            );
            if ui.available_width() > 60. {
                let n = p.rows.len();
                ui.label(
                    RichText::new(format!("{n} / {}", r.total_devices))
                        .size(theme::DATA_SIZE)
                        .monospace()
                        .color(MUTED),
                );
            }
        });
    });
}

pub(crate) fn show(ui: &mut Ui, s: &mut State) {
    let p = &mut s.devices;
    let l = s.lang;
    let short = ui.available_height() < 510.;
    ui.spacing_mut().item_spacing.y = 6.;
    controls(ui, p, l, &mut s.actions);
    let Some(report) = p.report.clone() else {
        if let Some(message) = p.error.as_ref() {
            ui.horizontal_wrapped(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(6., 12.), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3., RED);
                theme::mono(ui, message);
            });
        } else {
            theme::label(ui, l.t("讀取 PnP 裝置清單", "Reading PnP inventory"));
        }
        return;
    };
    summary(ui, &report, l);
    if !short {
        theme::group_gap(ui);
    }
    filters(ui, p, &report, l);
    if !p.issues.is_empty() && p.mode != View::Drivers {
        card::show(ui, p, &report, l);
    }
    table::show(ui, p, &report, l);
}
