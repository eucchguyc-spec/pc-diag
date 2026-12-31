use super::{
    bench::BenchView,
    divider, fitted, subheading,
    surface::{SurfaceTexture, scan_panel},
    value,
};
use crate::{
    state::{Action, Job, Lang, State},
    theme::{self, AMBER, MUTED, RED, TEXT},
};

use diag_model::{DiagnosticTag, DriveMediaKind, DriveStorageReport, HealthGrade, SelfTestRecord};
use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, Rect, Ui, pos2, vec2};

fn capacity(bytes: u64) -> String {
    if bytes == 0 {
        "—".into()
    } else if bytes >= 1_000_000_000_000 {
        format!("{:.2} TB", bytes as f64 / 1e12)
    } else {
        format!("{:.1} GB", bytes as f64 / 1e9)
    }
}
fn media(d: &DriveStorageReport) -> &'static str {
    match d.media_kind {
        DriveMediaKind::Nvme => "NVMe",
        DriveMediaKind::SataSsd => "SATA SSD",
        DriveMediaKind::Hdd => "HDD",
        DriveMediaKind::Unknown => "—",
    }
}
fn temperature(d: &DriveStorageReport) -> Option<i32> {
    d.nvme_smart
        .as_ref()
        .and_then(|s| s.temperature_c)
        .or_else(|| d.ata_smart.as_ref()?.temperature_c)
}
fn number(s: &str) -> &str {
    if s.is_empty() { "—" } else { s }
}
fn link(generation: Option<u8>, lanes: Option<u8>) -> String {
    if generation.is_none() && lanes.is_none() {
        "—".into()
    } else {
        format!("Gen{} ×{}", value(generation), value(lanes))
    }
}
fn health(d: &DriveStorageReport) -> (String, Color32) {
    let score = d
        .ssd_health
        .as_ref()
        .map(|r| (r.health, r.grade))
        .or_else(|| d.hdd_health.as_ref().map(|r| (r.health, r.grade)));
    match score {
        Some((n, _)) if d.tags.contains(&DiagnosticTag::MediaHealth) => (format!("{n} / 100"), RED),
        Some((n, _)) if d.event_stability_penalty > 0 => (format!("{n} / 100"), AMBER),
        None => ("—".into(), MUTED),
        Some((n, grade)) => (
            format!("{n} / 100"),
            match grade {
                HealthGrade::Excellent | HealthGrade::Good => MUTED,
                HealthGrade::Caution | HealthGrade::Warning => AMBER,
                HealthGrade::Danger => RED,
            },
        ),
    }
}

fn drive_row(ui: &mut Ui, d: &DriveStorageReport, selected: bool, l: Lang) -> egui::Response {
    let (score, color) = health(d);
    let tags = d
        .tags
        .iter()
        .map(|tag| format!("{tag:?}"))
        .collect::<Vec<_>>()
        .join("  ");
    let h = if tags.is_empty() { 78. } else { 100. };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::RadioButton,
            ui.is_enabled(),
            selected,
            &d.model,
        )
    });
    let p = ui.painter_at(rect);
    theme::row(ui, rect, response.hovered(), selected);
    if response.has_focus() {
        p.vline(
            rect.left() + 1.,
            rect.shrink(6.).y_range(),
            (2., theme::ACCENT),
        );
    }
    let left = rect.left() + 10.;
    let right = rect.right() - 10.;
    let head = rect.top() + 15.;
    p.text(
        pos2(left, head),
        Align2::LEFT_CENTER,
        format!("{} {:02}", l.t("磁碟", "Disk"), d.device_index),
        FontId::monospace(12.),
        if selected { TEXT } else { MUTED },
    );
    p.text(
        pos2(right, head),
        Align2::RIGHT_CENTER,
        media(d),
        FontId::monospace(12.),
        MUTED,
    );
    fitted(
        &p,
        Rect::from_min_max(pos2(left, head + 12.), pos2(right, head + 32.)),
        number(&d.model),
        FontId::proportional(14.),
        TEXT,
    );
    let y = head + 45.;
    p.text(
        pos2(left, y),
        Align2::LEFT_CENTER,
        capacity(d.capacity_bytes),
        FontId::monospace(12.),
        MUTED,
    );
    p.text(
        pos2((left + right) * 0.5, y),
        Align2::CENTER_CENTER,
        value(temperature(d).map(|t| format!("{t}°C"))),
        FontId::monospace(12.),
        TEXT,
    );
    p.text(
        pos2(right, y),
        Align2::RIGHT_CENTER,
        &score,
        FontId::monospace(12.),
        color,
    );
    if !tags.is_empty() {
        fitted(
            &p,
            Rect::from_min_max(pos2(left, y + 13.), pos2(right, y + 34.)),
            &tags,
            FontId::monospace(12.),
            if d.tags.contains(&DiagnosticTag::MediaHealth) {
                RED
            } else {
                AMBER
            },
        );
    }
    response.on_hover_ui(|ui| {
        ui.label(number(&d.model));
        theme::mono(ui, &format!("{}  {score}", l.t("健康分數", "Health")));
        if !tags.is_empty() {
            theme::mono(ui, &tags);
        }
        theme::mono(ui, &d.device_path);
    })
}

fn drive_list(ui: &mut Ui, s: &mut State, drives: &[DriveStorageReport]) {
    let l = s.lang;
    egui::ScrollArea::vertical()
        .id_salt("drive-list")
        .max_height(408.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add_enabled_ui(!s.busy(), |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for d in drives {
                    let selected = s.drive == Some(d.device_index);
                    let response = drive_row(ui, d, selected, l);
                    if response.clicked() {
                        s.drive = Some(d.device_index);
                    }
                    if selected && s.focus.is_some() {
                        response.scroll_to_me(Some(Align::Center));
                    }
                }
            });
        });
}

fn metrics(ui: &mut Ui, l: Lang, fields: &[(&str, String)]) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(theme::GROUP_GAP, 0.);
        for row in fields.chunks(2) {
            ui.columns(2, |cols| {
                for (ui, (label, data)) in cols.iter_mut().zip(row) {
                    ui.horizontal(|ui| {
                        let width = ui.available_width();
                        let lookup = matches!(*label, "KP41" | "stornvme 129" | "disk 153")
                            || *label == l.t("嚴重警告", "Critical warning");
                        let sense = if lookup {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        };
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(width, theme::ROW_HEIGHT), sense);
                        theme::row(ui, rect, response.hovered() || response.has_focus(), false);
                        let rect = rect.shrink2(vec2(4., 0.));
                        let painter = ui.painter_at(rect);
                        let font = FontId::monospace(theme::DATA_SIZE);
                        let v = painter.layout_no_wrap(data.clone(), font, TEXT);
                        let split =
                            (rect.right() - v.size().x - 8.).max(rect.left() + width * 0.38);
                        let mut label_box = rect;
                        label_box.set_right(split);
                        fitted(
                            &painter,
                            label_box,
                            label,
                            FontId::proportional(theme::SECTION_SIZE),
                            if lookup { theme::TEXT_LINK } else { MUTED },
                        );
                        let mut data_box = rect;
                        data_box.set_left(split + 5.);
                        if v.size().x > data_box.width() {
                            fitted(
                                &painter,
                                data_box,
                                data,
                                FontId::monospace(theme::DATA_SIZE),
                                TEXT,
                            );
                        } else {
                            painter.galley(
                                pos2(rect.right() - v.size().x, rect.center().y - v.size().y / 2.),
                                v,
                                TEXT,
                            );
                        }
                        if matches!(*label, "KP41" | "stornvme 129" | "disk 153") {
                            crate::codes::explain(response, l, label, None);
                        } else if *label == l.t("嚴重警告", "Critical warning") {
                            let fields =
                                crate::codes::Fields::from([("mask".into(), data.clone())]);
                            crate::codes::explain(
                                response,
                                l,
                                "NVMe CriticalWarning",
                                Some(&fields),
                            );
                        } else {
                            response.on_hover_text(format!("{label}   {data}"));
                        }
                    });
                }
            });
        }
    });
}
fn breakdown(ui: &mut Ui, d: &DriveStorageReport, l: Lang) {
    if d.health_grade_note.is_empty() {
        return;
    }
    let hardware = d.tags.contains(&DiagnosticTag::MediaHealth);
    let unstable = d.event_stability_penalty > 0;
    ui.horizontal_wrapped(|ui| {
        let (score, color) = health(d);
        theme::label(ui, l.t("綜合", "Overall"));
        ui.label(egui::RichText::new(score).monospace().color(color));
        theme::label(ui, l.t("· SMART 基準", "· SMART baseline"));
        theme::mono(
            ui,
            &value(d.smart_score_available.then_some(d.smart_health_score)),
        );
        if d.scan_health_penalty > 0 {
            theme::label(ui, l.t("· 掃描扣分", "· Scan loss"));
            theme::mono(ui, &format!("-{}", d.scan_health_penalty));
        }
        theme::label(ui, l.t("· 事件扣分", "· Event loss"));
        theme::mono(
            ui,
            &value(
                d.linked_event_counts
                    .as_ref()
                    .map(|_| -i16::from(d.event_stability_penalty)),
            ),
        );
        if d.event_penalty_capped {
            ui.colored_label(AMBER, l.t("已達 35 分上限", "35-point cap applied"));
        }
    });
    for category in ["SMART", "Event"] {
        let line = d
            .score_breakdown
            .iter()
            .filter(|item| item.category == category && (category != "SMART" || item.delta != 0))
            .map(|item| format!("{}  {:+}", item.reason, item.delta))
            .collect::<Vec<_>>()
            .join("  ·  ");
        if !line.is_empty() {
            ui.horizontal_wrapped(|ui| {
                theme::label(
                    ui,
                    if category == "SMART" {
                        "SMART"
                    } else {
                        l.t("事件", "Events")
                    },
                );
                theme::mono(ui, &line);
            });
        }
    }
    if hardware || unstable || d.scan_health_penalty > 0 {
        let english = if hardware {
            "Hardware or verified read errors. Back up and check SMART."
        } else if unstable {
            "I/O events detected. Check the slot, firmware and power."
        } else {
            "Scan latency affected the score. Check slow areas."
        };
        theme::notice(
            ui,
            if hardware { RED } else { AMBER },
            l.t(&d.health_grade_note, english),
        );
    }
}

fn smart(ui: &mut Ui, d: &DriveStorageReport, l: Lang) {
    breakdown(ui, d, l);
    for warning in &d.warnings {
        let message = match warning.as_str() {
            "Health:NvmeCriticalWarning" => l.t(
                "NVMe 控制器發出嚴重警告，請核對下方警告碼。",
                "The NVMe controller reports a critical warning. Check the code below.",
            ),
            "Health:SpareBelowThreshold" => l.t(
                "可用備用空間低於控制器設定的門檻。",
                "Available spare is below the controller threshold.",
            ),
            "Health:IncompleteSmart" => l.t(
                "SMART 資料不全，未能確認健康狀態。",
                "Incomplete SMART data. Drive health cannot be confirmed.",
            ),
            _ => continue,
        };
        theme::notice(ui, AMBER, message);
    }
    let pct = |v: Option<u8>| value(v.map(|n| format!("{n}%")));
    let terabytes = |v: Option<f64>| value(v.map(|n| format!("{n:.2} TB")));
    let hours = |v: Option<u64>| value(v.map(|n| format!("{n} h")));
    if let Some(a) = &d.nvme_smart {
        metrics(
            ui,
            l,
            &[
                (l.t("通電時間", "Power on"), hours(a.power_on_hours)),
                (
                    l.t("主機寫入量", "Host writes"),
                    terabytes(a.host_writes_tb),
                ),
                (l.t("已用壽命", "Life used"), pct(a.percentage_used)),
                (
                    l.t("可用備用空間", "Available spare"),
                    pct(a.available_spare_pct),
                ),
                (l.t("媒體錯誤", "Media errors"), a.media_errors.to_string()),
                (
                    l.t("錯誤記錄", "Error entries"),
                    a.error_info_log_entries.to_string(),
                ),
                (
                    l.t("嚴重警告", "Critical warning"),
                    format!("0x{:02X}", a.critical_warning),
                ),
                (
                    l.t("備用空間臨界值", "Spare threshold"),
                    pct(a.available_spare_threshold_pct),
                ),
            ],
        );
    } else if let Some(a) = &d.ata_smart {
        metrics(
            ui,
            l,
            &[
                (
                    l.t("主機讀取量", "Host reads"),
                    terabytes(a.total_host_reads_tb),
                ),
                (
                    l.t("主機寫入量", "Host writes"),
                    terabytes(a.total_host_writes_tb),
                ),
                (l.t("通電時間", "Power on"), hours(a.power_on_hours)),
                (
                    l.t("05  重新分配磁區", "05  Reallocated"),
                    value(a.reallocated_sectors),
                ),
                (
                    l.t("C5  待處理磁區", "C5  Pending"),
                    value(a.pending_sectors),
                ),
                (
                    l.t("C6  無法修正", "C6  Uncorrectable"),
                    value(a.uncorrectable_sectors),
                ),
                ("C7  UDMA CRC", value(a.udma_crc_errors)),
                (
                    l.t("0A  旋轉重試", "0A  Spin retries"),
                    value(a.spin_retry_count),
                ),
                (l.t("已用壽命", "Life used"), pct(a.wear_level_used_pct)),
            ],
        );
    } else {
        theme::label(ui, l.t("SMART 無讀數", "SMART unavailable"));
    }
}

fn test_status(r: Option<&SelfTestRecord>, l: Lang) -> String {
    let Some(r) = r else { return "—".into() };
    if r.in_progress {
        return format!(
            "{}  {}",
            l.t("自檢中", "Running"),
            value(r.progress_pct.map(|p| format!("{p}%")))
        );
    }
    if !r.supported
        && r.error.is_none()
        && matches!(
            r.last_status.as_str(),
            "" | "Unsupported" | "UnsupportedBus"
        )
    {
        return l.t("不支援", "Unsupported").into();
    }
    number(&r.last_status).into()
}

fn details(ui: &mut Ui, s: &mut State, d: &DriveStorageReport) {
    let l = s.lang;
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.;
        ui.horizontal_wrapped(|ui| {
            subheading(ui, number(&d.model));
            theme::label(ui, media(d));
            for tag in &d.tags {
                if *tag == DiagnosticTag::StorageResetError && d.event_stability_penalty > 0 {
                    theme::badge(ui, l.t("掉盤／逾時事件", "Storage stability"), AMBER);
                } else {
                    theme::badge(
                        ui,
                        &format!("{tag:?}"),
                        if *tag == DiagnosticTag::MediaHealth {
                            RED
                        } else {
                            AMBER
                        },
                    );
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            theme::label(ui, l.t("韌體", "Firmware"));
            theme::mono(ui, number(&d.firmware));
            if let Some(p) = &d.pcie_link {
                ui.add_space(12.);
                theme::label(ui, l.t("PCIe 目前 / 上限", "PCIe now / max"));
                theme::mono(
                    ui,
                    &format!(
                        "{} / {}",
                        link(p.current_gen, p.current_width),
                        link(p.max_gen, p.max_width)
                    ),
                );
            }
        });
        theme::group_gap(ui);
        subheading(ui, "SMART");
        divider(ui);
        smart(ui, d, l);
        theme::group_gap(ui);
        let b = d.linked_event_counts.as_ref();
        let unsafe_count = b
            .and_then(|b| b.smart_unsafe_shutdowns)
            .or_else(|| d.nvme_smart.as_ref()?.unsafe_shutdowns);
        metrics(
            ui,
            l,
            &[
                ("stornvme 129", value(b.map(|b| b.stornvme_129))),
                ("disk 153", value(b.map(|b| b.disk_153))),
                ("KP41", value(b.map(|b| b.system_kp41_count))),
                (
                    l.t("關聯 KP41", "Related KP41"),
                    value(b.map(|b| b.correlated_kp41)),
                ),
                ("disk 51", value(b.map(|b| b.disk_51))),
                (l.t("非安全關機", "Unsafe shutdowns"), value(unsafe_count)),
            ],
        );
        if let Some(binding) = b {
            crate::views::native::linked(ui, l, &binding.event_locations, &[]);
        }
        theme::group_gap(ui);
        let test = d.self_test.as_ref();
        let status = test_status(test, l);
        let can_start = !s.busy()
            && !d.serial.trim().is_empty()
            && test.is_some_and(|r| {
                r.supported
                    && !r.in_progress
                    && (d.media_kind != DriveMediaKind::Nvme || r.log_readable == Some(true))
            });
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    can_start,
                    egui::Button::new(l.t("啟動短自檢", "Short self-test")),
                )
                .clicked()
            {
                s.send(Action::Test { start: true });
            }
            if ui
                .add_enabled(!s.busy(), egui::Button::new(l.t("讀取狀態", "Read status")))
                .clicked()
            {
                s.send(Action::Test { start: false });
            }
            theme::mono(ui, &status);
        });
        if let Some(r) = test {
            ui.horizontal_wrapped(|ui| {
                if let Some(v) = r.nvme_oacs {
                    theme::mono(ui, &format!("OACS 0x{v:04X}"));
                }
                if let Some(v) = &r.source {
                    theme::mono(ui, v);
                }
                if let Some(v) = r.last_lba {
                    theme::mono(ui, &format!("LBA {v}"));
                }
                if let Some(v) = r.last_power_on_hours {
                    theme::mono(ui, &format!("{v} h"));
                }
                if let Some(err) = &r.error {
                    let (_, mark) = ui.allocate_space(vec2(6., 14.));
                    ui.painter().circle_filled(mark.center(), 3., AMBER);
                    theme::mono(ui, err);
                }
            });
        }
        if !d.warnings.is_empty() {
            ui.collapsing(
                format!("{}  {}", l.t("來源狀態", "Source status"), d.warnings.len()),
                |ui| {
                    for warning in &d.warnings {
                        theme::mono(ui, warning);
                    }
                },
            );
        }
    });
}

pub(super) fn show(
    ui: &mut Ui,
    s: &mut State,
    texture: &mut SurfaceTexture,
    bench: &mut BenchView,
) {
    let l = s.lang;
    let snapshot = s.snapshot.clone();
    let drives = snapshot
        .as_ref()
        .and_then(|s| s.storage.as_deref())
        .unwrap_or_default();
    if !s.busy()
        && let Some(tag) = s.focus
        && let Some(drive) = drives.iter().find(|d| d.tags.contains(&tag))
    {
        s.drive = Some(drive.device_index);
    }
    let offline = s.drive.is_none()
        && s.surface
            .as_ref()
            .is_some_and(|m| m.drive_index == u32::MAX);
    if !offline
        && !drives.iter().any(|d| Some(d.device_index) == s.drive)
        && s.job != Some(Job::Scan)
    {
        s.drive = drives.first().map(|d| d.device_index);
    }
    if drives.is_empty() || offline {
        s.bench_tab = false;
    }
    ui.horizontal_wrapped(|ui| {
        theme::title(ui, l.t("儲存裝置", "Storage"));
        ui.add_space(6.);
        theme::tab_value(
            ui,
            &mut s.bench_tab,
            false,
            l.t("健康與掃描", "Health & scan"),
        );
        ui.add_enabled_ui(!drives.is_empty() && !offline, |ui| {
            theme::tab_value(ui, &mut s.bench_tab, true, l.t("速度測試", "Speed test"));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(disk) = drives.iter().find(|d| Some(d.device_index) == s.drive) {
                let label = |d: &DriveStorageReport| {
                    format!(
                        "#{}   {}   ·   {}",
                        d.device_index,
                        d.model,
                        capacity(d.capacity_bytes)
                    )
                };
                let width = ui.available_width().clamp(130., 360.);
                ui.add_enabled_ui(!s.busy(), |ui| {
                    egui::ComboBox::from_id_salt("storage-drive")
                        .selected_text(label(disk))
                        .width(width)
                        .truncate()
                        .show_ui(ui, |ui| {
                            for d in drives {
                                ui.selectable_value(&mut s.drive, Some(d.device_index), label(d));
                            }
                        });
                });
            }
        });
    });
    theme::group_gap(ui);
    let disk = drives.iter().find(|d| Some(d.device_index) == s.drive);
    if s.bench_tab
        && let Some(d) = disk
    {
        s.focus = None;
        if s.volumes
            .as_ref()
            .is_none_or(|(id, _)| *id != d.device_index)
        {
            s.send(Action::ListVolumes(d.device_index));
        }
        bench.show(ui, s, d);
        return;
    }
    let show_map_first = s.job == Some(Job::Scan)
        || s.surface
            .as_ref()
            .is_some_and(|map| Some(map.drive_index) == s.drive || offline);
    if show_map_first {
        scan_panel(ui, s, texture, disk.is_some());
        theme::group_gap(ui);
    }
    if !drives.is_empty() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GROUP_GAP;
            let list_width = (ui.available_width() * 0.255).clamp(224., 300.);
            ui.allocate_ui_with_layout(
                vec2(list_width, 408.),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(list_width);
                    drive_list(ui, s, drives);
                },
            );
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                if let Some(d) = drives.iter().find(|d| Some(d.device_index) == s.drive) {
                    ui.push_id(d.device_index, |ui| details(ui, s, d));
                } else {
                    theme::section().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        theme::label(ui, l.t("離線檢查點", "Offline checkpoint"));
                        if let Some(m) = &s.surface {
                            theme::mono(ui, &m.model);
                        }
                    });
                }
            });
        });
    } else if !offline {
        theme::label(
            ui,
            if s.job == Some(Job::Snapshot) {
                l.t("正在讀取磁碟資料", "Reading drive data")
            } else {
                l.t("沒有磁碟資料", "No drive data")
            },
        );
    }
    s.focus = None;
    if !show_map_first {
        theme::group_gap(ui);
        scan_panel(
            ui,
            s,
            texture,
            drives.iter().any(|d| Some(d.device_index) == s.drive),
        );
    }
}

#[test]
fn self_test_preserves_device_status_when_log_is_missing() {
    for text in ["ATA:0x7", "CapabilityUnknown", "LogUnavailable"] {
        let r = SelfTestRecord {
            error: Some("ReadError".into()),
            last_status: text.into(),
            ..Default::default()
        };
        for lang in [Lang::En, Lang::Zh] {
            assert_eq!(test_status(Some(&r), lang), text);
        }
    }
}
