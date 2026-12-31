use super::*;
use diag_model::{
    DisplayOutputReport, DriveMediaKind, DriveStorageReport, GpuAdapterReport, HealthGrade,
};
use std::collections::BTreeMap;

mod shortcuts;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Overview {
    flags: Vec<(Page, Tag, Color32)>,
    recent: Vec<usize>,
    top_drives: Vec<usize>,
    cpu: shortcuts::Processor,
    event_severity: Option<Severity>,
}

impl Overview {
    pub(super) fn from_snapshot(snapshot: &SystemSnapshot) -> Self {
        let mut flags = Vec::new();
        let mut recent = vec![];
        if let Some(r) = &snapshot.events {
            let mut severities = BTreeMap::<Tag, Severity>::new();
            for event in &r.incidents {
                for &tag in &event.tags {
                    severities
                        .entry(tag)
                        .and_modify(|v| *v = (*v).max(event.severity))
                        .or_insert(event.severity);
                }
            }
            flags.extend(
                severities
                    .into_iter()
                    .map(|(t, s)| (Page::Events, t, color(s))),
            );
            // A long lookback can have thousands of entries in arbitrary
            // order. Keep at most three indices, with stable ties.
            for (i, item) in r.incidents.iter().enumerate() {
                let at = recent.partition_point(|&n: &usize| {
                    r.incidents[n].timestamp_utc >= item.timestamp_utc
                });
                if at < 3 {
                    recent.insert(at, i);
                    recent.truncate(3);
                }
            }
        }
        let mut add = |page, items: &[Tag]| {
            for &tag in items {
                if !flags.iter().any(|&(p, t, _)| p == page && t == tag) {
                    flags.push((page, tag, AMBER));
                }
            }
        };
        let drives = snapshot.storage.as_deref().unwrap_or_default();
        for d in drives {
            add(Page::Storage, &d.tags);
        }
        if let Some(g) = &snapshot.gpu {
            add(Page::Gpu, &g.tags);
        }
        if let Some(p) = &snapshot.platform {
            add(Page::Platform, &p.tags);
        }
        // Keep media alerts in view even on machines with many disks.
        let mut top_drives: Vec<_> = (0..drives.len()).collect();
        top_drives.sort_by_key(|&idx| drive_order(&drives[idx]));
        top_drives.truncate(3);
        Self {
            flags,
            recent,
            top_drives,
            cpu: shortcuts::Processor::from_snapshot(snapshot),
            event_severity: snapshot
                .events
                .as_ref()
                .and_then(|e| e.incidents.iter().map(|row| row.severity).max()),
        }
    }

    pub(super) fn show(
        &self,
        ui: &mut Ui,
        s: &mut State,
        snapshot: &SystemSnapshot,
        timeline: &mut events::Events,
    ) {
        let l = s.lang;
        let events = snapshot.events.as_ref();
        let storage = snapshot.storage.as_deref();
        let gpu = snapshot.gpu.as_ref();
        let platform = snapshot.platform.as_ref();
        let devices = shortcuts::inventory(snapshot, s);
        let flags = shortcuts::alerts(&self.flags, snapshot, s);
        let metrics = [
            (
                Page::Events,
                l.t("系統事件", "Events"),
                events.map(|r| r.incidents.len()),
                format!("{} {}", snapshot.lookback_days, l.t("天", "days")),
                events.is_some_and(|r| {
                    !r.summary.permission_warnings.is_empty() || !r.collection_errors.is_empty()
                }),
            ),
            (
                Page::Storage,
                l.t("儲存裝置", "Storage"),
                storage.map(|d| d.iter().filter(|d| drive_alert(d)).count()),
                storage
                    .map(|d| {
                        format!(
                            "{} {}",
                            d.len(),
                            l.t("部磁碟", if d.len() == 1 { "drive" } else { "drives" })
                        )
                    })
                    .unwrap_or_default(),
                storage.is_some_and(|list| {
                    list.is_empty()
                        || list.iter().any(|d| {
                            !d.warnings.is_empty()
                                || (d.ssd_health.is_none() && d.hdd_health.is_none())
                        })
                }),
            ),
            (
                Page::Gpu,
                l.t("顯卡與螢幕", "GPU & Display"),
                gpu.map(|g| g.tags.len()),
                gpu.map(|g| {
                    format!(
                        "{} GPU  ·  {} {}",
                        g.adapters.len(),
                        g.displays.len(),
                        l.t(
                            "螢幕",
                            if g.displays.len() == 1 {
                                "display"
                            } else {
                                "displays"
                            }
                        )
                    )
                })
                .unwrap_or_default(),
                gpu.is_some_and(|g| {
                    g.adapters.is_empty()
                        || g.displays.is_empty()
                        || g.adapters_complete == Some(false)
                        || g.displays_complete == Some(false)
                        || !g.warnings.is_empty()
                }),
            ),
            (
                Page::Platform,
                l.t("平台與韌體", "Platform"),
                platform.map(|p| {
                    p.tags
                        .iter()
                        .filter(|tag| !shortcuts::superseded(**tag, devices))
                        .count()
                }),
                platform
                    .filter(|p| {
                        p.smbios_available != Some(false) && p.memory.total_capacity_bytes > 0
                    })
                    .map(|p| format!("{} RAM", gib(p.memory.total_capacity_bytes)))
                    .unwrap_or_default(),
                platform.is_some_and(|p| {
                    p.memory.total_capacity_bytes == 0
                        || p.smbios_available == Some(false)
                        || p.device_scan_complete == Some(false)
                        || !p.permission_warnings.is_empty()
                        || !p.warnings.is_empty()
                }),
            ),
        ];
        let compact = ui.available_width() < 860.;
        let columns = if ui.available_width() >= 700. { 4 } else { 2 };
        for group in metrics.chunks(columns) {
            ui.columns(columns, |cols| {
                for (i, (ui, (page, title, count, note, partial))) in
                    cols.iter_mut().zip(group).enumerate()
                {
                    let status = if (*page == Page::Events
                        && self.event_severity == Some(Severity::Fail))
                        || flags.iter().any(|&(p, _, c)| p == *page && c == RED)
                        || (*page == Page::Storage
                            && storage.is_some_and(|v| v.iter().any(|d| drive_color(d) == RED)))
                    {
                        RED
                    } else if count.is_some_and(|n| n > 0)
                        && (*page != Page::Events || self.event_severity == Some(Severity::Warn))
                    {
                        AMBER
                    } else if *partial || count.is_none() {
                        BLUE
                    } else {
                        GREEN
                    };
                    let unit = match page {
                        Page::Events => l.t(
                            "宗事故",
                            if *count == Some(1) {
                                "incident"
                            } else {
                                "incidents"
                            },
                        ),
                        Page::Storage => l.t("異常磁碟", "flagged"),
                        _ => l.t("標記", if *count == Some(1) { "tag" } else { "tags" }),
                    };
                    let displayed = if *partial && *count == Some(0) {
                        None
                    } else {
                        *count
                    };
                    let background = ui.painter().add(egui::Shape::Noop);
                    let response = theme::section()
                        .inner_margin(egui::Margin::symmetric(if compact { 7 } else { 12 }, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing = vec2(5., 4.);
                            ui.horizontal(|ui| {
                                theme::icon(ui, *page, MUTED);
                                ui.label(
                                    RichText::new(*title)
                                        .size(theme::SECTION_SIZE)
                                        .color(MUTED)
                                        .strong(),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(9., 9.), Sense::hover());
                                    if status == RED || status == AMBER {
                                        ui.painter().circle_filled(r.center(), 3., status);
                                    }
                                });
                            });
                            ui.add_space(2.);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(value(displayed, ""))
                                        .monospace()
                                        .size(if compact { 24. } else { 28. })
                                        .color(if displayed.is_none() { MUTED } else { TEXT }),
                                );
                                if displayed.is_some() {
                                    ui.label(RichText::new(unit).size(13.).color(MUTED));
                                }
                            });
                            ui.add(
                                egui::Label::new(
                                    RichText::new(if count.is_none() {
                                        l.t("未取得資料", "Unavailable")
                                    } else if *partial {
                                        l.t("部分資料", "Partial data")
                                    } else if note.is_empty() {
                                        NA
                                    } else {
                                        note
                                    })
                                    .monospace()
                                    .size(theme::DATA_SIZE)
                                    .color(MUTED),
                                )
                                .truncate(),
                            )
                            .on_hover_text(note);
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if i > 0 {
                        let r = response.rect;
                        ui.painter().vline(
                            r.left() - 3.5,
                            r.top() + 5. ..=r.bottom() - 5.,
                            (1., theme::BORDER_HAIRLINE),
                        );
                    }
                    if response.hovered() || response.has_focus() {
                        ui.painter().set(
                            background,
                            egui::Shape::rect_filled(response.rect, 0., HOVER),
                        );
                    }
                    if response.clicked() {
                        if *page == Page::Storage && !s.busy() {
                            s.bench_tab = false;
                        }
                        s.send(Action::Go(*page, None));
                    }
                }
            });
        }
        theme::divider(ui);
        shortcuts::show(ui, s, snapshot, &self.cpu);
        if !flags.is_empty() {
            ui.horizontal_wrapped(|ui| {
                theme::label(ui, l.t("診斷標記", "Active tags"));
                ui.add_space(5.);
                for &(page, tag, col) in &flags {
                    let text = shortcuts::tag_label(l, page, tag);
                    if theme::badge(ui, &text, col)
                        .on_hover_text(format!("{tag:?}"))
                        .clicked()
                    {
                        if page == Page::Storage && !s.busy() {
                            s.drive = storage
                                .and_then(|list| {
                                    list.iter()
                                        .filter(|d| d.tags.contains(&tag))
                                        .min_by_key(|d| drive_order(d))
                                })
                                .map(|d| d.device_index);
                        } else if page == Page::CpuDiag {
                            shortcuts::cpu_result(s, snapshot);
                        }
                        s.send(Action::Go(page, Some(tag)));
                    }
                }
            });
        }
        if s.sensors.status.is_active() {
            sensors::summary(ui, s);
        }
        theme::group_gap(ui);
        theme::section().show(ui, |ui| {
            ui.set_width(ui.available_width());
            heading(ui, s, Page::Events, l.t("最近事故", "Recent incidents"));
            if let Some(r) = events {
                if self.recent.is_empty()
                    && (!r.summary.permission_warnings.is_empty()
                        || !r.collection_errors.is_empty())
                {
                    theme::label(ui, l.t("事件資料不完整", "Event coverage incomplete"));
                } else if self.recent.is_empty() {
                    theme::label(
                        ui,
                        l.t("此時間範圍內沒有事故記錄", "No incidents in this period"),
                    );
                }
                for &idx in &self.recent {
                    let incident = &r.incidents[idx];
                    if events::incident_row(ui, l, incident, false).clicked() {
                        timeline.open(idx);
                        s.send(Action::Go(Page::Events, None));
                    }
                }
            } else {
                empty(ui, l);
            }
        });
        theme::group_gap(ui);
        ui.columns(2, |cols| {
            theme::section()
                .inner_margin(egui::Margin {
                    right: 8,
                    ..Default::default()
                })
                .show(&mut cols[0], |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(200.);
                    heading(ui, s, Page::Gpu, l.t("顯示拓撲", "Display topology"));
                    if let Some(g) = gpu {
                        let card = g
                            .displays
                            .iter()
                            .find(|d| d.is_primary)
                            .and_then(|d| {
                                g.adapters.iter().find(|a| {
                                    a.luid == d.adapter_luid
                                        || a.alias_luids.contains(&d.adapter_luid)
                                })
                            })
                            .or_else(|| g.adapters.first());
                        if let Some(a) = card {
                            gpu_caption(ui, a);
                        }
                        screens(ui, s, &g.displays);
                    } else {
                        empty(ui, l);
                    }
                });
            theme::section()
                .inner_margin(egui::Margin {
                    left: 8,
                    ..Default::default()
                })
                .show(&mut cols[1], |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(200.);
                    heading(ui, s, Page::Storage, l.t("磁碟健康", "Drive health"));
                    if let Some(list) = storage.filter(|d| !d.is_empty()) {
                        for &idx in &self.top_drives {
                            drive(ui, s, &list[idx]);
                        }
                        if list.len() > 3 {
                            theme::mono(ui, &format!("+{}", list.len() - 3));
                        }
                    } else {
                        empty(ui, l);
                    }
                });
        });
        if platform.is_some() {
            theme::group_gap(ui);
            if let Some(readiness) = platform.and_then(|p| p.valorant_readiness.as_ref()) {
                crate::readiness::card(ui, l, readiness, true, &s.sensors);
                theme::group_gap(ui);
            }
            theme::section().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::icon(ui, Page::Platform, MUTED);
                    if ui.link(l.t("平台", "Platform")).clicked() {
                        s.send(Action::Go(Page::Platform, None));
                    }
                    let Some(p) = platform else {
                        return;
                    };
                    line(
                        ui,
                        [48., 19., 33.],
                        [
                            Cell::new(p.baseboard.as_ref().map_or(NA, |b| b.product.as_str())),
                            Cell::code(format!(
                                "BIOS  {}",
                                p.bios.as_ref().map_or(NA, |b| b.version.as_str())
                            ))
                            .tint(MUTED),
                            Cell::number(
                                if p.smbios_available == Some(false)
                                    || p.memory.total_capacity_bytes == 0
                                {
                                    NA.to_string()
                                } else {
                                    format!(
                                        "{}   ·   {}/{} DIMM",
                                        gib(p.memory.total_capacity_bytes),
                                        p.memory.populated_slots,
                                        p.memory.total_slots
                                    )
                                },
                            ),
                        ],
                        24.,
                        Row::Data,
                    );
                });
            });
        }
        warnings(ui, l, &snapshot.warnings);
    }
}

fn heading(ui: &mut Ui, s: &mut State, page: Page, label: &str) {
    ui.horizontal(|ui| {
        section(ui, label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.link(s.lang.t("查看全部", "View all")).clicked() {
                if page == Page::Storage && !s.busy() {
                    s.bench_tab = false;
                }
                s.send(Action::Go(page, None));
            }
        });
    });
    theme::divider(ui);
}

fn gpu_caption(ui: &mut Ui, g: &GpuAdapterReport) {
    let t = g.telemetry.as_ref();
    line(
        ui,
        [75., 25.],
        [
            Cell::new(&g.name),
            Cell::number(value(t.and_then(|v| v.core_temp_c), " °C")).tint(MUTED),
        ],
        23.,
        Row::Data,
    );
}

/// Aspect ratios and refresh rates are from active outputs, not an assumed
/// Windows desktop layout. Hover contains the exact resolution and device.
fn screens(ui: &mut Ui, s: &mut State, outputs: &[DisplayOutputReport]) {
    if outputs.is_empty() {
        empty(ui, s.lang);
        return;
    }
    let n = outputs.len().min(3);
    let primary = outputs.iter().position(|d| d.is_primary);
    ui.columns(n, |cols| {
        for (index, col) in cols.iter_mut().enumerate() {
            let d = if index + 1 == n && primary.is_some_and(|p| p >= n) {
                &outputs[primary.unwrap_or(index)]
            } else {
                &outputs[index]
            };
            let name = d.monitor_name.as_deref().unwrap_or(&d.display_name);
            let (r, res) =
                col.allocate_exact_size(vec2(col.available_width(), 85.), Sense::click());
            let aspect = ((d.width as f32) / (d.height.max(1) as f32)).clamp(0.4, 3.2);
            let h = (r.width().max(12.) - 12.).min(120.) / aspect;
            let h = h.min(60.);
            let panel = Rect::from_center_size(
                pos2(r.center().x, r.bottom() - 14. - h / 2.),
                vec2(h * aspect, h),
            );
            let pen = col.painter();
            let stroke = if d.is_primary {
                TEXT
            } else {
                theme::TEXT_MUTED
            };
            pen.rect_filled(
                panel,
                1,
                if d.is_primary {
                    theme::BG_ACTIVE
                } else {
                    theme::BG_SURFACE
                },
            );
            pen.rect_stroke(
                panel,
                1,
                Stroke::new(1_f32, stroke),
                egui::StrokeKind::Inside,
            );
            let base = panel.center_bottom();
            pen.line_segment([base, base + vec2(0., 7.)], Stroke::new(1.6_f32, stroke));
            pen.line_segment(
                [base + vec2(-9., 7.), base + vec2(9., 7.)],
                Stroke::new(1.6_f32, stroke),
            );
            if d.is_primary {
                pen.circle_filled(panel.center(), 3., TEXT);
            }
            let res = res
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!(
                    "{name}\n{} × {}  ·  {:.2} Hz\n{}",
                    d.width, d.height, d.current_refresh_hz, d.adapter_name
                ));
            if res.clicked() {
                s.send(Action::Go(Page::Gpu, None));
            }
            col.vertical_centered(|ui| {
                ui.add(egui::Label::new(RichText::new(name).size(13.5).color(TEXT)).truncate());
                ui.label(
                    RichText::new(
                        if d.current_refresh_hz.is_finite() && d.current_refresh_hz > 0. {
                            format!("{:.2} Hz", d.current_refresh_hz)
                        } else {
                            NA.into()
                        },
                    )
                    .monospace()
                    .size(12.5)
                    .color(if d.is_primary { BLUE } else { MUTED }),
                );
            });
        }
    });
    if outputs.len() > n {
        theme::mono(ui, &format!("+{}", outputs.len() - n));
    }
}

fn drive_grade(d: &DriveStorageReport) -> Option<HealthGrade> {
    d.ssd_health
        .as_ref()
        .map(|v| v.grade)
        .or_else(|| d.hdd_health.as_ref().map(|v| v.grade))
}
fn drive_alert(d: &DriveStorageReport) -> bool {
    !d.tags.is_empty() || drive_grade(d).is_some_and(|g| g >= HealthGrade::Caution)
}
fn drive_color(d: &DriveStorageReport) -> Color32 {
    if (d.event_stability_penalty == 0 && drive_grade(d).is_some_and(|g| g >= HealthGrade::Warning))
        || d.tags.contains(&Tag::MediaHealth)
    {
        RED
    } else if drive_alert(d) {
        AMBER
    } else if drive_grade(d).is_none() {
        MUTED
    } else {
        GREEN
    }
}
fn drive_order(d: &DriveStorageReport) -> (u8, u32) {
    let color = drive_color(d);
    (
        if color == RED {
            0
        } else if color == AMBER {
            1
        } else if color == MUTED {
            2
        } else {
            3
        },
        d.device_index,
    )
}

fn drive(ui: &mut Ui, s: &mut State, d: &DriveStorageReport) {
    let health = d
        .ssd_health
        .as_ref()
        .map(|v| v.health)
        .or_else(|| d.hdd_health.as_ref().map(|v| v.health));
    let temperature = d
        .nvme_smart
        .as_ref()
        .and_then(|n| n.temperature_c)
        .or_else(|| d.ata_smart.as_ref().and_then(|a| a.temperature_c));
    let media = match d.media_kind {
        DriveMediaKind::Nvme => "NVMe",
        DriveMediaKind::SataSsd => "SATA SSD",
        DriveMediaKind::Hdd => "HDD",
        DriveMediaKind::Unknown => NA,
    };
    let r = line(
        ui,
        [53., 21., 26.],
        [
            Cell::new(if d.model.trim().is_empty() {
                format!("PhysicalDrive{}", d.device_index)
            } else {
                d.model.clone()
            }),
            Cell::number(value(temperature, " °C")).tint(MUTED),
            Cell::number(value(health, " / 100")).tint(drive_color(d)),
        ],
        25.,
        if s.busy() { Row::Data } else { Row::Link },
    );
    if r.clicked() && !s.busy() {
        s.drive = Some(d.device_index);
        s.bench_tab = false;
        s.send(Action::Go(Page::Storage, None));
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(if d.capacity_bytes == 0 {
                format!("{media}   {NA}")
            } else {
                format!("{media}   {:.0} GB", d.capacity_bytes as f64 / 1.0e9)
            })
            .monospace()
            .size(12.)
            .color(MUTED),
        );
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.), Sense::hover());
        ui.painter().rect_filled(bar, 0, BORDER);
        if let Some(h) = health {
            let fill = Rect::from_min_size(
                bar.min,
                vec2(bar.width() * f32::from(h.min(100)) / 100., bar.height()),
            );
            let ink = drive_color(d);
            ui.painter().rect_filled(
                fill,
                0,
                if ink == GREEN {
                    theme::DATA_SERIES
                } else {
                    ink
                },
            );
        }
    });
}
