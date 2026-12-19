//! Unified monitor. The worker publishes an immutable tree. Search and
//! expansion are local and never modify the history or trigger device I/O.
mod table;
#[cfg(test)]
mod tests;
use crate::{
    sensors::Panel,
    state::{Action, Lang, State},
    theme::{self, AMBER, BLUE, GREEN, Glyph, MUTED, TEXT},
};
use diag_model::{
    PawnioStatus, SensorCategory, SensorSourceTier, UnifiedSensorTreeReport as Report,
};
use eframe::egui::{self, Align, Button, Layout, RichText, Ui, vec2};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Monitor {
    pub interval_ms: u64,
    pub started: bool,
    #[cfg(debug_assertions)]
    recorded: bool,
    source: Option<Arc<Report>>,
    received_at: Option<Instant>,
    filtered: Option<Arc<Report>>,
    query: String,
    missing_only: bool,
    browsing: Expansion,
    searching: Expansion,
    lines: Vec<Line>,
    counts: (usize, usize),
    dirty: bool,
    top: bool,
    copied: Option<Instant>,
    reset: Option<Instant>,
}

type Branch = (String, Option<SensorCategory>);

#[derive(Default)]
struct Expansion {
    all: Option<bool>,
    overrides: BTreeMap<Branch, bool>,
}

impl Expansion {
    fn open(&self, key: &Branch, default: bool) -> bool {
        self.overrides
            .get(key)
            .copied()
            .or(self.all)
            .unwrap_or(default)
    }
}

#[derive(Clone, Copy, Debug)]
enum Line {
    Device(usize, bool),
    Group(usize, usize, bool, bool),
    Reading(usize, usize, usize),
}

impl Monitor {
    #[cfg(debug_assertions)]
    pub fn preview(&mut self, report: Report, query: &str, gpu: bool, recorded: bool) {
        *self = Self {
            recorded,
            source: Some(Arc::new(report)),
            query: query.into(),
            interval_ms: 1000,
            started: true,
            dirty: true,
            top: true,
            ..Default::default()
        };
        if gpu {
            for device in &self.source.as_ref().unwrap().nodes {
                if matches!(
                    device.kind,
                    diag_model::HardwareNodeKind::Motherboard
                        | diag_model::HardwareNodeKind::Cpu
                        | diag_model::HardwareNodeKind::Memory
                ) {
                    self.browsing
                        .overrides
                        .insert((device.id.clone(), None), false);
                }
            }
        }
    }
    pub fn accept(&mut self, mut report: Arc<Report>, panel: &Panel) {
        let current = if panel.pending.is_some() {
            &PawnioStatus::Disabled
        } else {
            &panel.status
        };
        if self
            .source
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(s, &report) && &s.pawnio_status == current)
        {
            return;
        }
        // Repainting, resetting min/max or changing a driver status can
        // republish an old tree. Only a new sample refreshes the live light.
        if self
            .source
            .as_ref()
            .is_none_or(|s| s.sampled_at_utc != report.sampled_at_utc)
        {
            self.received_at = Some(Instant::now());
        }
        if &report.pawnio_status != current {
            // Keep user-mode updates visible even if a previous driver
            // session delivered a late tree during disconnection or rebind.
            Arc::make_mut(&mut report).invalidate_kernel(current.clone());
        }
        self.source = Some(report);
        self.dirty = true;
    }
    pub fn invalidate(&mut self, status: PawnioStatus) {
        self.filtered = None;
        if let Some(tree) = self.source.as_mut() {
            Arc::make_mut(tree).invalidate_kernel(status);
        }
        self.dirty = true;
    }
    #[cfg(test)]
    pub fn sample(&self) -> Option<&Report> {
        self.source.as_deref()
    }

    fn searching(&self) -> bool {
        self.missing_only || !self.query.trim().is_empty()
    }

    fn toggle_missing(&mut self) {
        self.missing_only = !self.missing_only;
        self.search_changed();
    }

    fn delayed(&self, live: bool, now: Instant) -> bool {
        let grace = Duration::from_millis(self.interval_ms.saturating_mul(3).max(3_000));
        live && self
            .received_at
            .is_some_and(|at| now.saturating_duration_since(at) >= grace)
    }
    fn expansion(&mut self) -> &mut Expansion {
        if self.searching() {
            &mut self.searching
        } else {
            &mut self.browsing
        }
    }
    fn changed(&mut self) {
        self.dirty = true;
        self.top = true;
        self.copied = None;
    }

    fn search_changed(&mut self) {
        self.searching = Expansion::default();
        self.changed();
    }

    fn set_all(&mut self, open: bool) {
        *self.expansion() = Expansion {
            all: Some(open),
            ..Default::default()
        };
        self.changed();
    }

    fn rebuild(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.lines.clear();
        self.counts = (0, 0);
        let filtering = self.searching();
        let Some(source) = self.source.as_ref() else {
            return;
        };
        let mut data = if !self.query.trim().is_empty() {
            Arc::new(source.filtered(search_key(&self.query)))
        } else {
            source.clone()
        };
        // Keep the denominator for the current search when showing gaps.
        // Collapsing a group or a recovering sensor must not skew it.
        for g in data.nodes.iter().flat_map(|d| &d.groups) {
            self.counts.0 += g.rows.iter().filter(|r| r.value.is_some()).count();
            self.counts.1 += g.rows.len();
        }
        if self.missing_only {
            Arc::make_mut(&mut data).nodes.retain_mut(|node| {
                node.groups.retain_mut(|group| {
                    group.rows.retain(|r| r.value.is_none());
                    !group.rows.is_empty()
                });
                !node.groups.is_empty()
            });
        }
        let state = if filtering {
            &self.searching
        } else {
            &self.browsing
        };
        for (n, device) in data.nodes.iter().enumerate() {
            let open = state.open(&(device.id.clone(), None), true);
            self.lines.push(Line::Device(n, open));
            for (g, group) in device.groups.iter().enumerate() {
                let live = group.rows.iter().any(|r| r.value.is_some());
                if !open {
                    continue;
                }
                // Empty categories can be opened manually; searches always
                // reveal matching descendants even when their value is absent.
                let expanded = state.open(
                    &(device.id.clone(), Some(group.category)),
                    filtering || live,
                );
                self.lines.push(Line::Group(n, g, expanded, live));
                if expanded {
                    self.lines
                        .extend((0..group.rows.len()).map(|r| Line::Reading(n, g, r)));
                }
            }
        }
        self.filtered = Some(data);
    }

    fn toolbar(&mut self, ui: &mut Ui, l: Lang, panel: &Panel, actions: &mut Vec<Action>) {
        let compact = ui.available_width() < 935.;
        let enabled = self.source.is_some();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            theme::title(ui, l.t("硬體監控", "Sensors"));
            #[cfg(debug_assertions)]
            if self.recorded {
                ui.label(
                    RichText::new(l.t("已擷取", "RECORDED"))
                        .size(12.)
                        .color(AMBER),
                );
            }
            ui.add_space(9.);
            let active = panel.live;
            for (value, name) in [
                (Some(500), "500 ms"),
                (Some(1000), "1 s"),
                (Some(2000), "2 s"),
                (None, l.t("暫停", "Pause")),
            ] {
                if theme::tab(ui, active.then_some(self.interval_ms) == value, name).clicked() {
                    actions.push(Action::SensorPeriod(value));
                }
            }
            if !panel.show_setup
                && panel.can_import()
                && ui
                    .button(l.t("匯入模組 ZIP", "Import module ZIP"))
                    .clicked()
            {
                actions.push(Action::ImportPawnio);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(report) = &self.source {
                    let delayed = self.delayed(active, Instant::now());
                    let mut time = crate::clock::get(ui).tagged(report.sampled_at_utc, "%H:%M:%S");
                    if delayed {
                        time = format!("{} · {time}", l.t("延遲", "Delayed"));
                    }
                    ui.label(RichText::new(time).monospace().size(12.).color(if delayed {
                        AMBER
                    } else {
                        MUTED
                    }));
                    let (rect, _) = ui.allocate_exact_size(vec2(10., 12.), egui::Sense::hover());
                    ui.painter().circle_filled(
                        rect.center(),
                        3.,
                        if active && !delayed { GREEN } else { AMBER },
                    );
                    if ui.available_width() >= 92. || self.missing_only {
                        let gaps = self.counts.1 - self.counts.0;
                        if theme::count_tab(ui, self.missing_only, l.t("缺值", "Missing"), gaps, None)
                            .on_hover_text(l.t(
                                "切換只顯示未有讀數的項目。移至該行可查看原因。項目包括計算值及選配探頭。",
                                "Toggle unavailable rows. Hover a row for evidence. Counts include derived values and optional sensors.",
                            ))
                            .clicked()
                        {
                            self.toggle_missing();
                        }
                    }
                    if ui.available_width() > 126. {
                        ui.add_space(8.);
                        ui.label(
                            RichText::new(format!(
                                "{} / {} {}",
                                self.counts.0,
                                self.counts.1,
                                l.t("有讀數", "available")
                            ))
                            .size(13.)
                            .color(MUTED),
                        );
                    }
                }
            });
        });
        ui.add_space(2.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.spacing_mut().interact_size.y = 30.;
            let button_width = if compact { 90. } else { 116. };
            let reset_width = if compact { 120. } else { 140. };
            let copy_width = if compact { 100. } else { 130. };
            let spare =
                ui.available_width() - 2. * button_width - reset_width - copy_width - 5. * 6.;
            let width = spare.clamp(130., 400.);
            let (icon, _) = ui.allocate_exact_size(vec2(20., 30.), egui::Sense::hover());
            theme::glyph(
                ui.painter(),
                icon.shrink2(vec2(1., 6.)),
                Glyph::Lookup,
                MUTED,
            );
            let clear = !self.query.is_empty();
            let response = ui.add_sized(
                vec2((width - 20. - if clear { 34. } else { 0. }).max(70.), 30.),
                egui::TextEdit::singleline(&mut self.query)
                    .char_limit(120)
                    .hint_text(l.t(
                        "搜尋感測器、分類或硬體",
                        "Find sensor, category or hardware",
                    ))
                    .desired_width(f32::INFINITY),
            );
            crate::find::focus(ui, crate::state::Page::Sensors, &response);
            if response.changed() {
                self.search_changed();
            }
            if clear
                && (ui
                    .add_sized(vec2(28., 30.), Button::new("×"))
                    .on_hover_text(l.t("清除搜尋", "Clear search"))
                    .clicked()
                    || (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape))))
            {
                self.query.clear();
                self.search_changed();
            }
            self.rebuild();
            let visible = self.filtered.as_ref().is_some_and(|r| !r.nodes.is_empty());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button =
                    |ui: &mut Ui, allowed: bool, caption: &str, width: f32, active: bool| {
                        ui.add_enabled(
                            allowed,
                            Button::new(RichText::new(caption).size(13.).color(if active {
                                BLUE
                            } else {
                                TEXT
                            }))
                            .min_size(vec2(width, 30.)),
                        )
                    };
                let copied = recent(self.copied);
                let caption = if copied {
                    l.t("已複製", "Copied")
                } else if compact {
                    l.t("複製報表", "Copy")
                } else {
                    l.t("複製純文字報表", "Copy report")
                };
                if button(ui, visible, caption, copy_width, copied)
                    .on_hover_text(l.t("複製所有符合搜尋條件的讀數", "Copy all matching readings"))
                    .clicked()
                    && let Some(data) = &self.filtered
                {
                    ui.ctx().copy_text(diag_core::sensor_tree_text(data));
                    self.copied = Some(Instant::now());
                    ui.ctx().request_repaint_after(Duration::from_millis(1310));
                }
                if button(
                    ui,
                    visible,
                    l.t("全部摺疊", "Collapse all"),
                    button_width,
                    false,
                )
                .clicked()
                {
                    self.set_all(false);
                }
                if button(
                    ui,
                    visible,
                    l.t("全部展開", "Expand all"),
                    button_width,
                    false,
                )
                .clicked()
                {
                    self.set_all(true);
                }
                let reset = recent(self.reset);
                let caption = if reset {
                    l.t("已重設", "Reset")
                } else {
                    l.t("重設 Min/Max", "Reset Min/Max")
                };
                if button(ui, enabled, caption, reset_width, reset)
                    .on_hover_text(l.t(
                        "全部感測器以當前值重新計算",
                        "Reset all ranges to their current values",
                    ))
                    .clicked()
                {
                    self.reset = Some(Instant::now());
                    ui.ctx().request_repaint_after(Duration::from_millis(1310));
                    actions.push(Action::ResetExtrema);
                }
            });
        });
    }
}

fn recent(start: Option<Instant>) -> bool {
    start.is_some_and(|t| t.elapsed() < Duration::from_millis(1300))
}

fn search_key(text: &str) -> &str {
    match text.trim() {
        "溫度" => "temp",
        "電壓" => "voltage",
        "功耗" => "power",
        "時脈" => "clock",
        "風扇" | "轉速" => "fan",
        "使用率" | "負載" => "utilization",
        "資料" => "Data",
        "記憶體" => "memory",
        "主機板" => "motherboard",
        "磁碟" => "storage",
        "顯卡" => "gpu",
        query => query,
    }
}

fn caption(c: SensorCategory, l: Lang) -> &'static str {
    use SensorCategory::*;
    let zh = match c {
        Voltages => "電壓",
        Temperatures => "溫度",
        Powers => "功耗",
        Fans => "風扇轉速",
        Clocks => "時脈",
        Utilization => "使用率",
        Data => "資料",
    };
    l.t(zh, c.label())
}

fn unavailable(l: Lang) -> &'static str {
    l.t("N/A (需啟用 PawnIO)", "N/A (Needs PawnIO)")
}

pub fn show(ui: &mut Ui, state: &mut State) {
    let view = &mut state.monitor;
    view.rebuild();
    view.toolbar(ui, state.lang, &state.sensors, &mut state.actions);
    view.rebuild();
    ui.add_space(12.);
    table::draw(ui, view, state.lang, state.sensors.live);
}
