//! Render one read-only snapshot. Re-resolve rule text from the current
//! immutable index so an open report also reflects a rule database hot swap.
use crate::{
    jump, rules,
    state::Lang,
    theme::{self, ERR, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN},
};
use diag_model::{
    KnownErrorMatchCriteria, KnownErrorRule, KnownErrorsIndex, LanAdapterInfo as Lan,
    LanMibCounters, LanOperStatus, PowerRiskLevel, UsbAnomalyDevice,
    WirelessAdapterInfo as Adapter, WirelessDiagnosticsReport as Report,
    WirelessEventRecord as Event, WirelessQuadrant as Quadrant,
};
use eframe::egui::{self, Align, Color32, FontId, Layout, Rect, Sense, Ui, pos2, vec2};

fn section(ui: &mut Ui, title: &str) {
    theme::group_gap(ui);
    theme::section_label(ui, title);
    theme::divider(ui);
}

// Reserve the full extent in the parent's scroll area. Only visible rows
// incur layout, rule matching and native button costs.
pub(super) fn rows(
    ui: &mut Ui,
    count: usize,
    height: f32,
    mut draw: impl FnMut(&mut Ui, usize, Rect),
) {
    if count == 0 {
        return;
    }
    let (area, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), count as f32 * height),
        Sense::hover(),
    );
    let clip = ui.clip_rect().intersect(area);
    if !clip.is_positive() {
        return;
    }
    let start = ((clip.top() - area.top()) / height).floor() as usize;
    let end = ((clip.bottom() - area.top()) / height).ceil() as usize;
    let table_id = ui.next_auto_id();
    for i in start..end.min(count) {
        let row = Rect::from_min_size(
            pos2(area.left(), area.top() + i as f32 * height),
            vec2(area.width(), height),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt((table_id, i)).max_rect(row));
        child.shrink_clip_rect(row);
        theme::row(&child, row, child.rect_contains_pointer(row), false);
        draw(&mut child, i, row.shrink2(vec2(5., 0.)));
    }
}

// Single-line text, with full values available in the row tooltip.
pub(super) fn cell(ui: &Ui, area: Rect, value: &str, color: Color32) {
    if area.width() <= 6. {
        return;
    }
    let font = if value.is_ascii() {
        FontId::monospace(theme::DATA_SIZE)
    } else {
        FontId::proportional(theme::SECTION_SIZE)
    };
    let mut job = egui::text::LayoutJob::simple_singleline(value.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(area.width() - 6.);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        pos2(area.left(), area.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
}

pub(super) fn split(rect: Rect, width: f32) -> (Rect, Rect) {
    let x = rect.left() + width.clamp(0., rect.width().max(0.));
    (
        Rect::from_min_max(rect.min, pos2(x, rect.bottom())),
        Rect::from_min_max(pos2(x, rect.top()), rect.max),
    )
}

pub(super) fn pair(ui: &Ui, rect: Rect, main: &str, sub: &str, color: Color32) {
    let mut first = rect;
    let mut second = rect;
    first.max.y = rect.center().y + 2.;
    second.min.y = rect.center().y - 2.;
    cell(ui, first, main, color);
    cell(ui, second, sub, TEXT_SECONDARY);
}

fn action(ui: &mut Ui, r: Rect) -> Ui {
    let mut buttons = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(r)
            .layout(Layout::right_to_left(Align::Center)),
    );
    buttons.spacing_mut().button_padding.x = 5.;
    buttons
}

fn status(l: Lang, present: bool, code: u32) -> (String, Color32) {
    let mut s = if present && code == 0 {
        l.t("在線", "Present").to_owned()
    } else if present {
        format!("Code {code}")
    } else {
        l.t("已中斷（幽靈）", "Disconnected (hidden)").to_owned()
    };
    if !present && code != 0 {
        s.push_str(&format!(" · Code {code}"));
    }
    (
        s,
        match (present, code) {
            (false, _) => TEXT_MUTED,
            (_, 10 | 43) => ERR,
            (_, 0) => TEXT_SECONDARY,
            _ => WARN,
        },
    )
}

fn identity(vid: Option<&str>, pid: Option<&str>) -> String {
    format!("VID {} · PID {}", vid.unwrap_or("—"), pid.unwrap_or("—"))
}

fn problem_rule<'a>(
    db: &'a KnownErrorsIndex,
    code: u32,
    id: &str,
    keyword: &str,
) -> Option<&'a KnownErrorRule> {
    if code == 0 {
        return None;
    }
    db.find(&KnownErrorMatchCriteria {
        cm_prob_code: Some(code),
        keyword_contains: Some(keyword.into()),
        // A USB transport does not turn a known Bluetooth controller into
        // an unknown USB node. Keep transport rules on the USB anomaly row.
        vid_pid_prefix: (keyword == "USB").then(|| id.to_owned()),
        ..Default::default()
    })
}

fn rule_tip(ui: &mut Ui, rule: Option<&KnownErrorRule>) {
    if let Some(rule) = rule {
        theme::divider(ui);
        theme::mono(ui, &rule.id);
        ui.label(&rule.spec);
        ui.label(&rule.check);
    }
}

fn adapter_rows(
    ui: &mut Ui,
    l: Lang,
    label: &str,
    keyword: &str,
    devices: &[Adapter],
    db: &KnownErrorsIndex,
) {
    let online = devices.iter().filter(|d| d.online()).count();
    section(
        ui,
        &format!(
            "{label}   ·   {online} / {} {}",
            devices.len(),
            l.t("在線", "online")
        ),
    );
    if devices.is_empty() {
        theme::label(ui, l.t("未列出控制器", "No controllers listed"));
        return;
    }
    rows(ui, devices.len(), 46., |ui, i, row| {
        let d = &devices[i];
        let (content, buttons) = split(row, row.width() - 92.);
        let (name, rest) = split(content, content.width() * 0.38);
        let (health, driver) = split(rest, content.width() * 0.30);
        let (state, color) = status(l, d.is_present, d.cm_prob_code);
        let detail = format!(
            "{} · {} · {}",
            d.chip_vendor,
            d.interface_type,
            identity(d.vid.as_deref(), d.pid.as_deref())
        );
        let link = format!(
            "{} {} · {}",
            l.t("射頻", "Radio"),
            d.radio_state,
            d.link_state
        );
        let vendor = format!(
            "{} · {}",
            d.driver_provider.as_deref().unwrap_or("—"),
            d.driver_date.as_deref().unwrap_or("—")
        );
        pair(
            ui,
            name,
            &d.name,
            &detail,
            if d.is_present {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
        );
        pair(ui, health, &state, &link, color);
        pair(
            ui,
            driver,
            d.driver_version.as_deref().unwrap_or("—"),
            &vendor,
            TEXT_PRIMARY,
        );
        ui.interact(content, ui.id().with("device"), Sense::hover())
            .on_hover_ui(|ui| {
                ui.set_max_width(490.);
                ui.label(&d.name);
                theme::mono(ui, &d.instance_id);
                theme::mono(ui, &detail);
                theme::mono(ui, &format!("{state} · {} · {link}", d.status));
                theme::mono(
                    ui,
                    &format!("{vendor} · {}", d.driver_version.as_deref().unwrap_or("—")),
                );
                if let Some(guid) = &d.interface_guid {
                    theme::mono(ui, guid);
                }
                rule_tip(
                    ui,
                    problem_rule(db, d.cm_prob_code, &d.instance_id, keyword),
                );
            });
        if diag_core::native_jump::valid_device_instance_id(&d.instance_id) {
            jump::device(&mut action(ui, buttons), l, &d.instance_id);
        }
    });
}

pub(super) fn speed(mbps: Option<u64>) -> String {
    match mbps {
        Some(v) if v >= 1000 && v.is_multiple_of(1000) => format!("{} Gbps", v / 1000),
        Some(v) if v >= 1000 && v.is_multiple_of(100) => format!("{:.1} Gbps", v as f64 / 1000.),
        Some(v) if v > 0 => format!("{v} Mbps"),
        _ => "—".to_owned(),
    }
}

fn lan_state(l: Lang, d: &Lan) -> (String, Color32) {
    if !d.online() {
        return status(l, d.is_present, d.cm_prob_code);
    }
    match d.oper_status {
        LanOperStatus::Up => (
            d.link_speed_mbps.map_or_else(
                || l.t("已連線", "Up").to_owned(),
                |_| speed(d.link_speed_mbps),
            ),
            if d.is_speed_degraded {
                WARN
            } else {
                TEXT_PRIMARY
            },
        ),
        LanOperStatus::Disconnected => (l.t("未接線", "Disconnected").to_owned(), TEXT_SECONDARY),
        LanOperStatus::Down => (l.t("鏈路中斷", "Down").to_owned(), WARN),
        LanOperStatus::Unknown => (l.t("狀態未知", "Unknown").to_owned(), TEXT_MUTED),
    }
}

pub(super) fn lan_status(ui: &mut Ui, l: Lang, adapters: &[Lan]) {
    theme::label(ui, "LAN");
    let mut visible = adapters.iter().filter(|d| d.is_present).peekable();
    if visible.peek().is_none() {
        theme::label(ui, l.t("未偵測到", "Not detected"));
    }
    for d in visible {
        let (state, ink) = lan_state(l, d);
        ui.label(egui::RichText::new(state).monospace().color(ink))
            .on_hover_text(&d.name);
    }
    ui.add_space(14.);
}

pub(super) fn mib_delta(ui: &mut Ui, l: Lang, m: &LanMibCounters) {
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, l.t("LAN 累加值變化 · 收 / 發", "LAN Δ · In / Out"));
        for (name, a, b) in [
            ("Errors", m.in_errors, m.out_errors),
            ("Discards", m.in_discards, m.out_discards),
            ("Bytes", m.rx_bytes, m.tx_bytes),
        ] {
            let ink = if name != "Bytes" && (a > 0 || b > 0) {
                WARN
            } else {
                TEXT_PRIMARY
            };
            theme::label(ui, name);
            ui.label(
                egui::RichText::new(format!("{a} / {b}"))
                    .monospace()
                    .color(ink),
            );
        }
    });
}

fn lan_rows(ui: &mut Ui, l: Lang, devices: &[Lan], db: &KnownErrorsIndex) {
    section(
        ui,
        &format!(
            "{}  ·  {}",
            l.t("有線網卡 (LAN)", "Ethernet (LAN)"),
            devices.len()
        ),
    );
    if devices.is_empty() {
        theme::label(ui, l.t("未列出有線網卡", "No wired adapters listed"));
        return;
    }
    rows(ui, devices.len(), 48., |ui, i, row| {
        let d = &devices[i];
        let (body, buttons) = split(row, row.width() - 92.);
        let (name, rest) = split(body, body.width() * 0.32);
        let (link, rest) = split(rest, body.width() * 0.20);
        let (errors, driver) = split(rest, body.width() * 0.21);
        let (state, color) = lan_state(l, d);
        let id = d.vid_pid.as_deref().unwrap_or("—");
        let chipset = d.chipset_hint.as_deref().unwrap_or(id);
        pair(
            ui,
            name,
            &d.name,
            chipset,
            if d.is_present {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
        );
        let cap = format!("{} {}", l.t("上限", "Max"), speed(d.max_capability_mbps));
        pair(ui, link, &state, &cap, color);
        let m = &d.mib_counters;
        let counts = if d.mib_available {
            format!("{} / {}", m.in_errors, m.out_errors)
        } else {
            "—".into()
        };
        pair(ui, errors, &counts, "In / Out Errors", TEXT_PRIMARY);
        let version = d.driver_version.as_deref().unwrap_or("—");
        let date = d.driver_date.as_deref().unwrap_or("—");
        pair(ui, driver, version, date, TEXT_PRIMARY);
        ui.interact(body, ui.id().with("lan"), Sense::hover())
            .on_hover_ui(|ui| {
                ui.set_max_width(490.);
                ui.label(&d.name);
                theme::mono(ui, &d.instance_id);
                theme::mono(
                    ui,
                    &format!("{id} · LUID {:#x} · {chipset}", d.interface_luid),
                );
                theme::mono(ui, &format!("{state} · {cap} · {:?}", d.oper_status));
                theme::mono(
                    ui,
                    &format!(
                        "{} · {version} · {date}",
                        d.driver_provider.as_deref().unwrap_or("—")
                    ),
                );
                if d.mib_available {
                    theme::mono(
                        ui,
                        &format!(
                            "In / Out Errors  {counts}  ·  Discards  {} / {}",
                            m.in_discards, m.out_discards
                        ),
                    );
                    theme::mono(ui, &format!("Rx {} B  ·  Tx {} B", m.rx_bytes, m.tx_bytes));
                }
                rule_tip(
                    ui,
                    if d.is_speed_degraded {
                        db.by_id("lan-speed-100-mbps")
                    } else {
                        problem_rule(db, d.cm_prob_code, &d.instance_id, "LAN")
                    },
                );
            });
        if diag_core::native_jump::valid_device_instance_id(&d.instance_id) {
            jump::device(&mut action(ui, buttons), l, &d.instance_id);
        }
    });
    for d in devices.iter().filter(|d| d.is_speed_degraded) {
        let tip = db.by_id("lan-speed-100-mbps").map_or_else(
            || {
                l.t(
                    "檢查網線、接頭和路由器端口。",
                    "Check the cable, connectors and router port.",
                )
            },
            |rule| l.t(&rule.check, "Check the cable, connectors and router port."),
        );
        theme::notice(
            ui,
            WARN,
            format!("{} · {} · {tip}", d.name, speed(d.link_speed_mbps)),
        );
    }
}

pub(super) fn devices(
    ui: &mut Ui,
    l: Lang,
    lan: &[Lan],
    wifi: &[Adapter],
    bluetooth: &[Adapter],
    usb: &[UsbAnomalyDevice],
) {
    let db = rules::index(ui);
    lan_rows(ui, l, lan, &db);
    adapter_rows(ui, l, "Wi-Fi", "Wi-Fi", wifi, &db);
    adapter_rows(
        ui,
        l,
        l.t("藍牙控制器", "Bluetooth controllers"),
        "Bluetooth",
        bluetooth,
        &db,
    );
    if !usb.is_empty() {
        section(
            ui,
            &format!("{}   ·   {}", l.t("USB 異常", "USB issues"), usb.len()),
        );
        rows(ui, usb.len(), 44., |ui, i, row| {
            let u = &usb[i];
            let (content, buttons) = split(row, row.width() - 92.);
            let (name, rest) = split(content, content.width() * 0.50);
            let (state, color) = status(l, u.is_present, u.cm_prob_code);
            let note = if u.suspected_bt_channel {
                l.t(
                    "疑似藍牙通道，需核對連接",
                    "Possible Bluetooth path, verify wiring",
                )
            } else {
                l.t("USB 裝置", "USB device")
            };
            let vid = identity(u.vid.as_deref(), u.pid.as_deref());
            pair(ui, name, &u.name, &vid, TEXT_PRIMARY);
            pair(ui, rest, &state, note, color);
            ui.interact(content, ui.id().with("usb"), Sense::hover())
                .on_hover_ui(|ui| {
                    ui.set_max_width(490.);
                    ui.label(&u.name);
                    theme::mono(ui, &u.instance_id);
                    theme::mono(ui, &format!("{state} · {vid}"));
                    ui.label(note);
                    if u.descriptor_failure {
                        ui.label(l.t("裝置描述元要求失敗", "Device descriptor request failed"));
                    }
                    rule_tip(ui, problem_rule(&db, u.cm_prob_code, &u.instance_id, "USB"));
                });
            if diag_core::native_jump::valid_device_instance_id(&u.instance_id) {
                jump::device(&mut action(ui, buttons), l, &u.instance_id);
            }
        });
    }
}

pub(super) fn events(ui: &mut Ui, l: Lang, records: &[Event]) {
    if records.is_empty() {
        theme::label(ui, l.t("沒有相符紀錄", "No matching records"));
        return;
    }
    let db = rules::index(ui);
    rows(ui, records.len(), 32., |ui, i, row| {
        let mut e = records[i].clone();
        diag_core::wireless::apply_event_rule(&mut e, &db);
        let (content, buttons) = split(row, row.width() - 108.);
        let (timestamp, evidence) = split(content, 182.);
        let (source, rest) = split(evidence, (content.width() * 0.27).clamp(114., 240.));
        let (id, summary) = split(rest, 55.);
        let provider = e
            .provider
            .strip_prefix("Microsoft-Windows-")
            .unwrap_or(&e.provider);
        let link = ui
            .interact(timestamp, ui.id().with("wireless-timeline"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(l.t(
                "在統一時間軸定位此事件。找不到原紀錄時，只顯示前後 30 秒內最接近的時間位置。",
                "Locate this record in the timeline. If absent, show only the nearest context within ±30 seconds.",
            ));
        let highlighted = link.hovered() || link.has_focus();
        let color = if highlighted {
            TEXT_PRIMARY
        } else {
            theme::TEXT_LINK
        };
        cell(ui, timestamp, &e.timestamp_local, color);
        if highlighted {
            ui.painter().hline(
                timestamp.left()..=timestamp.right() - 8.,
                timestamp.center().y + 9.,
                (1., color),
            );
        }
        if link.clicked() {
            super::timeline::request(ui.ctx(), e.clone());
        }
        cell(ui, source, provider, TEXT_PRIMARY);
        cell(
            ui,
            id,
            &e.event_id.to_string(),
            match e.level {
                1 | 2 => ERR,
                3 => WARN,
                _ => TEXT_PRIMARY,
            },
        );
        cell(ui, summary, &e.summary, TEXT_SECONDARY);
        ui.interact(evidence, ui.id().with("event"), Sense::hover())
            .on_hover_ui(|ui| {
                ui.set_max_width(490.);
                theme::mono(
                    ui,
                    &format!("{}  ·  {}  {}", e.timestamp_local, e.provider, e.event_id),
                );
                theme::mono(
                    ui,
                    &format!("{}  ·  {}", e.channel, e.timestamp_utc.to_rfc3339()),
                );
                if let Some(rule) = e.rule_id.as_deref().and_then(|id| db.by_id(id)) {
                    rule_tip(ui, Some(rule));
                } else {
                    ui.label(&e.summary);
                }
            });
        if !e.channel.is_empty() {
            jump::event(
                &mut action(ui, buttons),
                l,
                Some(&e.channel),
                e.event_record_id,
            );
        }
    });
}

fn power(ui: &mut Ui, l: Lang, r: &Report) {
    section(ui, l.t("電源與服務體檢", "Power and services"));
    ui.horizontal(|ui| {
        theme::mono(
            ui,
            &format!("bthserv  {} · {}", r.bthserv_status, r.bthserv_start_type),
        );
        jump::services(ui, l);
    });
    rows(ui, r.power_audit.len(), 30., |ui, i, row| {
        let p = &r.power_audit[i];
        let (key, rest) = split(row, row.width() * 0.25);
        let (value, note) = split(rest, row.width() * 0.30);
        let color = match p.risk_level {
            PowerRiskLevel::Ok => TEXT_PRIMARY,
            PowerRiskLevel::Unknown => TEXT_MUTED,
            PowerRiskLevel::Warning => WARN,
        };
        cell(ui, key, l.t(&p.label, &p.key), TEXT_SECONDARY);
        cell(ui, value, &p.current_value, color);
        cell(ui, note, &p.explanation, TEXT_SECONDARY);
        ui.interact(row, ui.id().with("power"), Sense::hover())
            .on_hover_ui(|ui| {
                ui.set_max_width(520.);
                ui.label(&p.label);
                ui.label(&p.current_value);
                ui.label(&p.explanation);
            });
    });
}

pub(super) fn show(ui: &mut Ui, l: Lang, r: &Report) {
    let q = &r.quadrant;
    let color = match q.quadrant_id {
        _ if !r.inventory_available => TEXT_MUTED,
        Quadrant::Healthy => TEXT_SECONDARY,
        Quadrant::BothDown
            if r.wifi_adapters
                .iter()
                .chain(&r.bluetooth_adapters)
                .any(|d| d.is_present) =>
        {
            ERR
        }
        _ => WARN,
    };
    let title = if r.inventory_available {
        l.t(
            &q.headline,
            match q.quadrant_id {
                Quadrant::WifiDownBtOk => "Wi-Fi unavailable · Bluetooth online",
                Quadrant::WifiOkBtDown => "Wi-Fi online · Bluetooth unavailable",
                Quadrant::BothDown => "Neither controller is available",
                Quadrant::BothPresentWithIssues => "Both controllers online · review evidence",
                Quadrant::Healthy => "Wi-Fi and Bluetooth controllers online",
            },
        )
    } else {
        l.t(
            "裝置盤點資料不足，暫無法判定控制器狀態",
            "Controller inventory unavailable",
        )
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new(title).color(color).strong());
        theme::label(ui, &r.collected_at_local);
    });
    if r.inventory_available {
        for cause in &q.likely_causes {
            theme::label(ui, cause);
        }
        for check in &q.next_checks {
            theme::label(ui, &format!("›  {check}"));
        }
    }
    for warning in &r.warnings {
        theme::notice(ui, WARN, warning);
    }
    devices(
        ui,
        l,
        &r.lan_adapters,
        &r.wifi_adapters,
        &r.bluetooth_adapters,
        &r.usb_anomalies,
    );
    power(ui, l, r);
    section(
        ui,
        &match l {
            Lang::Zh => format!(
                "近 {} 日事件   ·   {} 筆   ·   本機時間",
                r.days,
                r.recent_events.len()
            ),
            Lang::En => format!(
                "Events in {} days   ·   {} records   ·   Local time",
                r.days,
                r.recent_events.len()
            ),
        },
    );
    events(ui, l, &r.recent_events);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bluetooth_over_usb_uses_the_controller_rule_on_its_adapter_row() {
        let db = diag_model::builtin_known_errors_index();
        let id = r"USB\VID_8087&PID_0010\A";
        assert_eq!(
            problem_rule(db, 43, id, "Bluetooth").unwrap().id,
            "bluetooth-code-43"
        );
        assert_eq!(
            problem_rule(db, 43, id, "USB").unwrap().id,
            "win-pnp-code-43-usb"
        );
    }

    #[test]
    fn inactive_controller_and_disconnected_peer_are_not_the_same_state() {
        assert_eq!(status(Lang::Zh, true, 0).0, "在線");
        assert_eq!(status(Lang::Zh, true, 43), ("Code 43".into(), ERR));
        let hidden = status(Lang::Zh, false, 45);
        assert!(hidden.0.contains("幽靈") && hidden.0.contains("Code 45"));
        assert_eq!(hidden.1, TEXT_MUTED);
    }

    #[test]
    fn visible_events_only_and_native_button_preserves_record_identity() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let data = (0..1024)
            .map(|i| Event {
                timestamp_local: "2026-01-01 01:02:03.004".into(),
                event_record_id: Some(300 + i),
                channel: "System".into(),
                provider: "BTHUSB".into(),
                event_id: 17,
                summary: "stale cached description".into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let draw = |ui: &mut Ui| events(ui, Lang::En, &data);
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(712., 780.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, draw);
            },
        );
        let mut buttons = Vec::new();
        for shape in out.shapes {
            if let egui::Shape::Text(t) = shape.shape {
                assert!(!t.galley.text().contains("stale cached"));
                if t.galley.text() == "Event Viewer" {
                    buttons.push(t.pos + t.galley.size() * 0.5);
                }
            }
        }
        assert!(
            (3..=26).contains(&buttons.len()),
            "visible buttons {}",
            buttons.len()
        );
        crate::views::native::click(&ctx, buttons[2], draw);
        assert_eq!(
            jump::take(&ctx),
            Some(diag_model::NativeJumpTarget::event_record("System", 302))
        );
    }
}
