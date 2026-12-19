use super::*;
use diag_model::{DisplayOutputReport, GpuAdapterReport, GpuEventBinding, PcieLinkInfo};

const WIDTHS: [f32; 7] = [19., 13., 16., 20., 10., 13., 9.];

fn link(p: Option<&PcieLinkInfo>) -> String {
    p.map_or_else(
        || NA.into(),
        |p| {
            format!(
                "Gen{} ×{} / Gen{} ×{}",
                value(p.current_gen, ""),
                value(p.current_width, ""),
                value(p.max_gen, ""),
                value(p.max_width, "")
            )
        },
    )
}

fn watts(v: Option<f64>) -> String {
    v.map_or_else(|| NA.into(), |n| format!("{n:.1} W"))
}

fn hz(v: Option<f64>) -> String {
    v.filter(|n| n.is_finite() && *n > 0.)
        .map_or_else(|| NA.into(), |n| format!("{n:.2}"))
}

fn yes_no(l: Lang, flag: Option<bool>) -> &'static str {
    match flag {
        Some(true) => l.t("是", "Yes"),
        Some(false) => l.t("否", "No"),
        None => NA,
    }
}

fn vrr_pair(l: Lang, d: &DisplayOutputReport) -> String {
    if d.vrr.source.as_deref() == Some("Conflict") {
        return l.t("資料矛盾", "Conflict").into();
    }
    format!(
        "{} / {}",
        yes_no(l, d.vrr_supported),
        yes_no(l, d.vrr.currently_capable)
    )
}

fn vrr_details(ui: &mut Ui, l: Lang, d: &DisplayOutputReport) {
    pair(
        ui,
        l.t("VRR 螢幕支援", "VRR support"),
        capability(l, d.vrr_supported),
    );
    let available = match d.vrr.currently_capable {
        Some(true) => l.t("可用", "Available"),
        Some(false) => l.t("不可用", "Unavailable"),
        None => NA,
    };
    pair(
        ui,
        l.t("目前模式可用性", "Available in this mode"),
        available,
    );
    pair(
        ui,
        l.t("VRR 判定來源", "VRR source"),
        d.vrr.source.as_deref().unwrap_or(NA),
    );
    pair(
        ui,
        l.t("EDID 聲明 VRR", "EDID declares VRR"),
        yes_no(l, d.vrr.edid),
    );
    for (label, status, flags) in [
        (
            "NVAPI MonitorCaps",
            d.vrr.capabilities_status,
            d.vrr.capabilities_flags.map(u32::from),
        ),
        ("NVAPI VRR", d.vrr.state_status, d.vrr.state_flags),
    ] {
        if status.is_some() || flags.is_some() {
            pair(
                ui,
                label,
                format!(
                    "status {}  ·  flags {}",
                    value(status, ""),
                    flags.map_or_else(|| NA.to_owned(), |n| format!("0x{n:X}"))
                ),
            );
        }
    }
    theme::label(
        ui,
        l.t(
            "模式可用性不代表遊戲正在使用 VRR。— 表示未能確認。",
            "Mode availability cannot confirm in-game VRR use. — means unknown.",
        ),
    );
}

fn capability(l: Lang, flag: Option<bool>) -> &'static str {
    match flag {
        Some(true) => l.t("支援", "Yes"),
        Some(false) => l.t("不支援", "No"),
        None => NA,
    }
}

fn kind(l: Lang, discrete: bool) -> &'static str {
    if discrete {
        l.t("獨顯", "Discrete")
    } else {
        l.t("內顯", "Integrated")
    }
}

pub(super) fn show(ui: &mut Ui, l: Lang, snapshot: &SystemSnapshot, mut focus: Option<Tag>) {
    let Some(g) = &snapshot.gpu else {
        empty(ui, l);
        return;
    };
    if g.adapters.is_empty() {
        empty(ui, l);
    }
    for a in &g.adapters {
        ui.push_id(("adapter", a.adapter_index), |ui| {
            let b = snapshot
                .correlations
                .as_ref()
                .and_then(|c| c.gpus.iter().find(|b| b.adapter_index == a.adapter_index));
            let response = theme::section()
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    adapter(ui, l, a, b);
                })
                .response;
            if focus.is_some_and(|t| a.tags.contains(&t)) {
                target(ui, &response, true);
                focus = None;
            }
        });
    }
    theme::group_gap(ui);
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            section(ui, l.t("螢幕連接", "Display connections"));
            if g.displays_complete == Some(false) {
                let count = if g.displays.is_empty() {
                    NA.to_owned()
                } else {
                    g.displays.len().to_string()
                };
                theme::badge(
                    ui,
                    &format!("{count} · {}", l.t("資料不完整", "Partial data")),
                    AMBER,
                );
            } else {
                theme::mono(ui, &g.displays.len().to_string());
            }
            ui.separator();
            theme::label(ui, l.t("登錄檔停用 MPO", "MPO disabled by registry"));
            theme::mono(ui, yes_no(l, g.mpo_registry_disabled));
            if !g.displays.is_empty() {
                ui.separator();
                theme::label(
                    ui,
                    l.t(
                        "VRR · 支援 / 目前模式可用",
                        "VRR · Support / Available in mode",
                    ),
                );
            }
        });
        if g.displays.is_empty() {
            empty(ui, l);
            return;
        }
        let mut sources = std::collections::BTreeSet::new();
        if g.displays
            .iter()
            .any(|d| !d.display_name.is_empty() && !sources.insert(d.display_name.as_str()))
        {
            theme::label(
                ui,
                l.t(
                    "複製模式共用顯示來源，無法分別確認各螢幕的最高更新率。",
                    "Cloned displays share a source. Individual maximum refresh rates are unknown.",
                ),
            );
        }
        line(
            ui,
            WIDTHS,
            [
                Cell::new(l.t("螢幕", "Display")),
                Cell::new(l.t("顯示卡", "Adapter")),
                Cell::number(l.t("解像度", "Resolution")),
                Cell::number(l.t("目前 / 最高 Hz", "Current / Max Hz")),
                Cell::new("HDR"),
                Cell::new("VRR"),
                Cell::new("MPO"),
            ],
            26.,
            Row::Header,
        );
        for (i, d) in g.displays.iter().enumerate() {
            let selected = focus.is_some_and(|t| d.tags.contains(&t));
            ui.push_id(
                ("display", i, &d.monitor_device_path, &d.display_name),
                |ui| {
                    display(ui, l, d, WIDTHS, selected);
                },
            );
            if selected {
                focus = None;
            }
        }
    });
    warnings(ui, l, &g.warnings);
}

fn adapter(ui: &mut Ui, l: Lang, a: &GpuAdapterReport, b: Option<&GpuEventBinding>) {
    ui.horizontal_wrapped(|ui| {
        theme::icon(ui, Page::Gpu, BLUE);
        section(ui, &a.name);
        theme::badge(ui, kind(l, a.is_discrete), BLUE);
        theme::mono(
            ui,
            &format!(
                "GPU {}   ·   {:04X}:{:04X}",
                a.adapter_index, a.vendor_id, a.device_id
            ),
        );
    });
    tags(ui, l, &a.tags);
    let t = a.telemetry.as_ref();
    ui.columns(2, |cols| {
        let left = &mut cols[0];
        pair(
            left,
            l.t("驅動程式", "Driver"),
            a.driver_version.as_deref().unwrap_or(NA),
        );
        pair(
            left,
            l.t("驅動日期", "Driver date"),
            a.driver_date.as_deref().unwrap_or(NA),
        );
        pair(left, "WDDM", a.wddm_version.as_deref().unwrap_or(NA));
        pair(
            left,
            l.t("PCIe 目前 / 最高", "PCIe now / max"),
            link(a.pcie_link.as_ref()),
        );
        pair(
            left,
            l.t("專用 / 共用顯存", "Dedicated / shared"),
            format!(
                "{} / {}",
                gib(a.vram_dedicated_bytes),
                gib(a.vram_shared_bytes)
            ),
        );
        let right = &mut cols[1];
        let exact = t
            .and_then(|t| t.hotspot_probe.as_ref())
            .and_then(|probe| probe.paired_celsius());
        let core = exact
            .map(|(c, _)| c)
            .or_else(|| t?.core_temp_c.map(f64::from));
        let hot = exact
            .map(|(_, h)| h)
            .or_else(|| t?.hotspot_temp_c.map(f64::from));
        let delta = exact
            .map(|(c, h)| h - c)
            .or_else(|| t?.thermal_delta_c.map(f64::from));
        let temp = |v: Option<f64>| v.map_or_else(|| NA.into(), |n| format!("{n:.1} °C"));
        pair(right, l.t("核心溫度", "Core temperature"), temp(core));
        pair(right, l.t("熱點溫度", "Hotspot"), temp(hot));
        pair(right, l.t("溫差 ΔT", "Delta T"), temp(delta));
        pair(
            right,
            l.t("風扇", "Fan"),
            format!(
                "{} / {}",
                value(t.and_then(|t| t.fan_rpm), " RPM"),
                value(t.and_then(|t| t.fan_percent), " %")
            ),
        );
        pair(
            right,
            l.t("功耗 / 上限", "Power / limit"),
            format!(
                "{} / {}",
                watts(t.and_then(|t| t.power_watts)),
                watts(t.and_then(|t| t.power_limit_watts))
            ),
        );
    });
    ui.separator();
    let memory = |v: Option<u64>| {
        v.map_or_else(
            || NA.into(),
            |n| format!("{:.1} MiB", n as f64 / 1_048_576.),
        )
    };
    let ratio = a.vram_usage_ratio.filter(|v| v.is_finite() && *v >= 0.);
    line(
        ui,
        [50., 50.],
        [
            Cell::new(l.t(
                "DXGI 本程序顯存  ·  用量 / 預算",
                "DXGI process VRAM  ·  Usage / budget",
            ))
            .tint(MUTED),
            Cell::number(format!(
                "{} / {}   ·   {}",
                memory(a.vram_current_usage_bytes),
                memory(a.vram_budget_bytes),
                ratio.map_or_else(|| NA.into(), |v| format!("{:.1}%", v * 100.))
            )),
        ],
        24.,
        Row::Data,
    );
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.), Sense::hover());
    ui.painter().rect_filled(r, 0, BORDER);
    if let Some(v) = ratio {
        ui.painter().rect_filled(
            Rect::from_min_size(r.min, vec2(r.width() * v.min(1.) as f32, r.height())),
            0,
            theme::DATA_SERIES,
        );
    }
    let raw = t
        .and_then(|t| t.throttle_reasons_raw)
        .map_or_else(|| NA.into(), |n| format!("0x{n:X}"));
    let flags = t
        .map(|t| t.throttle_reasons_flags.join("   ·   "))
        .unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, l.t("降頻旗標", "Throttle flags"));
        if let Some(v) = t.and_then(|v| v.throttle_reasons_raw) {
            let fields = crate::codes::Fields::from([("mask".into(), v.to_string())]);
            let badge = theme::badge(ui, &raw, BLUE);
            crate::codes::explain(badge, l, "NVML ThrottleReasons", Some(&fields));
        } else {
            theme::mono(ui, NA);
        }
        theme::mono(ui, &flags);
    });
    if let Some(b) = b {
        ui.horizontal_wrapped(|ui| {
            for (name, value) in [
                ("LKE 141/117/193", b.tdr_141_117_193),
                ("Display 4101", b.display_4101),
                ("WHEA 17", b.whea_17_matched),
                (l.t("驅動錯誤", "Driver errors"), b.driver_errors),
            ] {
                match name {
                    "Display 4101" | "WHEA 17" => {
                        crate::codes::code_badge(ui, l, name, None);
                    }
                    "LKE 141/117/193" => {
                        for code in ["LKE 141", "LKE 117", "LKE 193"] {
                            crate::codes::code_badge(ui, l, code, None);
                        }
                    }
                    _ => {
                        theme::label(ui, name);
                    }
                }
                theme::mono(ui, &value.to_string());
                ui.add_space(9.);
            }
        });
        native::linked(ui, l, &b.event_locations, &b.wer_paths);
    }
    ui.collapsing(
        l.t("顯卡識別與感測器", "Adapter identity and sensors"),
        |ui| {
            pair(ui, "LUID", &a.luid);
            pair(ui, "PCI", a.instance_id.as_deref().unwrap_or(NA));
            pair(
                ui,
                "Hotspot",
                t.and_then(|v| v.hotspot_source.as_deref()).unwrap_or(NA),
            );
            if let Some(probe) = t.and_then(|v| v.hotspot_probe.as_ref()) {
                pair(ui, "NVAPI", probe.nvapi_result.as_deref().unwrap_or(NA));
            }
        },
    );
}

fn display(ui: &mut Ui, l: Lang, d: &DisplayOutputReport, widths: [f32; 7], targeted: bool) {
    let id = ui.make_persistent_id("details");
    let mut open = targeted || ui.data(|m| m.get_temp::<bool>(id)).unwrap_or_default();
    let name = d
        .monitor_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!d.display_name.trim().is_empty()).then_some(d.display_name.as_str()))
        .unwrap_or(NA);
    let label = if d.is_primary {
        l.t("主", "Main")
    } else {
        l.t("副", "Aux")
    };
    let hz_pair = format!(
        "{} / {}",
        hz(Some(d.current_refresh_hz)),
        hz(d.max_refresh_hz_at_current_res)
    );
    let hdr = if d.hdr_supported == Some(false) {
        capability(l, Some(false))
    } else {
        state_text(l, d.hdr_enabled)
    };
    let r = line(
        ui,
        widths,
        [
            Cell::new(format!("{label}   {name}")).tint(if d.is_primary { BLUE } else { TEXT }),
            Cell::new(if d.adapter_name.trim().is_empty() {
                NA
            } else {
                kind(l, d.adapter_is_discrete)
            }),
            Cell::number(if d.width == 0 || d.height == 0 {
                NA.into()
            } else {
                format!("{} × {}", d.width, d.height)
            }),
            Cell::number(hz_pair),
            Cell::new(hdr),
            Cell::new(vrr_pair(l, d)).tint(if d.vrr.source.as_deref() == Some("Conflict") {
                AMBER
            } else {
                TEXT
            }),
            Cell::new(capability(l, d.mpo_supported)),
        ],
        26.,
        if open { Row::Selected } else { Row::Link },
    );
    if r.clicked() {
        open = !open;
    }
    if r.clicked() || targeted {
        ui.data_mut(|m| m.insert_temp(id, open));
    }
    if targeted {
        r.scroll_to_me(Some(Align::Center));
    }
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, &d.adapter_name);
        for tag in &d.tags {
            theme::badge(ui, &format!("{tag:?}"), AMBER);
        }
    });
    if open {
        pair(ui, "Display", format!("{}   ·   {}", d.display_name, name));
        pair(ui, "LUID", &d.adapter_luid);
        pair(
            ui,
            l.t("HDR 支援 / 啟用", "HDR support / enabled"),
            format!(
                "{} / {}",
                capability(l, d.hdr_supported),
                state_text(l, d.hdr_enabled)
            ),
        );
        vrr_details(ui, l, d);
        if let Some(path) = &d.monitor_device_path {
            theme::mono(ui, path);
            copy(ui, l, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_but_unavailable_mode_is_readable_in_both_languages() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut panel = DisplayOutputReport {
            vrr_supported: Some(true),
            monitor_name: Some("Panel".into()),
            ..Default::default()
        };
        panel.vrr.currently_capable = Some(false);
        panel.vrr.source = Some("NvapiMonitorCaps".into());
        for l in [Lang::En, Lang::Zh] {
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(735., 475.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        display(ui, l, &panel, WIDTHS, true);
                    });
                },
            );
            for value in [
                l.t("是 / 否", "Yes / No"),
                l.t("不可用", "Unavailable"),
                "NvapiMonitorCaps",
            ] {
                assert!(
                    out.shapes
                        .iter()
                        .any(|s| matches!(&s.shape,egui::Shape::Text(t)
                    if t.galley.text()==value && !t.galley.elided)),
                    "{value}"
                );
            }
        }
    }

    #[test]
    fn vrr_separates_hardware_from_current_mode_and_unknown_evidence() {
        let mut display = DisplayOutputReport {
            vrr_supported: Some(true),
            ..Default::default()
        };
        assert_eq!(vrr_pair(Lang::En, &display), "Yes / —");
        display.vrr.currently_capable = Some(false);
        assert_eq!(vrr_pair(Lang::Zh, &display), "是 / 否");
        assert_eq!(vrr_pair(Lang::En, &display), "Yes / No");
        display.vrr_supported = None;
        display.vrr.source = Some("Conflict".into());
        assert_eq!(vrr_pair(Lang::Zh, &display), "資料矛盾");
        assert_eq!(vrr_pair(Lang::En, &display), "Conflict");
        for n in [0., -1., f64::NAN, f64::INFINITY] {
            assert_eq!(hz(Some(n)), NA);
        }
        assert_eq!(hz(Some(59.94)), "59.94");
    }
}
