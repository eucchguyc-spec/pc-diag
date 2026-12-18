use super::*;
use egui::{Painter, ScrollArea};

const GUTTER: f32 = 10.;

pub(super) fn text(p: &Painter, rect: Rect, s: &str, size: f32, color: Color32, mono: bool) {
    if rect.width() <= 0. || s.is_empty() {
        return;
    }
    let font = if mono && s.is_ascii() {
        FontId::monospace(size)
    } else {
        FontId::proportional(size)
    };
    let mut job = egui::text::LayoutJob::simple_singleline(s.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let g = p.layout_job(job);
    p.galley(
        pos2(rect.left(), rect.center().y - g.size().y / 2.),
        g,
        color,
    );
}

fn pair(p: &Painter, r: Rect, primary: &str, secondary: &str, c: Color32, mono: bool) {
    let offset = if secondary.is_empty() {
        0.
    } else {
        r.height() * 0.21
    };
    let size = if mono { theme::DATA_SIZE } else { 13. };
    text(p, r.translate(vec2(0., -offset)), primary, size, c, mono);
    text(
        p,
        r.translate(vec2(0., offset)),
        secondary,
        theme::DATA_SIZE,
        MUTED,
        true,
    );
}

fn slot(row: Rect, from: f32, to: f32) -> Rect {
    Rect::from_min_max(
        pos2(row.left() + from + 8., row.top()),
        pos2(row.left() + to - 3., row.bottom()),
    )
}

fn properties(ui: &mut Ui, r: Rect, d: &Device, l: Lang) {
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(r)
            .id_salt(("props", &d.instance_id))
            .layout(Layout::left_to_right(Align::Center)),
    );
    actions.spacing_mut().button_padding.x = 5.;
    let valid = diag_core::native_jump::valid_device_instance_id(&d.instance_id);
    if valid {
        jump::device(&mut actions, l, &d.instance_id);
    } else if !d.instance_id.is_empty() {
        copy_id(&mut actions, d, l);
    }
}

pub(super) fn copy_id(ui: &mut Ui, d: &Device, l: Lang) {
    let note = l.t(
        "無法開啟原生內容，僅複製 ID",
        "Properties unavailable. Copy ID only.",
    );
    if ui
        .small_button(l.t("複製 ID", "Copy ID"))
        .on_hover_text(format!("{note}\n{}", d.instance_id))
        .clicked()
    {
        ui.ctx().copy_text(d.instance_id.clone());
    }
}

fn usb_state(d: &Device, l: Lang) -> String {
    let Some(u) = &d.usb_detail else {
        return format!("{:?}", d.subsystem);
    };
    if u.is_descriptor_failed {
        return l.t("描述元失敗", "Descriptor error").into();
    }
    if u.has_disconnect_storm {
        return format!("{} ×{}", l.t("閃斷", "Drops"), u.recent_disconnect_count);
    }
    if u.is_superspeed_capable_downgraded {
        return l.t("USB 降速", "Reduced speed").into();
    }
    if u.recent_disconnect_count > 0 {
        return format!(
            "{} ×{}",
            l.t("重設 / 斷連", "Reset / drop"),
            u.recent_disconnect_count
        );
    }
    if u.has_recent_error {
        return l.t("近期異常", "Recent error").into();
    }
    u.reported_speed.clone().unwrap_or_else(|| "USB".into())
}

fn signature(d: &Device, l: Lang) -> &'static str {
    match d.is_signed {
        Some(true) => l.t("套件已簽署", "Package signed"),
        Some(false) => l.t("未簽署", "Unsigned"),
        None => "",
    }
}

fn inventory(ui: &mut Ui, area: Rect, p: &mut Panel, r: &Report, l: Lang, reset: bool) {
    let w = area.width() - GUTTER;
    let header = Rect::from_min_size(area.min, vec2(area.width(), 27.));
    let compact = w < 915.;
    let columns = [
        0.,
        if compact { 91. } else { 108. },
        w * 0.369,
        w * 0.498,
        w * 0.633,
        w * 0.78,
        w - 92.,
        w,
    ];
    let box_for = |row, i: usize| slot(row, columns[i], columns[i + 1]);
    let paint = ui.painter_at(area);
    paint.hline(
        header.x_range(),
        header.bottom() - 0.5,
        (1., BORDER_HAIRLINE),
    );
    let headers = [
        l.t("狀態", "Status"),
        l.t("裝置名稱 / 硬體 ID", "Device / Hardware ID"),
        l.t("分類 / USB", "Class / USB"),
        l.t("驅動程式", "Driver"),
        l.t("版本 / 日期", "Version / Date"),
        l.t("提供者", "Provider"),
        l.t("操作", "Action"),
    ];
    for (i, label) in headers.into_iter().enumerate() {
        text(
            &paint,
            box_for(header, i),
            label,
            theme::SECTION_SIZE,
            MUTED,
            false,
        );
    }
    let mut body = area;
    body.min.y += header.height();
    if p.rows.is_empty() {
        paint.text(
            body.center(),
            Align2::CENTER_CENTER,
            l.t("沒有符合的裝置", "No matching devices"),
            FontId::proportional(14.),
            MUTED,
        );
        return;
    }
    let height = if compact { 44. } else { 48. };
    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let mut scroll = ScrollArea::vertical()
            .id_salt("devices.rows")
            .auto_shrink([false, false]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, height, p.rows.len(), |ui, visible| {
            for index in visible {
                let d = &r.devices[p.rows[index]];
                let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
                let hit = Rect::from_min_max(row.min, pos2(row.left() + columns[6], row.bottom()));
                let response = ui.interact(
                    hit,
                    ui.id().with(("device", &d.instance_id)),
                    if d.is_abnormal() && p.mode != View::Drivers {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let paint = ui.painter_at(row);
                let active = p.focus.as_deref() == Some(&d.instance_id);
                theme::row(ui, row, response.hovered() || response.has_focus(), active);
                let (status, tint) = status(d, l);
                let mut first = box_for(row, 0);
                paint.circle_filled(pos2(first.left() + 4., first.center().y), 3., tint);
                first.min.x += 14.;
                text(
                    &paint,
                    first,
                    &status,
                    theme::DATA_SIZE,
                    if tint == GREEN { MUTED } else { tint },
                    true,
                );
                let state = usb_state(d, l);
                pair(
                    &paint,
                    box_for(row, 1),
                    &d.friendly_name,
                    &d.instance_id,
                    TEXT,
                    false,
                );
                pair(&paint, box_for(row, 2), &d.class_name, &state, TEXT, false);
                let file = d
                    .driver_file()
                    .or(d.driver_service.as_deref())
                    .unwrap_or("—");
                pair(
                    &paint,
                    box_for(row, 3),
                    file,
                    d.driver_inf.as_deref().unwrap_or_default(),
                    TEXT,
                    true,
                );
                pair(
                    &paint,
                    box_for(row, 4),
                    d.driver_version.as_deref().unwrap_or("—"),
                    d.driver_date.as_deref().unwrap_or_default(),
                    TEXT,
                    true,
                );
                pair(
                    &paint,
                    box_for(row, 5),
                    d.driver_provider.as_deref().unwrap_or("—"),
                    signature(d, l),
                    TEXT,
                    false,
                );
                if response.clicked() && p.mode != View::Drivers && d.is_abnormal() {
                    p.focus = Some(d.instance_id.clone());
                    p.collapsed = false;
                }
                response.on_hover_ui(|ui| {
                    ui.set_max_width(510.);
                    ui.strong(&d.friendly_name);
                    ui.monospace(&d.instance_id);
                    if let Status::Problem { code_name, .. } = &d.status {
                        ui.monospace(code_name);
                    }
                    if let Some(u) = d.usb_detail.as_ref() {
                        ui.label(format!(
                            "{}   ·   {} {}",
                            u.reported_speed.as_deref().unwrap_or("USB"),
                            l.t("近期重設 / 斷連", "Resets / disconnects"),
                            u.recent_disconnect_count
                        ));
                    }
                    for value in [
                        &d.manufacturer,
                        &d.driver_binary_path,
                        &d.driver_inf,
                        &d.driver_version,
                        &d.driver_provider,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        ui.label(value);
                    }
                    if d.is_signed == Some(true) {
                        ui.label(l.t(
                            "套件簽章按 Windows 驅動排名判讀。",
                            "Package signature inferred from Windows driver rank.",
                        ));
                    }
                });
                properties(ui, box_for(row, 6), d, l);
            }
        });
    });
}

fn umdf_tooltip(ui: &mut Ui, l: Lang, b: &UmdfBootEvidence) {
    let current = match &b.current_status {
        Some(Status::Healthy) => l.t("已啟動", "Started").to_owned(),
        Some(Status::Problem { problem_code, .. }) => format!("Code {problem_code}"),
        Some(Status::Disabled) => l.t("已停用", "Disabled").to_owned(),
        Some(Status::NotStarted) => l.t("未啟動", "Not started").to_owned(),
        Some(Status::Unknown) | None => l.t("未知", "Unknown").to_owned(),
    };
    ui.separator();
    ui.label(format!(
        "{} · {current}",
        l.t("採集時裝置狀態", "Device at capture")
    ));
    ui.label(l.t(
        "開機時 UMDF 未能連接服務控制管理員，Windows 會重試。單憑這組事件無法確認該次重試結果。",
        "UMDF could not reach the Service Control Manager during startup. Windows will retry. These events do not establish the outcome of that retry.",
    ));
    ui.monospace(format!(
        "Kernel-General 12  #{}  →  219  +{} ms",
        b.boot_record_id, b.after_boot_ms
    ));
    ui.monospace(format!(
        "UMDF 10118  #{}  →  219  +{:.3} ms",
        b.retry_record_id,
        b.after_retry_us as f64 / 1000.
    ));
    ui.monospace(format!(
        "10118 / 219    PID {}    TID {}",
        b.process_id, b.thread_id
    ));
}

fn timeline(ui: &mut Ui, area: Rect, p: &Panel, r: &Report, l: Lang, reset: bool) {
    let paint = ui.painter_at(area);
    let mut body = area;
    body.min.y += 27.;
    let head = Rect::from_min_max(area.min, pos2(area.right(), body.top()));
    paint.hline(head.x_range(), head.bottom() - 0.5, (1., BORDER_HAIRLINE));
    let w = area.width() - GUTTER;
    text(
        &paint,
        slot(head, 2., w - 130.),
        &format!(
            "{}  ·  {}",
            l.t("USB / PnP 近期事件", "USB / PnP events"),
            p.events.len()
        ),
        13.,
        MUTED,
        false,
    );
    text(
        &paint,
        slot(head, w - 108., w),
        &format!("{} · {}", l.t("7 天", "7 days"), crate::clock::zone(ui, l)),
        theme::DATA_SIZE,
        MUTED,
        false,
    );
    if p.events.is_empty() {
        paint.text(
            body.center(),
            Align2::CENTER_CENTER,
            l.t("沒有符合的事件", "No matching events"),
            FontId::proportional(13.),
            MUTED,
        );
        return;
    }
    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let mut scroll = ScrollArea::vertical()
            .id_salt("devices.usb.events")
            .auto_shrink([false, false]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        let height = body.height().clamp(40., 48.);
        scroll.show_rows(ui, height, p.events.len(), |ui, visible| {
            for index in visible {
                let event = &r.recent_usb_events[p.events[index]];
                let (_, row) = ui.allocate_space(vec2(ui.available_width(), height));
                let paint = ui.painter_at(row);
                theme::row(ui, row, ui.rect_contains_pointer(row), false);
                let timing = umdf_context(event);
                let color =
                    if event.kind == "UsbDisconnectStorm" || event.kind == "UsbDescriptorFailed" {
                        RED
                    } else if likely_boot_timing(event) {
                        MUTED
                    } else {
                        AMBER
                    };
                let time = crate::clock::get(ui).plain(event.timestamp_utc, "%m-%d %H:%M:%S");
                let code = if event.channel == "Live" {
                    l.t("即時", "Live").to_owned()
                } else {
                    format!("ID {}", event.event_id)
                };
                paint.circle_filled(pos2(row.left() + 8., row.center().y), 3., color);
                text(
                    &paint,
                    slot(row, 10., 135.),
                    &time,
                    theme::DATA_SIZE,
                    MUTED,
                    true,
                );
                text(
                    &paint,
                    slot(row, 135., 196.),
                    &code,
                    theme::DATA_SIZE,
                    TEXT,
                    true,
                );
                let end = (w * 0.41).max(377.);
                let label = event_title(event, l);
                let title = if event.occurrences > 1 {
                    format!("{label} ×{}", event.occurrences)
                } else {
                    label.to_owned()
                };
                let record =
                    event_record(event).map_or_else(String::new, |(ch, n)| format!("#{n} · {ch}"));
                pair(&paint, slot(row, 196., end), &title, &record, TEXT, false);
                let id = event.device_instance_id.as_deref().unwrap_or_default();
                let name = event
                    .device_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(id));
                let action_left = w - if timing.is_some() { 226. } else { 125. };
                let field = slot(row, end, action_left);
                if let Some(name) = name {
                    pair(&paint, field, name, id, TEXT, false);
                } else {
                    text(
                        &paint,
                        field,
                        if id.is_empty() { "—" } else { id },
                        theme::DATA_SIZE,
                        TEXT,
                        true,
                    );
                }
                ui.interact(
                    slot(row, 0., action_left),
                    ui.id().with(("usb.evidence", index)),
                    Sense::hover(),
                )
                .on_hover_ui(|ui| {
                    ui.set_max_width(520.);
                    ui.monospace(format!("{}  ·  {code}  ·  {}", event.channel, event.kind));
                    if let Some((_, n)) = event_record(event) {
                        ui.monospace(format!("EventRecordID  {n}"));
                    }
                    ui.monospace(event.timestamp_utc.to_rfc3339());
                    if let Some(name) = &event.device_name {
                        ui.label(name);
                    }
                    ui.monospace(id);
                    if let Some(b) = timing {
                        umdf_tooltip(ui, l, b);
                    }
                    if !event.summary.is_empty() {
                        ui.label(&event.summary);
                    }
                });
                if let Some((channel, record)) = event_record(event) {
                    let mut action = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(("usb.open", index))
                            .max_rect(slot(row, action_left, w))
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    if let Some(b) = timing {
                        jump::record_button(
                            &mut action,
                            l,
                            channel,
                            b.retry_record_id,
                            "UMDF 10118",
                        );
                    }
                    jump::event(&mut action, l, Some(channel), Some(record));
                }
            }
        });
    });
}

pub(super) fn show(ui: &mut Ui, p: &mut Panel, r: &Report, l: Lang) {
    let area = ui.available_rect_before_wrap();
    let reset = std::mem::take(&mut p.top);
    let mut list = area;
    if p.mode == View::Usb {
        let h = (area.height() * 0.36).clamp(67., 210.);
        let mut bottom = area;
        bottom.min.y = area.bottom() - h;
        list.max.y = bottom.top() - if area.height() < 240. { 8. } else { 20. };
        timeline(ui, bottom, p, r, l, reset);
    }
    inventory(ui, list, p, r, l, reset);
}
