use super::*;

const CONFIG: &str = "Microsoft-Windows-Kernel-PnP/Configuration";

fn hints(d: &Device, l: Lang) -> (String, String, String) {
    let u = d.usb_detail.as_ref();
    if !d.is_problem()
        && let Some(u) = u
    {
        if u.has_disconnect_storm {
            return (
                l.t("短時間內反覆斷連或重設", "Repeated disconnects or resets")
                    .into(),
                l.t(
                    "線材接觸、集線器供電或連接埠不穩",
                    "Cable, hub power or port instability",
                )
                .into(),
                l.t(
                    "移除 Hub 後直連後方 USB 埠，核對事件時間及裝置 ID。",
                    "Test on a rear port without a hub. Match timestamps and IDs.",
                )
                .into(),
            );
        }
        if u.is_superspeed_capable_downgraded {
            return (
                l.t(
                    "目前速度低於裝置支援的 SuperSpeed",
                    "Connected below SuperSpeed capability",
                )
                .into(),
                l.t(
                    "USB 2.0 連接埠、線材或集線器限制",
                    "USB 2.0 port, cable or hub limits",
                )
                .into(),
                l.t(
                    "核對兩端連接埠與線材規格，直連 SuperSpeed 埠複測。",
                    "Check cable and connector ratings. Retest on a SuperSpeed port.",
                )
                .into(),
            );
        }
        if u.has_recent_error && !u.is_descriptor_failed {
            return (
                l.t(
                    "此裝置有近期 USB / PnP 異常記錄",
                    "Recent USB / PnP evidence for this device",
                )
                .into(),
                l.t(
                    "事件可能源自重新插拔或驅動初始化",
                    "Reconnection or driver initialization",
                )
                .into(),
                l.t(
                    "對照事件識別碼、驅動版本與最近連接時間。",
                    "Check event ID, driver version and connection time.",
                )
                .into(),
            );
        }
    }
    let (cause, check) = match d.problem_code() {
        Some(43) if d.is_usb() => (
            "Cable or power issue, device controller or xHCI port fault",
            "Remove the hub. Test directly with a known-good cable on a rear USB port.",
        ),
        Some(43) => (
            "Reported hardware or driver failure",
            "Check the device event log, connections and power supply.",
        ),
        Some(28) => (
            "Missing chipset, Serial IO, MEI or peripheral package",
            "Match VID/PID or VEN/DEV to the manufacturer’s driver.",
        ),
        Some(10) => (
            "Driver incompatibility, power state or device failure",
            "Review recent driver changes and device start events.",
        ),
        Some(31) => (
            "Required driver dependency or service failed",
            "Check driver INF, dependencies and Kernel-PnP events.",
        ),
        Some(39) => (
            "Damaged binary or an invalid UpperFilters / LowerFilters entry",
            "Review driver files and filter services.",
        ),
        Some(52) => (
            "Driver signature verification failed",
            "Check Code Integrity events and signed package details.",
        ),
        _ => (
            "Device or driver initialization",
            "Inspect the device status and related events.",
        ),
    };
    let spec = d.spec_note.clone().unwrap_or_else(|| {
        l.t(
            "核對裝置狀態與相關事件",
            "Review device status and related events",
        )
        .into()
    });
    let causes = if l == Lang::Zh && !d.causes.is_empty() {
        d.causes.join("  ·  ")
    } else {
        cause.into()
    };
    let location = if l == Lang::Zh {
        d.check_location.as_deref().unwrap_or(check)
    } else {
        check
    };
    (spec, causes, location.into())
}

fn related_button(ui: &mut Ui, report: &Report, d: &Device, l: Lang) {
    let target = report
        .recent_usb_events
        .iter()
        .filter(|e| related(e, d))
        .find_map(event_record);
    if let Some((channel, id)) = target {
        jump::record_button(ui, l, channel, id, l.t("查看相關事件", "Related event"));
    } else if ui
        .add(
            Button::new(
                RichText::new(l.t("PnP 記錄", "PnP log"))
                    .size(12.5)
                    .color(BLUE),
            )
            .small()
            .min_size(vec2(0., 24.)),
        )
        .on_hover_text(CONFIG)
        .clicked()
    {
        jump::request(
            ui.ctx(),
            Target::EventChannel {
                channel: CONFIG.into(),
            },
        );
    }
}

pub(super) fn show(ui: &mut Ui, p: &mut Panel, r: &Report, l: Lang) {
    let i = p.selected(r);
    let n = p.issues.len();
    let d = &r.devices[p.issues[i]];
    let (badge, color) = status(d, l);
    let compact = ui.available_height() < 348.;
    let height = if p.collapsed {
        37.
    } else if compact {
        109.
    } else {
        130.
    };
    let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let paint = ui.painter_at(bounds);
    paint.rect_filled(bounds, 7., CARD);
    paint.rect_stroke(
        bounds,
        7.,
        (1., color.gamma_multiply(0.42)),
        StrokeKind::Inside,
    );
    paint.rect_filled(
        Rect::from_min_size(bounds.min + vec2(1., 6.), vec2(3., bounds.height() - 12.)),
        2.,
        color,
    );
    let top = Rect::from_min_size(bounds.min + vec2(13., 4.), vec2(bounds.width() - 24., 29.));
    let left;
    let mut right = top.right();
    // The card already reserved its entire height. A nested scope which
    // advances the parent cursor would move it back up to the title row.
    let mut actions = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(top)
            .layout(Layout::left_to_right(Align::Center))
            .id_salt(("issue", &d.instance_id)),
    );
    {
        let ui = &mut actions;
        ui.spacing_mut().item_spacing.x = 6.;
        if ui
            .small_button(if p.collapsed { "+" } else { "−" })
            .on_hover_text(l.t("展開 / 摺疊指引", "Expand / collapse guidance"))
            .clicked()
        {
            p.collapsed = !p.collapsed;
        }
        theme::badge(ui, &badge, color).on_hover_text(&d.instance_id);
        left = ui.cursor().left();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            related_button(ui, r, d, l);
            let valid = diag_core::native_jump::valid_device_instance_id(&d.instance_id);
            if !valid && !d.instance_id.is_empty() {
                table::copy_id(ui, d, l);
            } else if ui
                .add_enabled(
                    valid,
                    Button::new(
                        RichText::new(l.t("開啟 Windows 裝置內容", "Windows properties"))
                            .color(BLUE)
                            .size(12.5),
                    )
                    .small()
                    .min_size(vec2(0., 24.)),
                )
                .on_disabled_hover_text(l.t("不支援此裝置 ID", "Unsupported instance ID"))
                .on_hover_text(&d.instance_id)
                .clicked()
            {
                jump::request(
                    ui.ctx(),
                    Target::DeviceProperties {
                        instance_id: d.instance_id.clone(),
                    },
                );
            }
            if n > 1 {
                ui.separator();
                if ui
                    .small_button(">")
                    .on_hover_text(l.t("下一項", "Next issue"))
                    .clicked()
                {
                    p.focus = Some(r.devices[p.issues[(i + 1) % n]].instance_id.clone());
                }
                theme::mono(ui, &format!("{} / {n}", i + 1));
                if ui
                    .small_button("<")
                    .on_hover_text(l.t("上一項", "Previous issue"))
                    .clicked()
                {
                    p.focus = Some(r.devices[p.issues[(i + n - 1) % n]].instance_id.clone());
                }
            }
            right = ui.cursor().right();
        });
    }
    let name = Rect::from_min_max(pos2(left, top.top()), pos2(right - 6., top.bottom()));
    table::text(&paint, name, &d.friendly_name, 15., TEXT, false);
    ui.interact(name, ui.id().with("issue.name"), Sense::hover())
        .on_hover_text(&d.friendly_name);
    if p.collapsed || height < 40. {
        return;
    }
    let db = crate::rules::index(ui);
    let spec = if let Some(rule) =
        diag_core::device_rule(&db, d).filter(|r| crate::codes::use_rule(r, l))
    {
        (
            rule.spec.clone(),
            rule.causes.join("  ·  "),
            rule.check.clone(),
        )
    } else {
        hints(d, l)
    };
    let id = format!(
        "{}    ·    {}    ·    {}",
        d.instance_id,
        d.driver_file().or(d.driver_inf.as_deref()).unwrap_or("—"),
        d.driver_version.as_deref().unwrap_or("—")
    );
    let dy = (height - 37.) * 0.25;
    let details = Rect::from_min_size(pos2(top.left(), top.bottom() + 1.), vec2(top.width(), dy));
    let line = |row: Rect, txt: &str, color: Color32, mono: bool, idx| {
        table::text(
            &paint,
            row,
            txt,
            if compact { 12. } else { 13. },
            color,
            mono,
        );
        ui.interact(row, ui.id().with(("issue.line", idx)), Sense::hover())
            .on_hover_text(txt);
    };
    line(details, &id, MUTED, true, 0);
    for (i, (label, body)) in [("Spec", spec.0), ("Causes", spec.1), ("Check", spec.2)]
        .into_iter()
        .enumerate()
    {
        let mut row = details.translate(vec2(0., dy * (i + 1) as f32));
        table::text(
            &paint,
            row,
            label,
            12.5,
            if i == 2 { BLUE } else { MUTED },
            true,
        );
        row.min.x += 66.;
        line(row, &body, if i == 2 { BLUE } else { TEXT }, false, i + 1);
    }
}
