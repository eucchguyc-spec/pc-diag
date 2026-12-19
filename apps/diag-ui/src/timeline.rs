//! Unified activity and incident timeline. Presentation is local to the
//! snapshot. Expanding the capture range uses the regular background job.
mod canvas;
mod navigation;
mod table;
#[cfg(test)]
mod tests;

use crate::{
    state::{Action, Lang, Page, State},
    theme::{self, AMBER, BORDER_HAIRLINE, DATA_SIZE, MUTED, RED, TEXT, TEXT_MUTED},
};
use diag_model::{
    SystemSnapshot, TimelineEntry as Entry, TimelineKind as Kind, TimelineLane as Lane,
    UnifiedTimelineReport as Report,
};
use eframe::egui::{self, Align, Color32, Layout, RichText, Ui};
use navigation::{DAY, HOUR, Index, Window};
#[cfg(test)]
use std::sync::Arc;

const N: usize = Lane::ALL.len();
const ACTIVITY: Color32 = MUTED;
const SERVICE: Color32 = theme::DATA_SERIES;

fn lane_label(lane: Lane, l: Lang) -> &'static str {
    match lane {
        Lane::BootPower => l.t("開機 / 電源", "Power/Boot"),
        Lane::UpdateServicing => l.t("更新", "Updates"),
        Lane::DriverService => l.t("驅動 / 服務", "Drivers"),
        Lane::BsodKernel => l.t("核心 / 藍畫面", "BSOD"),
        Lane::GpuDisplay => "GPU",
        Lane::StorageIo => l.t("儲存", "Storage"),
        Lane::WheaPcie => "WHEA",
        Lane::AppCrash => l.t("程式閃退", "App Crash"),
        Lane::UsbPnp => "USB/PnP",
    }
}
fn ms(e: &Entry) -> i64 {
    e.timestamp_utc.timestamp_millis()
}
fn tint(e: &Entry) -> Color32 {
    match e.kind {
        Kind::Error => RED,
        Kind::Warning => AMBER,
        Kind::Activity => {
            if matches!(
                e.lane,
                Lane::UpdateServicing | Lane::DriverService | Lane::UsbPnp
            ) {
                SERVICE
            } else {
                ACTIVITY
            }
        }
    }
}

fn source_label(ui: &mut Ui, e: &Entry) {
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(egui::vec2(6., 12.), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 3., tint(e));
        theme::mono(ui, &e.source);
    });
}

#[derive(Default)]
pub struct Timeline {
    capture: Option<(u64, i64, usize, usize)>,
    hidden: [bool; N],
    compact_lanes: Option<bool>,
    errors: bool,
    index: Index,
    window: Window,
    cluster: usize,
    selected: Option<usize>,
    anchor: Option<usize>,
    scroll: Option<usize>,
    search: crate::find::Search,
    hits: Vec<usize>,
    hit: usize,
    related_request: Option<String>,
}

impl Timeline {
    /// Debug renderer verification uses the existing snapshot and the same
    /// selection path as a canvas click. No artificial events are added.
    #[cfg(debug_assertions)]
    pub(crate) fn inspect_boot(&mut self, report: &Report) {
        let rows = &report.entries;
        if let Some(i) = rows
            .iter()
            .position(|e| e.source == "User32 1074")
            .or_else(|| rows.iter().position(|e| e.lane == Lane::BootPower))
        {
            self.pick(i, true);
            self.window.place(ms(&rows[i]), HOUR);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, s: &mut State) {
        let l = s.lang;
        ui.horizontal_wrapped(|ui| {
            theme::title(ui, l.t("統一時間軸", "Timeline"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (label, color) in [
                    (l.t("錯誤", "Error"), RED),
                    (l.t("警告", "Warning"), AMBER),
                    (l.t("更新 / 驅動", "Update / Driver"), SERVICE),
                    (l.t("活動", "Activity"), ACTIVITY),
                ] {
                    theme::label(ui, label);
                    let (dot, _) =
                        ui.allocate_exact_size(egui::vec2(6., 12.), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3., color);
                    ui.add_space(5.);
                }
            });
        });
        let snapshot = s.snapshot.clone();
        let Some((snap, r)) = snapshot
            .as_ref()
            .and_then(|snap| snap.timeline.as_ref().map(|r| (snap, r)))
        else {
            theme::section().show(ui, |ui| {
                if s.busy() {
                    ui.spinner();
                }
                theme::label(
                    ui,
                    l.t("尚未取得時間軸資料", "No timeline in this snapshot"),
                );
                if ui
                    .add_enabled(!s.busy(), egui::Button::new(l.t("重新擷取", "Refresh")))
                    .clicked()
                {
                    s.send(Action::Refresh);
                }
            });
            return;
        };
        // Metadata merges can replace the Arc without changing this timeline.
        let capture = (
            s.snapshot_generation,
            snap.captured_at_utc.timestamp_millis(),
            r.entries.len(),
            r.clusters.len(),
        );
        if self.capture != Some(capture) {
            self.capture = Some(capture);
            self.window = Window::new(r, snap.captured_at_utc.timestamp_millis());
            self.anchor = None;
            self.selected = None;
            self.scroll = None;
            self.cluster = 0;
            self.rebuild(r);
        }
        if let Some(row) = s.take_link(Page::Timeline) {
            self.search.text.clear();
            self.hits.clear();
            self.reveal_context(r, row);
        }
        theme::group_gap(ui);
        theme::section().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(5., 6.);
            self.controls(ui, s, r);
            self.canvas(ui, l, snap, &r.entries);
            self.footer(ui, l, r);
        });
        theme::group_gap(ui);
        theme::section().show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.table(ui, l, &r.entries);
        });
        if let Some(id) = self.related_request.take() {
            if let Some(idx) = snap
                .events
                .as_ref()
                .and_then(|events| events.incidents.iter().position(|item| item.id == id))
            {
                s.reveal(Page::Events, idx);
            } else {
                s.error = Some(
                    l.t(
                        "此快照缺少對應事故",
                        "Linked incident missing from this snapshot",
                    )
                    .into(),
                );
            }
        }
        if !r.channel_warnings.is_empty() {
            ui.collapsing(
                RichText::new(format!(
                    "{}   {}",
                    l.t("資料來源警告", "Channel warnings"),
                    r.channel_warnings.len()
                ))
                .color(AMBER),
                |ui| {
                    for warning in &r.channel_warnings {
                        theme::mono(ui, warning);
                    }
                },
            );
        }
    }

    fn find_records(&mut self, ui: &mut Ui, l: Lang, report: &Report) {
        ui.horizontal_wrapped(|ui| {
            let compact = *self
                .compact_lanes
                .get_or_insert(ui.ctx().content_rect().height() < 680.);
            let mut next = compact;
            if ui
                .checkbox(&mut next, l.t("隱藏空泳道", "Hide empty lanes"))
                .on_hover_text(l.t(
                    "只隱藏整份記錄中沒有相符項目的泳道，縮放期間保持位置不變。",
                    "Hide lanes empty across this capture. Zooming does not rearrange the lanes.",
                ))
                .changed()
            {
                self.compact_lanes = Some(next);
            }
            let edited = self.search.show(
                ui,
                Page::Timeline,
                l,
                l.t(
                    "搜尋來源、摘要、代碼、#記錄號   Ctrl+F",
                    "Find source, summary, code, #RecordID   Ctrl+F",
                ),
                (ui.available_width() - 263.).clamp(165., 352.),
            );
            if edited {
                self.refresh_hits(report);
            }
            if self.search.text.trim().is_empty() {
                theme::label(
                    ui,
                    l.t("搜尋不會隱藏前後記錄", "Search keeps surrounding entries"),
                );
                return;
            }
            if self.hits.is_empty() {
                theme::label(
                    ui,
                    l.t("目前篩選條件下沒有結果", "No matches with current filters"),
                );
                return;
            }
            theme::mono(ui, &format!("{} / {}", self.hit + 1, self.hits.len()));
            let step = self.search.step;
            let mut navigate = edited;
            if ui
                .small_button(l.t("上一筆", "Previous"))
                .on_hover_text("Shift+Enter")
                .clicked()
                || step < 0
            {
                self.hit = (self.hit + self.hits.len() - 1) % self.hits.len();
                navigate = true;
            }
            if ui
                .small_button(l.t("下一筆", "Next"))
                .on_hover_text("Enter")
                .clicked()
                || step > 0
            {
                self.hit = (self.hit + 1) % self.hits.len();
                navigate = true;
            }
            if ui.link(l.t("定位", "Locate")).clicked() {
                navigate = true;
            }
            if navigate {
                let row = self.hits[self.hit];
                self.window
                    .place(ms(&report.entries[row]), self.window.span.min(HOUR));
                self.pick(row, false);
                self.scroll = Some(row);
            }
        });
    }

    fn controls(&mut self, ui: &mut Ui, s: &mut State, r: &Report) {
        let l = s.lang;
        let mut changed = false;
        ui.scope(|ui| {
            ui.spacing_mut().button_padding.x = 7.;
            ui.horizontal_wrapped(|ui| {
                for (caption, span) in [
                    ("1h", HOUR),
                    ("24h", DAY),
                    ("7d", 7 * DAY),
                    ("14d", 14 * DAY),
                    ("30d", 30 * DAY),
                ] {
                    let fetch = span > i64::from(r.lookback_days) * DAY;
                    let button = ui
                        .add_enabled_ui(!fetch || !s.busy(), |ui| {
                            theme::tab(ui, self.window.span == span, caption)
                        })
                        .inner;
                    if button.clicked() {
                        if fetch {
                            s.days = (span / DAY) as u32;
                            s.send(Action::Refresh);
                        } else {
                            self.window
                                .preset(span, self.anchor.map(|i| ms(&r.entries[i])));
                            self.navigate(&r.entries);
                        }
                    }
                }
                ui.separator();
                for (errors, label) in [
                    (false, l.t("完整記錄", "Full Log")),
                    (true, l.t("錯誤與警告", "Errors & warnings")),
                ] {
                    let button = theme::tab_value(ui, &mut self.errors, errors, label);
                    changed |= button.changed();
                    if errors {
                        button.on_hover_text(l.t("保留錯誤與警告", "Keep errors and warnings"));
                    }
                }
                ui.separator();
                let count = self.index.groups.len();
                if ui
                    .add_enabled(
                        self.cluster > 0,
                        egui::Button::new(l.t("上一群", "Prev Cluster")),
                    )
                    .clicked()
                {
                    self.jump(self.cluster - 1, &r.entries);
                }
                let caption = format!(
                    "{} {} / {count}",
                    l.t("群集", "Cluster"),
                    (self.cluster + 1).min(count)
                );
                if count == 0 {
                    theme::label(ui, &caption);
                } else if ui
                    .link(RichText::new(caption).size(13.))
                    .on_hover_text(l.t("定位目前群集", "Center current cluster"))
                    .clicked()
                {
                    self.jump(self.cluster, &r.entries);
                }
                if ui
                    .add_enabled(
                        self.cluster + 1 < count,
                        egui::Button::new(l.t("下一群", "Next Cluster")),
                    )
                    .clicked()
                {
                    self.jump(self.cluster + 1, &r.entries);
                }
            });
            ui.horizontal_wrapped(|ui| {
                // Lanes are independently toggled. Hollow markers show hidden
                // lanes without turning the row into nine filled buttons.
                ui.spacing_mut().item_spacing.x = 12.;
                let single = self.hidden.iter().filter(|&&off| !off).count() == 1;
                for lane in Lane::ALL {
                    let off = &mut self.hidden[lane as usize];
                    let enabled = *off || !single;
                    let ink = if *off { TEXT_MUTED } else { TEXT };
                    let mut label = egui::text::LayoutJob::default();
                    label.append(
                        lane_label(lane, l),
                        12.,
                        egui::TextFormat::simple(
                            egui::FontId::proportional(theme::SECTION_SIZE),
                            ink,
                        ),
                    );
                    let button = ui
                        .add_enabled(enabled, egui::Button::selectable(!*off, label).frame(false));
                    let dot = button.rect.left_center() + egui::vec2(3., 0.);
                    if *off {
                        ui.painter().circle_stroke(dot, 2.5, (1., TEXT_MUTED));
                    } else {
                        ui.painter().circle_filled(dot, 2.5, MUTED);
                    }
                    if button.hovered() || button.has_focus() {
                        ui.painter().hline(
                            button.rect.x_range(),
                            button.rect.bottom() - 0.5,
                            (1., MUTED),
                        );
                    }
                    if button.clicked() {
                        *off = !*off;
                        changed = true;
                    }
                }
                if self.hidden.contains(&true) && ui.link(l.t("全部", "All")).clicked() {
                    self.hidden.fill(false);
                    changed = true;
                }
            });
        });
        if changed {
            self.rebuild(r);
        }
        self.find_records(ui, l, r);
    }

    fn footer(&mut self, ui: &mut Ui, l: Lang, r: &Report) {
        let rows = &r.entries;
        ui.horizontal_wrapped(|ui| {
            let count = self.index.visible(rows, self.window).len();
            theme::label(
                ui,
                &format!(
                    "{count} / {}  {}",
                    r.entries.len(),
                    l.t("筆記錄", "entries")
                ),
            );
            ui.separator();
            if let Some(i) = self.anchor {
                let stamp =
                    crate::clock::get(ui).tagged(rows[i].timestamp_utc, "%m-%d %H:%M:%S%.3f");
                if ui
                    .link(RichText::new(format!("T0  {stamp}")).monospace())
                    .on_hover_text(l.t("返回錨點", "Jump to anchor"))
                    .clicked()
                {
                    self.reveal_anchor(r, i, self.window.span);
                }
                if ui.button(l.t("清除 T0", "Clear T0")).clicked() {
                    self.anchor = None;
                }
            } else {
                theme::label(
                    ui,
                    l.t(
                        "滾輪縮放   ·   拖曳平移   ·   點選節點設定 T0",
                        "Wheel to zoom   ·   Drag to pan   ·   Select a marker to set T0",
                    ),
                );
            }
            if !r.channel_warnings.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "{}  {}",
                        l.t("來源警告", "Source warnings"),
                        r.channel_warnings.len()
                    ))
                    .color(AMBER)
                    .size(theme::SECTION_SIZE),
                )
                .on_hover_ui(|ui| {
                    ui.set_max_width(360.);
                    for warning in r.channel_warnings.iter().take(6) {
                        theme::label(ui, warning);
                    }
                });
            }
        });
    }
}
