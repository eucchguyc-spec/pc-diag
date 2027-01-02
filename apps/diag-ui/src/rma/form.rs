use super::*;
use crate::{
    charts::fitted,
    theme::{self, ERR, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN},
};
use eframe::egui::{
    self, Align, Button, FontId, Layout, Rect, RichText, Sense, TextEdit, Ui, pos2, vec2,
};

pub(super) fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / 1_073_741_824.)
}

fn letters(d: &Disk) -> String {
    let mut names = d
        .volumes
        .iter()
        .filter_map(|v| v.drive_letter)
        .map(|c| format!("{c}:"))
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        "—".into()
    } else {
        names.join(" ")
    }
}

fn name(value: &str) -> &str {
    if value.trim().is_empty() {
        "—"
    } else {
        value
    }
}

fn volumes(ui: &mut Ui, d: &Disk, l: Lang) {
    theme::divider(ui);
    theme::section_label(ui, l.t("已偵測的磁碟區", "Detected volumes"));
    if d.volumes.is_empty() {
        theme::label(
            ui,
            l.t(
                "未偵測到磁碟區，仍可能有未掛載的分區。",
                "No detected volumes. Unmounted partitions may still exist.",
            ),
        );
    }
    for v in &d.volumes {
        let letter = v.drive_letter.map_or_else(
            || l.t("無盤符", "No drive letter").to_owned(),
            |c| format!("{c}:"),
        );
        let size = if v.size_bytes > 0 {
            gib(v.size_bytes)
        } else {
            "—".to_owned()
        };
        theme::mono(
            ui,
            &format!(
                "{letter} · {} · {} · {size}",
                name(&v.label),
                name(&v.file_system)
            ),
        );
    }
}

fn source_name(f: &Form, l: Lang) -> String {
    match f.source {
        Source::Unset => l.t("未選擇來源", "Choose a source").into(),
        Source::Live => l
            .t(
                "本機 C: · 自動走 VSS 快照",
                "Current Windows C: · VSS snapshot",
            )
            .into(),
        Source::Partition(n, c) => format!("Disk {n} · {c}:"),
        Source::Wim => l.t("現有 .wim 母檔", "Existing .wim image").into(),
    }
}

pub(super) fn summary(p: &Panel, l: Lang) -> String {
    let f = &p.form;
    let source = if f.source == Source::Wim {
        format!("{} · Index {}", name(&f.image), f.index)
    } else {
        source_name(f, l)
    };
    if f.mode == Mode::Capture {
        return format!(
            "{} [{source}]  →  {}",
            l.t("來源", "Source"),
            name(&f.output)
        );
    }
    let Some(d) = f.target_disk(&p.disks) else {
        return format!(
            "{} [{source}]  →  {}",
            l.t("來源", "Source"),
            l.t("未選擇目標", "Choose a destination")
        );
    };
    format!(
        "{} [{source}]  →  {} Disk {}  ({} / {} · {})",
        l.t("來源", "Source"),
        l.t("清空並寫入", "Erase and write"),
        d.disk_number,
        name(&d.model),
        gib(d.size_bytes),
        name(&d.serial)
    )
}

fn section(ui: &mut Ui, label: &str) {
    theme::group_gap(ui);
    theme::section_label(ui, label);
    theme::divider(ui);
}

fn mode(ui: &mut Ui, f: &mut Form, l: Lang) {
    section(ui, l.t("01    目標模式", "01    Destination mode"));
    ui.horizontal_wrapped(|ui| {
        for (m, label) in [
            (Mode::Usb, l.t("外置 USB 試機碟", "External USB test disk")),
            (
                Mode::Internal,
                l.t("內置 SSD 系統遷移", "Internal SSD migration"),
            ),
            (Mode::Capture, l.t("僅封裝 .wim 母檔", "Capture .wim only")),
        ] {
            if theme::tab(ui, f.mode == m, label).clicked() {
                f.switch(m);
            }
        }
    });
    if f.mode == Mode::Internal {
        theme::notice(ui,WARN,l.t("將清空所選內置磁碟的所有分區，請逐一核對型號與序號。","All partitions on the chosen internal disk will be erased. Verify its model and serial number."));
    } else if f.mode == Mode::Capture {
        theme::label(
            ui,
            l.t(
                "只建立新映像檔，不會清空磁碟。",
                "Creates a new image without erasing any disk.",
            ),
        );
    }
}

fn path_row(ui: &mut Ui, l: Lang, field: &mut String, kind: Picker, action: &mut Option<Action>) {
    let (caption, hint) = match kind {
        Picker::SourceWim => (l.t("來源映像", "Source image"), r"D:\Images\Windows.wim"),
        Picker::SaveWim => (l.t("儲存母檔", "Save image"), r"D:\Images\RMA.wim"),
        Picker::ScratchDir => (l.t("暫存資料夾", "Scratch folder"), r"D:\Scratch"),
    };
    ui.horizontal(|ui| {
        ui.allocate_ui(vec2(106., theme::ROW_HEIGHT), |ui| {
            theme::label(ui, caption)
        });
        let w = (ui.available_width() - 96.).max(100.);
        ui.push_id(("rma-path", kind as u8), |ui| {
            ui.add_sized(
                vec2(w, theme::ROW_HEIGHT),
                TextEdit::singleline(field)
                    .hint_text(hint)
                    .desired_width(f32::INFINITY),
            );
        });
        if ui.button(l.t("瀏覽…", "Browse…")).clicked() {
            *action = Some(Action::Rma(Command::Browse(kind)));
        }
    });
}

fn source(ui: &mut Ui, f: &mut Form, disks: &[Disk], l: Lang, action: &mut Option<Action>) {
    section(ui, l.t("02    選擇來源", "02    Windows source"));
    let before = f.source;
    let mut selected = source_name(f, l);
    if let Source::Partition(n, c) = f.source
        && let Some(d) = disks.iter().find(|d| d.disk_number == n)
        && let Some(v) = d.volumes.iter().find(|v| v.drive_letter == Some(c))
    {
        selected.push_str(&format!(
            "  ·  {}  ·  {}  ·  {} {}",
            d.bus_type,
            d.model,
            gib(v.used_bytes),
            l.t("已用", "used")
        ));
    }
    egui::ComboBox::from_id_salt("rma-source")
        .width(ui.available_width().min(600.))
        .selected_text(selected)
        .truncate()
        .show_ui(ui, |ui| {
            let live = disks.iter().any(|d| {
                d.volumes
                    .iter()
                    .any(|v| v.drive_letter == Some('C') && v.accessible && v.is_windows)
            });
            ui.add_enabled_ui(live, |ui| {
                ui.selectable_value(
                    &mut f.source,
                    Source::Live,
                    l.t(
                        "本機運行中 C: · 自動走 VSS 快照",
                        "Running Windows C: · VSS snapshot",
                    ),
                );
            });
            for d in disks {
                for v in &d.volumes {
                    let Some(c) = v.drive_letter else { continue };
                    if c.eq_ignore_ascii_case(&'C') || (v.accessible && !v.is_windows) {
                        continue;
                    }
                    let info = if v.accessible {
                        format!("{} {}", gib(v.used_bytes), l.t("已用", "used"))
                    } else {
                        l.t("無法讀取或已鎖定", "Unreadable or locked").to_owned()
                    };
                    let text = format!(
                        "Disk {}  ·  {c}:  ·  {}  ·  {info}  ·  {}",
                        d.disk_number, d.bus_type, d.model
                    );
                    ui.add_enabled_ui(!d.is_offline && v.is_windows && v.accessible, |ui| {
                        ui.selectable_value(
                            &mut f.source,
                            Source::Partition(d.disk_number, c),
                            text,
                        );
                    });
                }
            }
            if f.mode != Mode::Capture {
                ui.selectable_value(
                    &mut f.source,
                    Source::Wim,
                    l.t("現有 .wim 母檔", "Existing .wim image"),
                );
            }
        });
    if before != f.source {
        f.target = None;
        f.allow_internal = false;
    }
    if f.source == Source::Wim {
        path_row(ui, l, &mut f.image, Picker::SourceWim, action);
        ui.horizontal(|ui| {
            theme::label(ui, l.t("映像索引", "Image index"));
            ui.add(egui::DragValue::new(&mut f.index).range(1..=u32::MAX));
        });
    }
}

fn disk_cells(ui: &Ui, rect: Rect, values: [&str; 6], color: egui::Color32, header: bool) {
    let font = if header {
        FontId::proportional(theme::SECTION_SIZE)
    } else {
        FontId::monospace(theme::DATA_SIZE)
    };
    let mut x = rect.left() + 6.;
    let painter = ui.painter_at(rect);
    let remaining = (rect.width() - 483.).max(70.);
    for (value, width) in
        values
            .iter()
            .zip([77., remaining * 0.57, 72., 99., 76., remaining * 0.43])
    {
        let area = Rect::from_min_max(pos2(x, rect.top()), pos2(x + width - 6., rect.bottom()));
        fitted(&painter, area, value, font.clone(), color);
        x += width;
    }
}

fn targets(ui: &mut Ui, f: &mut Form, disks: &[Disk], l: Lang) {
    if f.mode == Mode::Internal {
        ui.checkbox(
            &mut f.allow_internal,
            l.t(
                "我允許使用內置磁碟作為清空目標",
                "Allow an internal disk to be erased",
            ),
        );
    }
    let mut shown = 0;
    let mut eligible = 0;
    let internal = f.mode == Mode::Internal;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        let row = |ui: &mut Ui| {
            ui.allocate_exact_size(
                vec2(ui.available_width(), theme::ROW_HEIGHT),
                Sense::hover(),
            )
            .0
        };
        let header = row(ui);
        disk_cells(
            ui,
            header,
            [
                l.t("磁碟", "Disk"),
                l.t("型號", "Model"),
                l.t("匯流排", "Bus"),
                l.t("容量", "Capacity"),
                l.t("盤符", "Letters"),
                l.t("序號", "Serial"),
            ],
            TEXT_MUTED,
            true,
        );
        let status =
            |rect: Rect| Rect::from_min_max(pos2(rect.right() - 151., rect.top()), rect.max);
        let font = FontId::proportional(theme::SECTION_SIZE);
        fitted(
            ui.painter(),
            status(header),
            l.t("目標狀態", "Eligibility"),
            font.clone(),
            TEXT_MUTED,
        );
        theme::row(ui, header, false, false);
        for d in disks
            .iter()
            .filter(|d| internal || d.bus_type.eq_ignore_ascii_case("USB"))
        {
            shown += 1;
            let why = f.denial(d, disks, l);
            let allowed = why.is_none();
            if allowed {
                eligible += 1
            }
            let n = d.disk_number;
            let chosen = f.target == Some(n) && allowed;
            let disk = format!("Disk {n}");
            let size = gib(d.size_bytes);
            let roots = letters(d);
            let rect = row(ui);
            let response = ui.interact(
                rect,
                ui.id().with(("rma.target", n, &d.unique_id)),
                if allowed {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let color = if !allowed {
                TEXT_MUTED
            } else if chosen {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            };
            theme::row(ui, rect, allowed && response.hovered(), chosen);
            if allowed {
                crate::shell::focus(ui, &response);
            }
            disk_cells(
                ui,
                rect,
                [
                    &disk,
                    name(&d.model),
                    &d.bus_type,
                    &size,
                    &roots,
                    name(&d.serial),
                ],
                color,
                false,
            );
            let caption = if !allowed {
                l.t("受保護（不可選）", "Protected · locked")
            } else if chosen {
                l.t("已選擇 · 將清空", "Selected · erase")
            } else {
                l.t("可選擇", "Select")
            };
            fitted(
                ui.painter(),
                status(rect),
                caption,
                font.clone(),
                if chosen { WARN } else { color },
            );
            if allowed && response.clicked() {
                f.target = (!chosen).then_some(n);
            }
            response.on_hover_ui(|ui| {
                theme::mono(ui, &format!("{disk} · {} · {size} · {roots}", d.bus_type));
                theme::mono(ui, &d.model);
                theme::mono(ui, name(&d.serial));
                volumes(ui, d, l);
                if let Some(reason) = why {
                    theme::label(ui, reason);
                }
                if !d.protection_notes.is_empty() {
                    theme::divider(ui);
                    theme::section_label(ui, l.t("保護狀態核對", "Protection checks"));
                    for note in &d.protection_notes {
                        theme::label(ui, note);
                    }
                }
            });
        }
    });
    if shown == 0 {
        theme::label(
            ui,
            if f.mode == Mode::Usb {
                l.t("未偵測到外置 USB 磁碟", "No external USB disks detected")
            } else {
                l.t("未偵測到磁碟", "No disks detected")
            },
        );
    } else if eligible == 0 && (f.mode != Mode::Internal || f.allow_internal) {
        theme::label(
            ui,
            l.t(
                "沒有可用目標。將滑鼠停在磁碟列查看原因。",
                "No eligible target. Hover over a disk for details.",
            ),
        );
    }
}

fn destination(ui: &mut Ui, f: &mut Form, disks: &[Disk], l: Lang, action: &mut Option<Action>) {
    let capture = f.mode == Mode::Capture;
    section(
        ui,
        if capture {
            l.t("03    映像與暫存位置", "03    Image and scratch locations")
        } else {
            l.t("03    目標磁碟與選項", "03    Destination and options")
        },
    );
    if !capture {
        targets(ui, f, disks, l);
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            theme::label(ui, l.t("磁碟標籤", "Volume label"));
            ui.add(
                TextEdit::singleline(&mut f.label)
                    .desired_width(124.)
                    .char_limit(32),
            );
            if f.mode == Mode::Usb {
                ui.checkbox(
                    &mut f.offline,
                    l.t(
                        "保護客機內置硬碟 (SanPolicy=4)",
                        "Keep host disks offline (SanPolicy=4)",
                    ),
                );
            } else {
                ui.checkbox(
                    &mut f.restore,
                    l.t(
                        "還原標準 SAN 原則 (SanPolicy=1)",
                        "Restore the default SAN policy (SanPolicy=1)",
                    ),
                );
            }
        });
        ui.horizontal_wrapped(|ui| {
            if f.source != Source::Wim {
                ui.checkbox(
                    &mut f.keep,
                    l.t("複製後保留 .wim 母檔", "Keep the captured .wim"),
                );
            }
            ui.checkbox(
                &mut f.sync,
                l.t(
                    "同步最新版 pc-diag 至目標碟",
                    "Copy this pc-diag to the target",
                ),
            );
        });
        if f.sync {
            theme::notice(
                ui,
                WARN,
                l.t(
                    "將一併複製本機設定、data 內的紀錄及可用的 PawnIO 模組。",
                    "Includes local settings, records in data and available PawnIO modules.",
                ),
            );
        }
    }
    path_row(ui, l, &mut f.scratch, Picker::ScratchDir, action);
    if f.save_wim() {
        path_row(ui, l, &mut f.output, Picker::SaveWim, action);
    }
}

fn confirmation(
    ui: &mut Ui,
    p: &mut Panel,
    l: Lang,
    admin: bool,
    testing: bool,
    action: &mut Option<Action>,
) {
    section(ui, l.t("04    確認與執行", "04    Review and run"));
    let capture = p.form.mode == Mode::Capture;
    let destination = p.form.target_disk(&p.disks);
    let selected = destination.is_some() && !capture;
    ui.label(
        RichText::new(summary(p, l))
            .monospace()
            .size(13.)
            .color(if selected { ERR } else { TEXT_PRIMARY }),
    );
    if !capture {
        if let Some(d) = destination {
            let n = d.disk_number;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(l.t(
                        "執行複製會清空全部分區，包括未分配盤符的磁碟區。",
                        "Cloning erases every partition, including volumes without drive letters.",
                    ))
                    .size(theme::SECTION_SIZE)
                    .color(WARN),
                );
                ui.label(
                    RichText::new(format!(
                        "{}  ·  {}",
                        letters(d),
                        l.t("停留查看磁碟區", "Hover for volumes")
                    ))
                    .size(theme::SECTION_SIZE)
                    .color(theme::TEXT_LINK),
                )
                .on_hover_ui(|ui| volumes(ui, d, l));
            });
            ui.horizontal_wrapped(|ui| {
                theme::label(ui, l.t("手動輸入", "Type"));
                theme::mono(ui, &format!("WIPE DISK {n}"));
                ui.push_id(("rma-confirm", p.confirmation_epoch), |ui| {
                    ui.add(
                        TextEdit::singleline(&mut p.confirmation)
                            .char_limit(64)
                            .desired_width(216.),
                    );
                });
                theme::label(
                    ui,
                    l.t("每次預檢或執行後重設", "Cleared after each check or run"),
                );
            });
        } else {
            theme::label(
                ui,
                l.t(
                    "選定目標後才可輸入清空確認碼。",
                    "Choose a target to enter the erase confirmation.",
                ),
            );
        }
    }
    let ready = p.ready(admin, l);
    if testing {
        theme::notice(
            ui,
            WARN,
            l.t(
                "來源或目標仍在自檢。請到「儲存裝置」更新自檢狀態後再執行。",
                "A selected disk is running a self-test. Refresh its status in Storage first.",
            ),
        );
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                ready.is_ok(),
                Button::new(l.t("僅預檢", "Preflight only")).min_size(vec2(94., 32.)),
            )
            .clicked()
        {
            *action = Some(Action::Rma(Command::Preflight))
        }
        let text = if capture {
            l.t("開始封裝映像", "Capture image")
        } else {
            l.t("開始複製系統", "Start system clone")
        };
        let color = if capture { theme::ACCENT } else { ERR };
        let run = Button::new(RichText::new(text).strong().color(theme::BG_CANVAS))
            .fill(color)
            .min_size(vec2(135., 32.));
        if ui.add_enabled(ready.is_ok() && !testing, run).clicked() {
            *action = Some(Action::Rma(Command::Run));
        }
        if let Err(reason) = ready {
            theme::label(ui, reason);
        }
    });
}

pub(crate) fn show(ui: &mut Ui, s: &mut State) {
    let l = s.lang;
    let running = s.job == Some(Job::Rma);
    let testing = self_test_running(s);
    let idle = !s.busy() && !s.updates.installing();
    let mut action = None;
    let p = &mut s.rma;
    if !p.requested && idle {
        action = Some(Action::Rma(Command::Refresh));
    }
    ui.horizontal_wrapped(|ui| {
        theme::icon(ui, Page::Rma, TEXT_SECONDARY);
        theme::title(ui, l.t("系統複製與遷移", "System cloning and migration"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if running {
                if ui
                    .add_enabled(
                        !s.stopping,
                        Button::new(if s.stopping {
                            l.t("正在安全中止", "Cancelling safely")
                        } else {
                            l.t("安全中止", "Cancel safely")
                        }),
                    )
                    .clicked()
                {
                    action = Some(Action::StopRma);
                }
            } else {
                if ui
                    .add_enabled(idle, Button::new(l.t("重新整理磁碟", "Refresh disks")))
                    .clicked()
                {
                    action = Some(Action::Rma(Command::Refresh));
                }
                if !s.admin
                    && ui
                        .add_enabled(
                            idle && s.sensors.consent_available,
                            Button::new(l.t("以系統管理員身分重開", "Restart as administrator")),
                        )
                        .clicked()
                {
                    action = Some(Action::ElevateRma);
                }
            }
        });
    });
    egui::ScrollArea::vertical()
        .id_salt(("rma", running))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if running {
                progress::running(ui, p, l, s.stopping);
                return;
            }
            if let Some(report) = &p.report {
                progress::finished(ui, p, report, l);
            }
            if p.stale && s.job != Some(Job::RmaSetup) {
                theme::notice(
                    ui,
                    WARN,
                    l.t(
                        "磁碟清單需更新。請重新整理並核對目標。",
                        "Refresh the disk inventory and verify the target again.",
                    ),
                );
            }
            ui.add_enabled_ui(idle && !p.stale, |ui| {
                let before = p.form.clone();
                mode(ui, &mut p.form, l);
                source(ui, &mut p.form, &p.disks, l, &mut action);
                destination(ui, &mut p.form, &p.disks, l, &mut action);
                p.changed(&before);
                confirmation(ui, p, l, s.admin, testing, &mut action);
            });
            ui.add_space(18.);
        });
    if let Some(a) = action {
        s.send(a);
    }
}
