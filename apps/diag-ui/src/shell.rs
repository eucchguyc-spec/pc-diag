//! Global navigation and task controls. Actions are dispatched by the controller owner.
use crate::{
    jump::NoticeKind,
    state::{Action, Job, Lang, Page, State},
    theme::{
        self, ACCENT, ACCENT_HOVER, AMBER, BLUE, BORDER, CARD, CONTROL, GREEN, Glyph, HOVER, MUTED,
        OUTLINE, RED, TEXT, glyph,
    },
};
use eframe::egui::{
    self, Align2, Color32, Context, CursorIcon, FontId, Frame, Rect, Response, Sense, SidePanel,
    StrokeKind, TopBottomPanel, Ui, WidgetInfo, WidgetType, pos2, vec2,
};

const SIDEBAR: Color32 = theme::BG_SURFACE;
const SELECTED: Color32 = theme::BG_ACTIVE;
const DIM: Color32 = theme::TEXT_MUTED;
const HEIGHT: f32 = 62.;
mod notifications;
mod quick;
pub(crate) use quick::{Navigation, panel as quick_panel, pressed, shortcuts};
// The first row stands alone. The rail uses the same section boundaries
// as the expanded sidebar, replacing each heading with a short rule.
const SECTIONS: [(&str, &str, &[Page]); 5] = [
    ("", "", &[Page::Overview]),
    (
        "紀錄與比對",
        "LOGS & COMPARISON",
        &[Page::Timeline, Page::Events, Page::Diff],
    ),
    (
        "硬體與系統",
        "HARDWARE & SYSTEM",
        &[
            Page::Sensors,
            Page::Storage,
            Page::Gpu,
            Page::Devices,
            Page::Wireless,
            Page::Platform,
        ],
    ),
    (
        "效能與壓力測試",
        "PERFORMANCE & STRESS",
        &[Page::CpuDiag, Page::Ram, Page::AiGpu, Page::Session],
    ),
    ("RMA 工具", "RMA TOOLS", &[Page::Rma]),
];

#[cfg(test)]
mod tests;

pub fn show(ctx: &Context, state: &mut State) {
    if let Some(NoticeKind::Opened(start)) = state.jump_notice.as_ref().map(|note| note.kind) {
        let left = std::time::Duration::from_secs(12).saturating_sub(start.elapsed());
        if left.is_zero() || state.busy() || state.error.is_some() {
            state.jump_notice = None;
        } else {
            ctx.request_repaint_after(left);
        }
    }
    let width = ctx.content_rect().width();
    let rail = width < 988.;
    let sidebar = if rail {
        62.
    } else if width < 1110. {
        174.
    } else {
        196.
    };
    SidePanel::left("shell.navigation")
        .show_separator_line(false)
        .exact_width(sidebar)
        .resizable(false)
        .frame(Frame::new().fill(SIDEBAR))
        .show(ctx, |ui| navigation(ui, state, rail));
    crate::clock::set(ctx, state.local_time);
    TopBottomPanel::top("shell.header")
        .show_separator_line(false)
        .exact_height(HEIGHT)
        .frame(Frame::new().fill(SIDEBAR))
        .show(ctx, |ui| toolbar(ui, state));
    crate::sensors::guidance(ctx, state);
    if state.busy()
        || state.jump_notice.is_some()
        || state.error.is_some()
        || (!state.busy() && state.saved.is_some())
        || !state.status.is_empty()
    {
        TopBottomPanel::bottom("shell.feedback")
            .exact_height(48.)
            .frame(Frame::new().fill(CARD))
            .show(ctx, |ui| feedback(ui, state));
    }
}

fn caption(page: Page, l: Lang) -> &'static str {
    match page {
        Page::Overview => l.t("總覽", "Overview"),
        Page::Events => l.t("系統事件", "Events"),
        Page::Timeline => l.t("統一時間軸", "Timeline"),
        Page::Sensors => l.t("硬體監控", "Sensors"),
        Page::Devices => l.t("裝置與驅動", "Devices"),
        Page::Wireless => l.t("網絡與藍牙", "Network & BT"),
        Page::CpuDiag => l.t("CPU 縮缸檢測", "CPU stability"),
        Page::Ram => l.t("記憶體測試", "RAM test"),
        Page::AiGpu => l.t("Local AI 顯卡測試", "Local AI GPU"),
        Page::Storage => l.t("儲存裝置", "Storage"),
        Page::Gpu => l.t("顯卡與螢幕", "GPU & Display"),
        Page::Platform => l.t("平台與韌體", "Platform & Firmware"),
        Page::Session => l.t("FPS 錄製", "FPS Session"),
        Page::Diff => l.t("快照比較", "Snapshot Diff"),
        Page::Rma => l.t("系統複製與遷移", "Clone & migrate"),
    }
}

fn navigation(ui: &mut Ui, s: &mut State, rail: bool) {
    let bounds = ui.max_rect();
    let p = ui.painter();
    p.vline(bounds.right() - 0.5, bounds.y_range(), (1., BORDER));
    let brand = pos2(
        if rail {
            bounds.center().x
        } else {
            bounds.left() + 34.
        },
        bounds.top() + HEIGHT * 0.5,
    );
    theme::logo(p, brand);
    let nav_slot = Rect::from_min_max(
        bounds.min + vec2(8., 9.),
        pos2(bounds.right() - 8., bounds.top() + HEIGHT - 9.),
    );
    let nav_link = ui.interact(
        nav_slot,
        ui.id().with("quick-pages"),
        if s.picker.is_none() {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if nav_link.clicked() && s.picker.is_none() {
        s.navigation.open();
    }
    let nav_hover = nav_link.hovered() || nav_link.has_focus();
    nav_link
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(s.lang.t(
            "快速跳頁與快捷鍵  Ctrl+P / F1",
            "Go to page & shortcuts  Ctrl+P / F1",
        ));
    if !rail {
        let hint = Rect::from_center_size(pos2(bounds.right() - 28., brand.y), vec2(30., 22.));
        p.rect_stroke(
            hint,
            4.,
            (1., if nav_hover { BLUE } else { OUTLINE }),
            StrokeKind::Inside,
        );
        p.text(
            hint.center(),
            Align2::CENTER_CENTER,
            "F1",
            FontId::monospace(12.),
            if nav_hover { BLUE } else { MUTED },
        );
    }
    if !rail {
        p.text(
            brand + vec2(26., -1.),
            Align2::LEFT_CENTER,
            "pc-diag",
            FontId::proportional(18.),
            TEXT,
        );
    }
    p.hline(bounds.x_range(), bounds.top() + HEIGHT - 0.5, (1., BORDER));
    let l = s.lang;
    let short = bounds.height() < 705.;
    let mut top = bounds.top() + HEIGHT + if short { 8. } else { 14. };
    let left = bounds.left() + if rail { 10. } else { 12. };
    let w = bounds.width() - 2. * (left - bounds.left());
    let switch_top = bounds.bottom() - if short || rail { 48. } else { 77. };
    // Budget each separator before fitting rows, keeping both footer
    // controls accessible even at the minimum window height.
    let gap = if short { 1. } else { 2. };
    let heading = if rail {
        if short { 12. } else { 20. }
    } else {
        (20. + (bounds.height() - 560.) * 0.065).clamp(20., 42.)
    };
    let rows = SECTIONS
        .iter()
        .map(|(_, _, pages)| pages.len())
        .sum::<usize>();
    let available = switch_top - 42. - top - heading * (SECTIONS.len() - 1) as f32;
    let h = (available / rows as f32 - gap).floor().clamp(20., 34.);
    for (zh, en, pages) in SECTIONS {
        if !zh.is_empty() {
            if rail {
                ui.painter().hline(
                    left + 6. ..=left + w - 6.,
                    top + heading * 0.5,
                    (1., BORDER),
                );
            } else {
                let size = match l {
                    Lang::Zh => 12.5,
                    Lang::En if w < 160. => 10.5,
                    Lang::En => 11.5,
                };
                ui.painter().text(
                    pos2(left + 11., top + heading * 0.63),
                    Align2::LEFT_CENTER,
                    l.t(zh, en),
                    FontId::proportional(size),
                    DIM,
                );
            }
            top += heading;
        }
        for &page in pages {
            let r = Rect::from_min_size(pos2(left, top), vec2(w, h));
            let selected = s.page == page;
            let name = caption(page, l);
            let response = ui
                .interact(r, ui.id().with(page), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, selected, name));
            let fg = if selected || response.hovered() {
                TEXT
            } else {
                MUTED
            };
            let p = ui.painter();
            if selected || response.hovered() {
                p.rect_filled(
                    r,
                    theme::RADIUS_CONTROL,
                    if selected { SELECTED } else { HOVER },
                );
            }
            focus(ui, &response);
            let icon_x = if rail { r.center().x } else { r.left() + 21. };
            glyph(
                p,
                Rect::from_center_size(pos2(icon_x, r.center().y), vec2(18., 18.)),
                Glyph::Page(page),
                fg,
            );
            let abbreviated = !rail
                && page == Page::Platform
                && l == Lang::En
                && p.layout_no_wrap(name.to_owned(), FontId::proportional(13.5), TEXT)
                    .size()
                    .x
                    > w - 49.;
            if !rail {
                p.text(
                    pos2(r.left() + 43., r.center().y),
                    Align2::LEFT_CENTER,
                    if abbreviated { "Platform & FW" } else { name },
                    FontId::proportional(13.5),
                    if selected || response.hovered() {
                        TEXT
                    } else {
                        theme::TEXT_LINK
                    },
                );
            }
            if running_page(s.job) == Some(page) {
                p.circle_filled(
                    pos2(
                        r.right() - if rail { 4. } else { 11. },
                        if rail { r.top() + 6. } else { r.center().y },
                    ),
                    3.5,
                    if s.paused { AMBER } else { GREEN },
                );
            }
            if response.clicked() {
                s.send(Action::Go(page, None));
            }
            if rail || abbreviated {
                response.on_hover_text(name);
            }
            top += h + gap;
        }
    }
    if switch_top > top {
        let area = Rect::from_min_size(pos2(left, switch_top), vec2(w, 34.));
        let zone = area.translate(vec2(0., -39.));
        if zone.top() >= top - 1. {
            crate::clock::selector(ui, zone, s, rail);
        }
        if !short && !rail {
            ui.painter()
                .hline(left..=left + w, zone.top() - 5., (1., BORDER));
        }
        language(ui, area, &mut s.lang, rail);
    }
}

fn language(ui: &mut Ui, area: Rect, lang: &mut Lang, rail: bool) {
    let p = ui.painter();
    let mut next = *lang;
    for (i, (value, name)) in [(Lang::Zh, "繁體中文"), (Lang::En, "English")]
        .into_iter()
        .enumerate()
    {
        let selected = value == *lang;
        if rail && selected {
            continue;
        }
        let width = if rail {
            area.width()
        } else {
            area.width() * 0.5
        };
        let rect = Rect::from_min_size(
            pos2(
                area.left() + if rail { 0. } else { i as f32 * width },
                area.top(),
            ),
            vec2(width, area.height()),
        )
        .shrink(3.);
        let response = ui
            .interact(rect, ui.id().with(("language", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, selected, name));
        if selected || response.hovered() {
            p.rect_filled(
                rect,
                theme::RADIUS_CONTROL,
                if selected { SELECTED } else { HOVER },
            );
        }
        focus(ui, &response);
        let compact = value.t("繁中", "EN");
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            if rail { compact } else { name },
            FontId::proportional(13.),
            if selected || response.hovered() {
                TEXT
            } else {
                MUTED
            },
        );
        if response.clicked() {
            next = value;
        }
        if rail {
            response.on_hover_text(name);
        }
    }
    *lang = next;
}

pub(crate) fn focus(ui: &Ui, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            theme::RADIUS_CONTROL,
            (1., ACCENT),
            StrokeKind::Inside,
        );
    }
}

fn toolbar(ui: &mut Ui, s: &mut State) {
    let r = ui.max_rect().shrink2(vec2(24., 0.));
    ui.painter()
        .hline(ui.max_rect().x_range(), r.bottom() - 0.5, (1., BORDER));
    let center = r.center().y;
    let l = s.lang;
    let mut right = r.right();
    crate::updates::toolbar(ui, s, &mut right, center);
    let small = right - r.left() < 900.;
    let compact = right - r.left() < 605.;
    notifications::button(ui, s, &mut right, center);
    let ready = !s.busy() && s.picker.is_none();
    let export = ready && s.snapshot.is_some();
    for (id, icon, caption, tip, enabled, action) in [
        (
            "md",
            Glyph::Markdown,
            if small { "MD" } else { "Markdown" },
            l.t(
                "匯出 Markdown  Ctrl+Shift+S",
                "Export Markdown  Ctrl+Shift+S",
            ),
            export,
            Action::ExportMd,
        ),
        (
            "json",
            Glyph::Json,
            "JSON",
            l.t("匯出 JSON  Ctrl+S", "Export JSON  Ctrl+S"),
            export,
            Action::ExportJson,
        ),
        (
            "refresh",
            Glyph::Refresh,
            if small {
                l.t("更新", "Refresh")
            } else {
                l.t("更新快照", "Refresh snapshot")
            },
            l.t("更新快照  F5", "Refresh snapshot  F5"),
            ready,
            Action::Refresh,
        ),
    ] {
        let cmd = Tool {
            id,
            icon,
            label: caption,
            tip: if s.picker.is_some() {
                l.t(
                    "請先完成選取視窗或按 Esc 取消",
                    "Finish picking a window or press Esc to cancel",
                )
            } else {
                tip
            },
            enabled,
        };
        let rect = cmd.take_rect(ui, &mut right, center, compact);
        if cmd.show(ui, rect, compact).clicked() && enabled {
            s.send(action);
        }
    }
    let cmd = Tool {
        id: "lookup",
        icon: Glyph::Lookup,
        label: if small {
            "Ctrl+K"
        } else {
            l.t("代碼快查   Ctrl+K", "Code Lookup   Ctrl+K")
        },
        tip: l.t("代碼快查 (Ctrl+K)", "Code Lookup (Ctrl+K)"),
        enabled: true,
    };
    let rect = cmd.take_rect(ui, &mut right, center, compact);
    if cmd.show(ui, rect, compact).clicked() {
        crate::codes::open(ui.ctx(), "", None);
    }
    sensor_switch(ui, s, r.left() + 105., &mut right, center);
    let admin = s.admin;
    let color = if admin { MUTED } else { AMBER };
    let name = if admin { "Admin" } else { "Limited" };
    let badge = Rect::from_min_size(
        pos2(r.left(), center - 13.),
        vec2(if admin { 85. } else { 91. }, 26.),
    );
    let p = ui.painter();
    glyph(
        p,
        Rect::from_center_size(badge.left_center() + vec2(17., 0.), vec2(16., 16.)),
        Glyph::Shield(admin),
        color,
    );
    p.text(
        badge.left_center() + vec2(30., 0.),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(13.5),
        theme::TEXT_LINK,
    );
    ui.interact(badge, ui.id().with("privileges"), Sense::hover())
        .on_hover_text(if admin {
            l.t("系統管理員權限", "Administrator token")
        } else {
            l.t("標準使用者權限", "Standard user token")
        });
    if right - badge.right() > 145. {
        let x = badge.right() + 17.;
        p.vline(x, center - 8. ..=center + 8., (1., OUTLINE));
        if let Some(job) = s.job {
            ui.place(
                Rect::from_center_size(pos2(x + 23., center), vec2(16., 16.)),
                egui::Spinner::new().size(15.).color(BLUE),
            );
            text_in(
                ui,
                Rect::from_min_max(pos2(x + 37., r.top()), pos2(right, r.bottom())),
                job_name(job, l),
                TEXT,
                false,
            );
        } else {
            glyph(
                p,
                Rect::from_center_size(pos2(x + 24., center), vec2(16., 16.)),
                Glyph::Clock,
                MUTED,
            );
            let days = s.snapshot.as_ref().map_or(s.days, |d| d.lookback_days);
            let range = match l {
                Lang::Zh => format!("過去 {days} 日"),
                Lang::En => format!("Last {days} days"),
            };
            p.text(
                pos2(x + 39., center),
                Align2::LEFT_CENTER,
                range,
                FontId::proportional(13.5),
                MUTED,
            );
        }
    }
}

fn sensor_switch(ui: &mut Ui, s: &mut State, left: f32, right: &mut f32, y: f32) {
    let width = (*right - left).clamp(0., 248.);
    if width < 65. {
        return;
    }
    let r = Rect::from_center_size(pos2(*right - width * 0.5, y), vec2(width, 46.));
    *right = r.left() - 8.;
    let panel = &s.sensors;
    let label = s.lang.t("核心感測器 (PawnIO)", "Kernel sensors (PawnIO)");
    let (status, color) = panel.compact_label(s.lang);
    let enabled = panel.can_toggle() && !s.updates.installing();
    let active = panel.status.is_active();
    let response = ui.interact(
        r,
        ui.id().with("pawnio"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, active, label));
    let hovered = enabled && (response.hovered() || response.has_focus());
    let p = ui.painter_at(r);
    if hovered {
        p.rect_filled(r, theme::RADIUS_CONTROL, HOVER);
    }
    focus(ui, &response);
    let toggle = Rect::from_center_size(r.left_center() + vec2(23., 0.), vec2(26., 14.));
    p.rect_filled(
        toggle,
        theme::RADIUS_CONTROL,
        if active { TEXT } else { OUTLINE },
    );
    p.circle_filled(
        toggle.center() + vec2(if active { 6. } else { -6. }, 0.),
        5.,
        if active { theme::BG } else { MUTED },
    );
    let draw = |text: &str, offset: f32, size: f32, ink: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            FontId::proportional(size),
            ink,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(width - 54.);
        let galley = p.layout_job(job);
        p.galley(
            pos2(r.left() + 45., y + offset - galley.size().y * 0.5),
            galley,
            ink,
        );
    };
    draw(if width >= 214. { label } else { "PawnIO" }, -9., 13., TEXT);
    draw(
        &status,
        9.,
        12.,
        if color == RED || color == AMBER {
            color
        } else {
            MUTED
        },
    );
    let clicked = enabled && response.clicked();
    response.on_hover_text(format!("{label}\n{}", panel.label(s.lang).0));
    if clicked {
        s.send(Action::Pawnio(!active));
    }
}

fn job_name(job: Job, l: Lang) -> &'static str {
    match job {
        Job::Snapshot => l.t("擷取快照中", "Capturing snapshot"),
        Job::Scan => l.t("掃描中", "Scanning"),
        Job::Benchmark => l.t("測速中", "Benchmarking"),
        Job::CpuDiag => l.t("CPU 檢測中", "CPU testing"),
        Job::Ram => l.t("RAM 測試中", "RAM testing"),
        Job::AiGpu => l.t("Local AI 顯卡測試", "Local AI GPU"),
        Job::Ping => l.t("跳 Ping 測試", "Ping spikes"),
        Job::Rma => l.t("系統複製與遷移", "Clone & migrate"),
        Job::RmaSetup => l.t("RMA · 準備中", "RMA · Preparing"),
        Job::Session => l.t("錄製中", "Recording"),
        Job::SelfTest => l.t("磁碟自檢", "Self-test"),
        Job::Load => l.t("讀取中", "Loading"),
        Job::Diff => l.t("比較中", "Comparing"),
        Job::Export => l.t("匯出中", "Exporting"),
    }
}

fn text_in(ui: &Ui, rect: Rect, value: &str, color: Color32, mono: bool) {
    if rect.width() <= 0. {
        return;
    }
    let font = if mono {
        FontId::monospace(theme::DATA_SIZE)
    } else {
        FontId::proportional(13.5)
    };
    let painter = ui.painter().with_clip_rect(rect);
    let drawn = painter.text(rect.left_center(), Align2::LEFT_CENTER, value, font, color);
    if drawn.width() > rect.width() {
        ui.interact(rect, ui.id().with("ellipsized"), Sense::hover())
            .on_hover_text(value);
    }
}

struct Tool<'a> {
    id: &'static str,
    icon: Glyph,
    label: &'a str,
    tip: &'a str,
    enabled: bool,
}

impl Tool<'_> {
    fn in_header(&self) -> bool {
        matches!(
            self.icon,
            Glyph::Markdown | Glyph::Json | Glyph::Refresh | Glyph::Lookup
        )
    }

    fn take_rect(&self, ui: &Ui, right: &mut f32, y: f32, compact: bool) -> Rect {
        let width = if compact {
            34.
        } else {
            let galley =
                ui.painter()
                    .layout_no_wrap(self.label.into(), FontId::proportional(14.), TEXT);
            // Share the bell's 36 px across the four tools without squeezing PawnIO.
            galley.size().x.ceil() + if self.in_header() { 38. } else { 47. }
        };
        let height = if self.in_header() { 33. } else { 29. };
        let rect = Rect::from_center_size(pos2(*right - width * 0.5, y), vec2(width, height));
        *right = rect.left() - 8.;
        rect
    }

    fn show(&self, ui: &Ui, r: Rect, compact: bool) -> Response {
        let active = self.enabled;
        let id = ui.id().with(self.id);
        let mut response = ui.interact(
            r,
            id,
            if active {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, active, self.tip));
        if active {
            response = response.on_hover_cursor(CursorIcon::PointingHand);
        }
        let main = matches!(self.icon, Glyph::Refresh);
        let highlight = active && (response.hovered() || response.has_focus());
        let fill = match (main && active, highlight) {
            (true, true) => ACCENT_HOVER,
            (true, false) => ACCENT,
            (false, true) => HOVER,
            (false, false) => CONTROL,
        };
        let ink = if main && active {
            theme::BG_CANVAS
        } else {
            TEXT
        };
        let edge = if main {
            ACCENT_HOVER
        } else if highlight {
            DIM
        } else {
            OUTLINE
        };
        let tint = |c: Color32| if active { c } else { c.gamma_multiply(0.42) };
        let p = ui.painter();
        p.rect_filled(r, theme::RADIUS_CONTROL, tint(fill));
        if !main {
            p.rect_stroke(
                r,
                theme::RADIUS_CONTROL,
                (1., tint(edge)),
                StrokeKind::Inside,
            );
        }
        focus(ui, &response);
        let inset = if self.in_header() { 15. } else { 19. };
        let center = if compact {
            r.center()
        } else {
            r.left_center() + vec2(inset, 0.)
        };
        glyph(
            p,
            Rect::from_center_size(center, vec2(16., 16.)),
            self.icon,
            tint(if main || highlight { ink } else { MUTED }),
        );
        if !compact {
            p.text(
                r.left_center() + vec2(inset + 15., 0.),
                Align2::LEFT_CENTER,
                self.label,
                FontId::proportional(13.),
                tint(ink),
            );
        }
        response.on_hover_text(self.tip)
    }
}

fn running_page(job: Option<Job>) -> Option<Page> {
    match job? {
        Job::CpuDiag => Some(Page::CpuDiag),
        Job::Ram => Some(Page::Ram),
        Job::AiGpu => Some(Page::AiGpu),
        Job::Ping => Some(Page::Wireless),
        Job::Rma | Job::RmaSetup => Some(Page::Rma),
        Job::Scan | Job::Benchmark | Job::SelfTest => Some(Page::Storage),
        Job::Session => Some(Page::Session),
        Job::Diff => Some(Page::Diff),
        _ => None,
    }
}

fn progress(s: &State) -> Option<f32> {
    let pct = match s.job? {
        Job::Snapshot => f64::from(s.completed_modules.count_ones()) / 7.,
        Job::Scan => {
            let scan = s.surface.as_deref()?;
            scan.bytes_processed as f64 / scan.bytes_total.max(1) as f64
        }
        Job::Session => {
            let r = s.recording.as_deref()?;
            r.samples.last()?.offset_ms as f64 / (1000. * f64::from(r.config.duration_secs.max(1)))
        }
        Job::Benchmark => s.bench_progress.as_ref()?.progress_pct / 100.,
        Job::Ram => f64::from(s.ram.progress.as_ref()?.fraction),
        Job::AiGpu => s.ai_gpu.fraction()?,
        Job::Ping => s.ping.fraction()?,
        Job::Rma => f64::from(s.rma.progress.as_ref()?.percent) / 100.,
        Job::CpuDiag => {
            let r = s.cpu.progress.as_deref()?;
            if r.estimated_total_secs == 0 {
                return None;
            }
            r.elapsed_ms as f64 / (1000. * r.estimated_total_secs as f64)
        }
        _ => return None,
    };
    pct.is_finite().then_some(pct.clamp(0., 1.) as f32)
}

fn activity(ui: &mut Ui, s: &mut State, right: &mut f32, y: f32) {
    let Some(page) = running_page(s.job) else {
        return;
    };
    let on_page = page == s.page
        && match s.job {
            Some(Job::Ping) => s.wireless.on_ping(),
            Some(Job::Scan) => !s.bench_tab,
            Some(Job::Benchmark) => s.bench_tab,
            _ => true,
        };
    if on_page {
        return;
    }
    let l = s.lang;
    let stop = match s.job {
        Some(Job::Session) => Some(Action::StopSession),
        Some(Job::Scan) => Some(Action::StopScan),
        Some(Job::Benchmark) => Some(Action::StopBenchmark),
        Some(Job::CpuDiag) => Some(Action::StopCpu),
        Some(Job::Ram) => Some(Action::StopRam),
        Some(Job::AiGpu) => Some(Action::StopAiGpu),
        Some(Job::Ping) => Some(Action::StopPing),
        Some(Job::Rma) => Some(Action::StopRma),
        _ => None,
    };
    if let Some(stop) = stop {
        let button = Tool {
            id: "task.stop",
            icon: Glyph::Close,
            label: l.t("停止", "Stop"),
            tip: l.t("停止目前的工作", "Stop the running task"),
            enabled: !s.stopping,
        };
        let slot = button.take_rect(ui, right, y, false);
        if button.show(ui, slot, false).clicked() && !s.stopping {
            s.send(stop);
        }
    }
    let cmd = Tool {
        id: "task.open",
        icon: Glyph::Page(page),
        label: caption(page, l),
        tip: l.t("返回正在執行的工作", "Return to current task"),
        enabled: true,
    };
    let slot = cmd.take_rect(ui, right, y, false);
    if cmd.show(ui, slot, false).clicked() {
        if page == Page::Storage {
            s.bench_tab = s.job == Some(Job::Benchmark);
        }
        if s.job == Some(Job::Ping) {
            s.wireless.open_ping();
        }
        s.send(Action::Go(page, None));
    }
}

fn feedback(ui: &mut Ui, s: &mut State) {
    let l = s.lang;
    let r = ui.max_rect().shrink2(vec2(20., 0.));
    let y = r.center().y;
    let compact = r.width() < 680.;
    let mut right = r.right();
    let jump = s.jump_notice.is_some();
    let error = s.error.is_some() && !jump;
    if let Some(f) = progress(s) {
        let area = ui.max_rect();
        let color = if s.paused || s.stopping { AMBER } else { BLUE };
        ui.painter()
            .hline(area.x_range(), area.top() + 1., (2., OUTLINE));
        ui.painter().hline(
            area.left()..=area.left() + f * area.width(),
            area.top() + 1.,
            (2., color),
        );
    }
    let can_dismiss = jump || error || !s.busy();
    if can_dismiss {
        let dismiss = Tool {
            id: "dismiss",
            icon: Glyph::Close,
            label: "",
            tip: l.t("關閉", "Dismiss"),
            enabled: true,
        };
        let rect = dismiss.take_rect(ui, &mut right, y, true);
        if dismiss.show(ui, rect, true).clicked() {
            if jump {
                s.jump_notice = None;
            } else if error {
                s.error = None;
            } else {
                s.saved = None;
                s.status.clear();
            }
            return;
        }
    }
    let saved = !jump && !error && !s.busy() && s.saved.is_some();
    if saved {
        let folder = Tool {
            id: "folder",
            icon: Glyph::Folder,
            label: l.t("開啟資料夾", "Open folder"),
            tip: l.t("開啟資料夾", "Open folder"),
            enabled: true,
        };
        let rect = folder.take_rect(ui, &mut right, y, compact);
        if folder.show(ui, rect, compact).clicked() {
            s.send(Action::OpenFolder);
        }
    }
    // Keep active task controls accessible even when a notice is visible.
    activity(ui, s, &mut right, y);
    let (icon, color, message) = if let Some(note) = &s.jump_notice {
        let (icon, color) = match note.kind {
            NoticeKind::Opened(_) => (Glyph::Check, GREEN),
            NoticeKind::Failure => (Glyph::Warning, RED),
            NoticeKind::Fallback => (Glyph::Warning, AMBER),
        };
        (icon, color, note.message.as_str().into())
    } else if let Some(error) = s.error.as_deref() {
        (Glyph::Warning, RED, error.into())
    } else if let Some(path) = s.saved.as_ref().filter(|_| saved) {
        (Glyph::Check, GREEN, path.to_string_lossy())
    } else if s.stopping {
        (Glyph::Clock, AMBER, l.t("正在停止", "Stopping").into())
    } else if let Some(job) = s.job {
        let label = if s.paused {
            l.t("已暫停", "Paused")
        } else {
            job_name(job, l)
        };
        (
            Glyph::Clock,
            BLUE,
            if s.status.is_empty() {
                label.into()
            } else {
                format!("{label}   ·   {}", s.status).into()
            },
        )
    } else {
        (Glyph::Clock, BLUE, s.status.as_str().into())
    };
    if saved || error || jump {
        // One feedback timer, independent of the number of exported reports.
        let id = ui.id().with("last-copy");
        let copied_value = egui::Id::new(message.as_ref());
        let now = ui.input(|i| i.time);
        let copied = ui.data(|d| {
            d.get_temp::<(egui::Id, f64)>(id)
                .is_some_and(|(value, until)| value == copied_value && until > now)
        });
        let label = if copied {
            l.t("已複製", "Copied")
        } else if saved {
            l.t("複製路徑", "Copy path")
        } else {
            l.t("複製", "Copy")
        };
        let copy = Tool {
            id: "copy",
            icon: if copied { Glyph::Check } else { Glyph::Copy },
            label,
            tip: label,
            enabled: true,
        };
        let rect = copy.take_rect(ui, &mut right, y, compact);
        if copy.show(ui, rect, compact).clicked() {
            ui.ctx().copy_text(message.to_string());
            ui.data_mut(|d| d.insert_temp(id, (copied_value, now + 1.5)));
            ui.ctx().request_repaint();
            ui.ctx().request_repaint_after_secs(1.52);
        }
    }
    glyph(
        ui.painter(),
        Rect::from_center_size(pos2(r.left() + 9., y), vec2(17., 17.)),
        icon,
        color,
    );
    text_in(
        ui,
        Rect::from_min_max(pos2(r.left() + 27., r.top()), pos2(right - 5., r.bottom())),
        &message,
        TEXT,
        true,
    );
}
