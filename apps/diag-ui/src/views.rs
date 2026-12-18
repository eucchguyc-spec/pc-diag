//! Snapshot presentation only. Device access, report generation and comparison
//! live in diag-core, including for the file selectors on the Diff page.
mod diff;
mod events;
mod graphics;
pub(crate) mod native;
mod overview;
mod platform;
mod sensors;
#[cfg(test)]
mod tests;

use crate::{
    state::{Action, Job, Lang, Page, State},
    theme::{self, AMBER, BLUE, BORDER, GREEN, HOVER, MUTED, RED, TEXT},
};
use diag_model::{DiagnosticTag as Tag, IncidentCategory, Severity, SystemSnapshot};
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Rect, Response, RichText, ScrollArea, Sense, Stroke, Ui,
    pos2, vec2,
};
use std::sync::{Arc, Weak};

#[derive(Default)]
pub struct Views {
    snapshot: Weak<SystemSnapshot>,
    event_capture: Option<(u64, i64, Option<usize>)>,
    events: events::Events,
    diff: diff::Diff,
    overview: overview::Overview,
}

impl Views {
    pub fn show(&mut self, ui: &mut Ui, s: &mut State) {
        if s.page == Page::Diff {
            self.diff.show(ui, s);
            return;
        }
        let l = s.lang;
        let title = match s.page {
            Page::Overview => l.t("系統總覽", "System overview"),
            Page::Events => l.t("系統事件", "Events"),
            Page::Gpu => l.t("顯卡與螢幕", "GPU & Display"),
            Page::Platform => l.t("平台與韌體", "Platform & Firmware"),
            _ => return,
        };
        ui.horizontal(|ui| {
            theme::title(ui, title);
            if let Some(data) = &s.snapshot {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(
                            crate::clock::get(ui)
                                .tagged(data.captured_at_utc, "%Y-%m-%d  %H:%M:%S"),
                        )
                        .monospace()
                        .size(13.)
                        .color(MUTED),
                    );
                    ui.label(
                        RichText::new(l.t("快照時間", "Captured"))
                            .size(13.)
                            .color(MUTED),
                    );
                });
            }
        });
        ui.add_space(8.);
        if s.page == Page::Platform {
            sensors::panel(ui, s);
        }
        let Some(snapshot) = s.snapshot.clone() else {
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(42.);
                    if s.job == Some(Job::Snapshot) {
                        ui.spinner();
                        theme::label(ui, l.t("正在讀取系統資料", "Reading system data"));
                    } else {
                        theme::label(ui, l.t("尚未擷取快照", "No snapshot"));
                        ui.add_enabled_ui(!s.busy(), |ui| {
                            if theme::primary(ui, l.t("擷取快照", "Capture snapshot")).clicked()
                            {
                                s.send(Action::Refresh);
                            }
                        });
                    }
                    ui.add_space(42.);
                });
            });
            return;
        };
        if !Weak::ptr_eq(&self.snapshot, &Arc::downgrade(&snapshot)) {
            self.snapshot = Arc::downgrade(&snapshot);
            let capture = (
                s.snapshot_generation,
                snapshot.captured_at_utc.timestamp_millis(),
                snapshot.events.as_ref().map(|r| r.incidents.len()),
            );
            if self.event_capture != Some(capture) {
                self.event_capture = Some(capture);
                self.events.rebuild(snapshot.events.as_ref());
            }
            self.overview = overview::Overview::from_snapshot(&snapshot);
        }
        match s.page {
            Page::Overview => self.overview.show(ui, s, &snapshot, &mut self.events),
            Page::Events => self.events.show(ui, s, snapshot.events.as_ref()),
            Page::Gpu => graphics::show(ui, l, &snapshot, s.focus.take()),
            Page::Platform => platform::show(ui, l, snapshot.platform.as_ref(), s.focus.take()),
            _ => {}
        }
    }
}

const NA: &str = "—";

fn value<T: std::fmt::Display>(v: Option<T>, suffix: &str) -> String {
    v.map_or_else(|| NA.into(), |n| format!("{n}{suffix}"))
}

fn gib(bytes: u64) -> String {
    let n = bytes as f64 / (1_u64 << 30) as f64;
    if n.fract() == 0. {
        format!("{n:.0} GiB")
    } else {
        format!("{n:.2} GiB")
    }
}

fn state_text(l: Lang, flag: Option<bool>) -> &'static str {
    match flag {
        Some(true) => l.t("開啟", "On"),
        Some(false) => l.t("關閉", "Off"),
        None => NA,
    }
}

fn color(severity: Severity) -> Color32 {
    match severity {
        Severity::Info => BLUE,
        Severity::Warn => AMBER,
        Severity::Fail => RED,
    }
}

fn section(ui: &mut Ui, name: &str) {
    ui.label(RichText::new(name).size(16.).color(TEXT).strong());
}

fn empty(ui: &mut Ui, l: Lang) {
    ui.label(RichText::new(l.t("未取得資料", "Unavailable")).color(MUTED));
}

fn copy(ui: &mut Ui, l: Lang, content: &str) {
    if ui.button(l.t("複製", "Copy")).clicked() {
        ui.ctx().copy_text(content.to_owned());
    }
}

fn tag_text(l: Lang, tag: Tag) -> &'static str {
    match tag {
        Tag::DeviceProblemCode => l.t("裝置問題", "Device problem"),
        Tag::UsbErrorOrDisconnect => l.t("USB 異常", "USB issue"),
        Tag::MissingDeviceDriver => l.t("漏裝驅動", "Missing driver"),
        Tag::CpuComputationError => l.t("運算異常", "Computation error"),
        Tag::CpuThermalLimit => l.t("達溫度上限", "Thermal limit"),
        Tag::OutdatedCpuMicrocode => l.t("舊版微碼", "Older microcode"),
        Tag::WheaHardwareError => l.t("WHEA 異常", "WHEA error"),
        Tag::MediaHealth => l.t("媒體健康", "Media health"),
        Tag::ThrottleActive => l.t("降頻", "Throttling"),
        Tag::SuddenPowerLoss => category(l, IncidentCategory::SuddenPowerLoss),
        Tag::ForcedPowerOff => l.t("強制關機", "Forced power-off"),
        Tag::PowerDropGpuTimeout => category(l, IncidentCategory::PowerDropGpuTimeout),
        Tag::Bsod => l.t("藍畫面", "Stop error"),
        Tag::GpuTdr => l.t("顯卡逾時", "GPU timeout"),
        Tag::StorageResetError => l.t("儲存重設", "Storage reset"),
        Tag::InterfaceLink => l.t("介面連線", "Interface link"),
        Tag::OutputOnIgpu => l.t("內顯輸出", "Integrated output"),
        Tag::RefreshRateMismatch => l.t("更新率差異", "Refresh rate mismatch"),
        Tag::ThermalDeltaHigh => l.t("溫差過大", "High temperature delta"),
        Tag::FanStall => l.t("風扇停轉", "Fan stall"),
        Tag::VramSpillover => l.t("顯示記憶體壓力", "VRAM pressure"),
        Tag::SingleChannel => l.t("單通道", "Single channel"),
        Tag::DimmMismatch => l.t("記憶體規格不同", "DIMM mismatch"),
        Tag::RamBaseClock => l.t("記憶體基準頻率", "RAM base clock"),
        Tag::UsbPnpChurn => l.t("裝置反覆連接", "Repeated reconnects"),
        Tag::DpcSpike => l.t("DPC 尖峰", "DPC spike"),
        Tag::StorageReadStall => l.t("讀取延遲", "Read stall"),
        Tag::SilentTdr => l.t("疑似顯卡逾時", "Possible silent TDR"),
        Tag::MemoryPaging => l.t("記憶體分頁", "Memory paging"),
        Tag::BackgroundContention => l.t("背景程式競爭", "Background contention"),
        Tag::CpuSingleCoreBottleneck => l.t("單核瓶頸", "Single-core limit"),
        Tag::FrameTimeSpike => l.t("幀時間尖峰", "Frame time spike"),
        Tag::LegacyBootMode => l.t("傳統開機", "Legacy boot"),
        Tag::SecureBootOff => l.t("安全開機關閉", "Secure Boot off"),
        Tag::Tpm20Missing => l.t("缺少 TPM 2.0", "TPM 2.0 missing"),
        Tag::HvciOff => l.t("記憶體完整性關閉", "Memory integrity off"),
        Tag::DseOff => l.t("驅動簽章強制關閉", "Driver enforcement off"),
        Tag::TestSigningOn => l.t("測試簽署已開啟", "Test signing on"),
        Tag::KernelDebugOn => l.t("核心偵錯已開啟", "Kernel debugging on"),
        Tag::VanguardServiceBlocked => l.t("Vanguard 服務受阻", "Vanguard service blocked"),
    }
}

fn tags(ui: &mut Ui, l: Lang, tags: &[Tag]) {
    if !tags.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for tag in tags {
                theme::badge(ui, tag_text(l, *tag), AMBER).on_hover_text(format!("{tag:?}"));
            }
        });
    }
}

fn warnings(ui: &mut Ui, l: Lang, items: &[String]) {
    if !items.is_empty() {
        ui.collapsing(
            RichText::new(format!(
                "{}   {}",
                l.t("資料來源警告", "Source warnings"),
                items.len()
            ))
            .color(AMBER),
            |ui| {
                for msg in items {
                    ui.monospace(msg);
                }
            },
        );
    }
}

/// One-line cells share the same proportional column boundaries in headers
/// and body rows. Narrow windows retain the exact text in a hover tooltip.
pub(crate) struct Cell {
    text: String,
    mono: bool,
    right: bool,
    color: Color32,
}

impl Cell {
    pub(crate) fn new(s: impl Into<String>) -> Self {
        Self {
            text: s.into(),
            mono: false,
            right: false,
            color: TEXT,
        }
    }
    pub(crate) fn code(s: impl Into<String>) -> Self {
        Self {
            mono: true,
            ..Self::new(s)
        }
    }
    pub(crate) fn number(s: impl Into<String>) -> Self {
        Self {
            right: true,
            ..Self::code(s)
        }
    }
    pub(crate) fn tint(mut self, c: Color32) -> Self {
        self.color = c;
        self
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Row {
    Header,
    Data,
    Link,
    Selected,
}

pub(crate) fn line<const N: usize>(
    ui: &mut Ui,
    weights: [f32; N],
    cells: [Cell; N],
    height: f32,
    kind: Row,
) -> Response {
    let link = matches!(kind, Row::Link | Row::Selected);
    let (rect, mut response) = ui.allocate_exact_size(
        vec2(ui.available_width(), height),
        if link { Sense::click() } else { Sense::hover() },
    );
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let highlighted = link && (response.hovered() || response.has_focus());
    let fill = match kind {
        Row::Header => Some(HOVER),
        Row::Selected => Some(BLUE.gamma_multiply(0.14)),
        _ if highlighted => Some(HOVER),
        _ => None,
    };
    if let Some(fill) = fill {
        painter.rect_filled(rect, 5, fill);
    }
    if kind == Row::Selected {
        painter.rect_filled(
            Rect::from_min_size(rect.left_top(), vec2(2., height)),
            1,
            BLUE,
        );
    }
    if link {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let unit = rect.width() / weights.iter().sum::<f32>();
    let mut x = rect.left();
    let mut tip = None;
    for (weight, cell) in weights.into_iter().zip(cells) {
        let w = unit * weight;
        let bounds = Rect::from_min_size(pos2(x, rect.top()), vec2(w, height));
        x += w;
        if w <= 14. {
            continue;
        }
        let font = match kind {
            Row::Header => FontId::proportional(12.5),
            _ if cell.mono => FontId::monospace(13.0),
            _ => FontId::proportional(14.0),
        };
        let color = if kind == Row::Header || cell.text == NA {
            MUTED
        } else {
            cell.color
        };
        let mut job = egui::text::LayoutJob::simple_singleline(cell.text, font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(w - 14.);
        let galley = painter.layout_job(job);
        if galley.elided && ui.rect_contains_pointer(bounds) {
            tip = Some(galley.text().to_owned());
        }
        let left = if cell.right {
            bounds.right() - 7. - galley.size().x
        } else {
            bounds.left() + 7.
        };
        painter.galley(
            pos2(left, rect.center().y - galley.size().y * 0.5),
            galley,
            color,
        );
    }
    if let Some(tip) = tip {
        return response.on_hover_text(tip);
    }
    response
}

fn pair(ui: &mut Ui, label: &str, val: impl Into<String>) {
    line(
        ui,
        [40., 60.],
        [Cell::new(label).tint(MUTED), Cell::number(val)],
        23.,
        Row::Data,
    );
}

fn category(l: Lang, c: IncidentCategory) -> &'static str {
    match c {
        // This is the fallback for KP41 without stronger evidence. Keep the
        // original enum in snapshots without inferring a failed power supply.
        IncidentCategory::SuddenPowerLoss => l.t("非正常關機", "Unclean shutdown"),
        IncidentCategory::ForcedPowerOff => l.t("強制關機", "Forced off"),
        IncidentCategory::PowerDropGpuTimeout => {
            l.t("重啟前 GPU / PCIe 事件", "Prior GPU / PCIe event")
        }
        IncidentCategory::Bsod => l.t("藍畫面", "BSOD"),
        IncidentCategory::GpuTdr => "GPU TDR",
        IncidentCategory::WheaHardwareError => "WHEA",
        IncidentCategory::StorageResetError => l.t("儲存錯誤", "Storage"),
    }
}

fn target(ui: &mut Ui, r: &Response, matched: bool) {
    if matched {
        r.scroll_to_me(Some(Align::Center));
        ui.painter().rect_stroke(
            r.rect,
            10,
            Stroke::new(1.0_f32, BLUE),
            egui::StrokeKind::Inside,
        );
    }
}
