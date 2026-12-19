use super::*;
use diag_model::PlatformReport;

pub(super) fn show(
    ui: &mut Ui,
    l: Lang,
    report: Option<&PlatformReport>,
    focus: Option<Tag>,
    sensors: &crate::sensors::Panel,
) {
    let Some(p) = report else {
        empty(ui, l);
        return;
    };
    if let Some(readiness) = &p.valorant_readiness {
        crate::readiness::card(ui, l, readiness, false, sensors);
        theme::group_gap(ui);
    }
    ui.columns(2, |cols| {
        theme::section().show(&mut cols[0], |ui| {
            ui.set_width(ui.available_width());
            section(ui, "BIOS");
            if let Some(bios) = &p.bios {
                pair(ui, l.t("廠商", "Vendor"), &bios.vendor);
                pair(ui, l.t("版本", "Version"), &bios.version);
                pair(ui, l.t("日期", "Released"), &bios.release_date);
            } else {
                empty(ui, l);
            }
        });
        theme::section().show(&mut cols[1], |ui| {
            ui.set_width(ui.available_width());
            section(ui, l.t("主機板", "Baseboard"));
            if let Some(board) = &p.baseboard {
                pair(ui, l.t("廠商", "Vendor"), &board.manufacturer);
                pair(ui, l.t("型號", "Product"), &board.product);
                pair(ui, l.t("版本", "Revision"), &board.version);
            } else {
                empty(ui, l);
            }
        });
    });
    let m = &p.memory;
    theme::group_gap(ui);
    let r = theme::section()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                section(ui, l.t("記憶體插槽", "Memory slots"));
                if p.smbios_available != Some(false) {
                    theme::mono(
                        ui,
                        &format!(
                            "{} / {}    ·    {}",
                            m.populated_slots,
                            m.total_slots,
                            gib(m.total_capacity_bytes)
                        ),
                    );
                }
                for tag in &m.tags {
                    theme::badge(ui, &format!("{tag:?}"), AMBER);
                }
            });
            if m.dimms.is_empty() {
                empty(ui, l);
                return;
            }
            const WIDTHS: [f32; 6] = [20., 9., 10., 17., 22., 22.];
            line(
                ui,
                WIDTHS,
                [
                    Cell::new(l.t("插槽", "Slot")),
                    Cell::new(l.t("類型", "Type")),
                    Cell::number(l.t("容量", "Size")),
                    Cell::new(l.t("廠商", "Manufacturer")),
                    Cell::code(l.t("零件編號", "Part number")),
                    Cell::number(l.t("額定 / 設定  MT/s", "Rated / Configured  MT/s")),
                ],
                29.,
                Row::Header,
            );
            for d in &m.dimms {
                line(
                    ui,
                    WIDTHS,
                    [
                        Cell::code(&d.slot_locator),
                        Cell::new(if d.populated {
                            &d.memory_type
                        } else {
                            l.t("空置", "Empty")
                        }),
                        Cell::number(if d.populated {
                            gib(d.capacity_bytes)
                        } else {
                            NA.into()
                        }),
                        Cell::new(d.manufacturer.as_deref().unwrap_or(NA)),
                        Cell::code(d.part_number.as_deref().unwrap_or(NA)),
                        Cell::number(format!(
                            "{} / {}",
                            value(d.rated_speed_mts, ""),
                            value(d.configured_speed_mts, "")
                        )),
                    ],
                    25.,
                    Row::Data,
                );
            }
        })
        .response;
    target(ui, &r, focus.is_some_and(|t| m.tags.contains(&t)));
    theme::group_gap(ui);
    let f = &p.flags;
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        section(ui, l.t("平台功能", "Platform features"));
        ui.columns(2, |cols| {
            pair(
                &mut cols[0],
                "Resizable BAR",
                state_text(l, f.resizable_bar),
            );
            pair(
                &mut cols[0],
                "GPU Large BAR",
                f.gpu_large_bar_bytes.map_or_else(|| NA.into(), gib),
            );
            pair(
                &mut cols[0],
                l.t("快速啟動", "Fast startup"),
                state_text(l, f.fast_startup_enabled),
            );
            pair(&mut cols[1], "VBS", &f.vbs_status);
            pair(&mut cols[1], "HVCI", state_text(l, f.hvci_memory_integrity));
            pair(
                &mut cols[1],
                l.t("電源計劃", "Power plan"),
                f.active_power_plan_name.as_deref().unwrap_or(NA),
            );
        });
        if let Some(guid) = &f.active_power_plan_guid {
            pair(ui, "GUID", guid);
        }
    });

    theme::group_gap(ui);
    let r = theme::section()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                section(ui, l.t("裝置異常", "Device problems"));
                theme::mono(ui, &p.device_problems.len().to_string());
                if p.device_scan_complete == Some(false) {
                    theme::badge(ui, l.t("部分資料", "Partial data"), AMBER);
                }
                if !p.include_disabled {
                    theme::label(
                        ui,
                        l.t("已略過手動停用裝置", "Manually disabled devices excluded"),
                    );
                }
            });
            if p.device_problems.is_empty() {
                return;
            }
            const WIDTHS: [f32; 5] = [28., 15., 16., 8., 33.];
            native::row(
                ui,
                29.,
                |ui| {
                    line(
                        ui,
                        WIDTHS,
                        [
                            Cell::new(l.t("裝置", "Device")),
                            Cell::new(l.t("類別", "Class")),
                            Cell::code("VEN / DEV"),
                            Cell::number(l.t("代碼", "Code")),
                            Cell::code("CM_PROB_*"),
                        ],
                        29.,
                        Row::Header,
                    )
                },
                |ui| native::heading(ui, l),
            );
            ScrollArea::vertical()
                .id_salt("devices")
                .auto_shrink([false, true])
                .max_height(305.)
                .show_rows(ui, 29., p.device_problems.len(), |ui, range| {
                    for d in &p.device_problems[range] {
                        let hex =
                            |v: Option<u32>| v.map_or_else(|| NA.into(), |n| format!("{n:04X}"));
                        let label = if d.friendly_name.is_empty() {
                            &d.instance_id
                        } else {
                            &d.friendly_name
                        };
                        let r = native::row(
                            ui,
                            29.,
                            |ui| {
                                line(
                                    ui,
                                    WIDTHS,
                                    [
                                        Cell::new(label),
                                        Cell::new(&d.class_name),
                                        Cell::code(format!(
                                            "{} / {}",
                                            hex(d.vendor_id),
                                            hex(d.device_id)
                                        )),
                                        Cell::number(d.problem_code.to_string()).tint(AMBER),
                                        Cell::code(&d.problem_name),
                                    ],
                                    29.,
                                    Row::Link,
                                )
                            },
                            |ui| crate::jump::device(ui, l, &d.instance_id),
                        );
                        let code = format!("CM_PROB {}", d.problem_code);
                        if r.secondary_clicked() {
                            ui.ctx().copy_text(d.instance_id.clone());
                        }
                        crate::codes::explain(r, l, &code, None).on_hover_text(format!(
                            "{}  {}",
                            l.t("右鍵複製執行個體識別碼", "Right-click to copy instance ID"),
                            d.instance_id
                        ));
                    }
                });
        })
        .response;
    target(ui, &r, focus == Some(Tag::DeviceProblemCode));
    theme::group_gap(ui);
    let r = theme::section()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let churn = &p.usb_pnp_churn;
            ui.horizontal_wrapped(|ui| {
                section(
                    ui,
                    l.t(
                        "USB / PnP 斷線與重連",
                        "USB / PnP disconnects and reconnects",
                    ),
                );
                theme::mono(ui, &format!("{} h", churn.lookback_hours));
                theme::mono(
                    ui,
                    &value(
                        churn
                            .log_accessible
                            .then_some(churn.disconnect_reconnect_events),
                        "",
                    ),
                );
                if p.tags.contains(&Tag::UsbPnpChurn) {
                    theme::badge(ui, "UsbPnpChurn", AMBER);
                }
            });
            for d in &churn.top_devices {
                line(
                    ui,
                    [87., 13.],
                    [
                        Cell::code(&d.instance_id),
                        Cell::number(d.event_count.to_string()),
                    ],
                    25.,
                    Row::Data,
                );
            }
        })
        .response;
    target(ui, &r, focus == Some(Tag::UsbPnpChurn));
    warnings(ui, l, &p.permission_warnings);
    warnings(ui, l, &p.warnings);
}
