use super::{Lang, Panel, RmaCloneProgress, RmaCloneReport, form::gib};
use crate::theme::{self, ERR, TEXT_PRIMARY, TEXT_SECONDARY, WARN};
use eframe::egui::{self, RichText, Ui};

fn duration(s: u64) -> String {
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn stage_name(l: Lang, v: &RmaCloneProgress) -> &str {
    if l == Lang::Zh && !v.stage_name.is_empty() {
        return &v.stage_name;
    }
    match v.stage {
        1 => l.t("來源與快照", "Source and VSS"),
        2 => l.t("取得映像", "Capture or select image"),
        3 => l.t("建立 GPT 與格式化", "Partition and format"),
        4 => l.t("套用映像", "Apply Windows image"),
        5 => l.t("建立 UEFI 引導", "Write UEFI boot files"),
        6 => l.t("修正離線系統", "Patch offline Windows"),
        7 => l.t("清理與驗收", "Cleanup and verification"),
        _ => l.t("安全預檢", "Preflight"),
    }
}

pub(crate) fn summary(l: Lang, v: &RmaCloneProgress) -> String {
    let pct = if v.percent.is_finite() {
        format!("{:.1}%", v.percent.clamp(0., 100.))
    } else {
        "—".into()
    };
    format!(
        "{} / 7  ·  {}  ·  {pct}  ·  {}",
        v.stage,
        stage_name(l, v),
        duration(v.elapsed_secs)
    )
}

fn log(ui: &mut Ui, p: &Panel, l: Lang) {
    ui.collapsing(
        l.t(
            "執行紀錄 · DISM / bcdboot",
            "Operation log · DISM / bcdboot",
        ),
        |ui| {
            egui::ScrollArea::vertical()
                .id_salt("rma-log")
                .max_height(210.)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for entry in &p.log {
                        ui.label(
                            RichText::new(entry)
                                .monospace()
                                .size(theme::DATA_SIZE)
                                .color(TEXT_SECONDARY),
                        );
                    }
                });
        },
    );
}

pub(super) fn running(ui: &mut Ui, p: &Panel, l: Lang, stopping: bool) {
    theme::group_gap(ui);
    theme::mono(ui, &p.running_summary);
    theme::divider(ui);
    if stopping {
        theme::notice(ui,WARN,l.t("正在等待安全中止及清理，請勿拔除磁碟。清空後無法復原原有分區。","Waiting for cancellation and cleanup. Leave disks connected. Erased partitions cannot be restored."));
    } else {
        theme::label(
            ui,
            l.t(
                "執行中請保持來源和目標磁碟連接。",
                "Leave the source and target connected until cleanup finishes.",
            ),
        );
    }
    if let Some(v) = &p.progress {
        ui.label(
            RichText::new(summary(l, v))
                .monospace()
                .size(15.)
                .color(TEXT_PRIMARY),
        );
        if v.percent.is_finite() {
            ui.add(
                egui::ProgressBar::new((v.percent / 100.).clamp(0., 1.))
                    .desired_width(ui.available_width())
                    .desired_height(5.)
                    .fill(theme::DATA_SERIES),
            );
        }
    } else {
        ui.horizontal(|ui| {
            ui.spinner();
            theme::label(ui, l.t("正在準備安全預檢", "Preparing preflight"));
        });
    }
    if let Some(last) = p.log.back() {
        theme::mono(ui, last);
    }
    log(ui, p, l);
}

pub(super) fn finished(ui: &mut Ui, p: &Panel, r: &RmaCloneReport, l: Lang) {
    theme::group_gap(ui);
    let status = match (r.success, r.cancelled, r.dry_run) {
        (_, true, _) => l.t("已中止", "Cancelled"),
        (true, _, true) => l.t(
            "預檢通過 · 未執行複製",
            "Preflight passed · no clone performed",
        ),
        (false, _, true) => l.t("預檢未通過", "Preflight blocked"),
        (true, _, false) => l.t("工作完成", "Completed"),
        _ => l.t("工作失敗", "Failed"),
    };
    ui.horizontal_wrapped(|ui| {
        let color = if r.cancelled {
            WARN
        } else if !r.success {
            ERR
        } else {
            TEXT_PRIMARY
        };
        ui.label(RichText::new(status).strong().color(color));
        theme::mono(ui, &duration(r.elapsed_secs));
        if let Some(n) = r.target_disk_number {
            theme::mono(ui, &format!("Disk {n}"));
        }
    });
    if !p.running_summary.is_empty() {
        theme::label(ui, &p.running_summary);
    }
    if !r.message.is_empty() && (r.blockers.is_empty() || r.target_modified) {
        theme::mono(ui, &r.message);
    }
    if !r.success && r.target_modified {
        theme::notice(
            ui,
            ERR,
            l.t(
                "目標磁碟已修改，原有分區不會自動還原。請確認清理狀態。",
                "Target modified. Original partitions are not restored. Check cleanup results.",
            ),
        );
    }
    for failure in &r.blockers {
        theme::notice(ui, ERR, failure);
    }
    ui.horizontal_wrapped(|ui| {
        for (k, v) in [
            (l.t("來源已用", "Source used"), r.source_used_bytes),
            (l.t("目標至少", "Minimum target"), r.target_required_bytes),
            (l.t("暫存至少", "Minimum scratch"), r.scratch_required_bytes),
            (l.t("暫存可用", "Scratch free"), r.scratch_free_bytes),
        ] {
            if let Some(n) = v {
                theme::label(ui, k);
                theme::mono(ui, &gib(n));
            }
        }
        if !r.temporary_letters.is_empty() {
            theme::label(ui, l.t("臨時盤符", "Temporary letters"));
            theme::mono(
                ui,
                &r.temporary_letters
                    .iter()
                    .map(|c| format!("{c}:"))
                    .collect::<Vec<_>>()
                    .join("  "),
            );
        }
    });
    if let Some(path) = &r.wim_path {
        theme::mono(ui, &format!("WIM  {}", path.display()));
    }
    if !r.dry_run {
        ui.horizontal_wrapped(|ui| {
            for (key, ok) in [
                ("ntoskrnl.exe", r.kernel_verified),
                ("EFI · BCD", r.bcd_verified),
                (l.t("Hive 卸載", "Hive released"), r.hive_unloaded),
                (l.t("EFI 盤符釋放", "EFI unmounted"), r.efi_unmounted),
                (l.t("VSS 清理", "VSS released"), r.vss_released),
            ] {
                if ok {
                    theme::mono(ui, &format!("{key} ✓"));
                }
            }
        });
    }
    if !r.registry_plan.is_empty() {
        ui.collapsing(
            l.t("離線登錄檔修正計畫", "Offline registry plan"),
            |ui| {
                for patch in &r.registry_plan {
                    theme::mono(
                        ui,
                        &format!("{}\\{} = {}", patch.key, patch.name, patch.value),
                    );
                }
            },
        );
    }
    log(ui, p, l);
    theme::divider(ui);
}
