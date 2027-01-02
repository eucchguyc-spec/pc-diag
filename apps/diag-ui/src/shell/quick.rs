//! Page navigation and keyboard equivalents of existing safe toolbar commands.
//! Selecting a page never starts a stress test, self-test, recording or benchmark.
use super::caption;
use crate::{
    state::{Action, Lang, Page, State},
    theme::{self, BLUE, MUTED, TEXT},
};
use eframe::egui::{self, Align, Align2, Context, FontId, Key, Modifiers, RichText, Sense, vec2};

// Keep the established F1 keyboard order independent of sidebar layout.
const QUICK_ORDER: [Page; 15] = [
    Page::Overview,
    Page::Events,
    Page::Timeline,
    Page::Sensors,
    Page::Devices,
    Page::Storage,
    Page::Gpu,
    Page::Platform,
    Page::CpuDiag,
    Page::Ram,
    Page::Session,
    Page::Diff,
    Page::Wireless,
    Page::Rma,
    Page::AiGpu,
];

#[derive(Default)]
pub(crate) struct Navigation {
    history: Vec<Page>,
    cursor: usize,
    visible: bool,
    focus: bool,
    query: String,
    selected: usize,
}

fn terms(page: Page) -> &'static str {
    match page {
        Page::Overview => "summary home diagnostics 首頁 結果",
        Page::Events => "bsod dump restart kernel power 藍畫面 事故 重啟",
        Page::Timeline => "t0 errors updates 時間 事件 更新 安裝",
        Page::Sensors => "hwmonitor pawnio voltage power temperature fan rpm 風扇 溫度 時脈 負載",
        Page::Devices => "pnp usb drivers hotplug 斷連 驅動程式 熱插拔",
        Page::Wireless => {
            "wifi wi-fi wlan bluetooth wireless network ethernet lan dropout watcher ping jitter icmp 無線 有線 網路 失聯哨兵 跳 ping"
        }
        Page::Gpu => "nvidia amd screen vrr hotspot hdr 螢幕 顯示器 顯卡",
        Page::Storage => "smart disk nvme hdd ssd scan benchmark 測速 磁碟 硬碟 掃描",
        Page::Platform => "bios memory vbs hvci tpm valorant vanguard dimm 主板 記憶體 平台與裝置",
        Page::Ram => {
            "ram-test ram-import memory memtest86 xml ddr dram dimm ecc cache trdwr 讀寫 快取 記憶體 匯入"
        }
        Page::CpuDiag => "processor degradation vmin whea windows setup stress 測試 處理器 失穩",
        Page::AiGpu => {
            "ai-gpu llm dx12 fp16 int4 q4 vram pcie matrix pipeline sync burst 推論 熔斷 多卡 矩陣"
        }
        Page::Session => "framerate games performance etw 遊戲 幀率 掉幀",
        Page::Diff => "compare history report json markdown 報告 歷史 比對",
        Page::Rma => "rma clone migration wim dism windows vss 母碟 封裝 遷移 複製",
    }
}

fn destinations(q: &str) -> Vec<Page> {
    let q = q.to_lowercase();
    if q.trim() == "rma" {
        return vec![Page::Rma];
    }
    QUICK_ORDER
        .into_iter()
        .filter(|&p| {
            let hay = format!(
                "{} {} {}",
                caption(p, Lang::Zh),
                caption(p, Lang::En),
                terms(p)
            )
            .to_lowercase();
            q.split_whitespace().all(|word| hay.contains(word))
        })
        .collect()
}

impl Navigation {
    fn observe(&mut self, page: Page) {
        if self.history.get(self.cursor) == Some(&page) {
            return;
        }
        self.history.truncate(self.cursor + 1);
        if self.history.len() == 32 {
            self.history.remove(0);
        }
        self.history.push(page);
        self.cursor = self.history.len() - 1;
    }
    fn step(&mut self, forward: bool) -> Option<Page> {
        let i = if forward {
            self.cursor + 1
        } else {
            self.cursor.checked_sub(1)?
        };
        let target = *self.history.get(i)?;
        self.cursor = i;
        Some(target)
    }
    pub fn open(&mut self) {
        self.visible = true;
        self.focus = true;
        self.query.clear();
        self.selected = 0;
    }
    pub fn visible(&self) -> bool {
        self.visible
    }

    fn move_row(&mut self, n: usize, direction: isize) {
        self.selected = if n == 0 {
            0
        } else {
            (self.selected as isize + direction).rem_euclid(n as isize) as usize
        };
    }
}

// Match exact physical modifiers (including AltGr), and discard repeat events.
// On Windows egui also mirrors Ctrl to the platform-independent command bit.
pub(crate) fn pressed(ctx: &Context, expected: Modifiers, k: Key) -> bool {
    ctx.input_mut(|i| {
        let mut matched = false;
        i.events.retain(|ev| {
            if let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = ev
                && *key == k
                && modifiers.ctrl == expected.ctrl
                && modifiers.alt == expected.alt
                && modifiers.shift == expected.shift
                && !modifiers.mac_cmd
            {
                matched |= !*repeat;
                return false;
            }
            true
        });
        matched
    })
}
pub(crate) fn shortcuts(ctx: &Context, s: &mut State, blocked: bool) {
    s.navigation.observe(s.page);
    if blocked || s.updates.visible || s.picker.is_some() || egui::Popup::is_any_open(ctx) {
        return;
    }
    let key = |modifiers, k| pressed(ctx, modifiers, k);
    if key(Modifiers::NONE, Key::F1) || key(Modifiers::CTRL, Key::P) {
        if s.navigation.visible {
            s.navigation.visible = false;
        } else {
            s.navigation.open();
        }
        return;
    }
    if s.navigation.visible {
        return;
    }
    if matches!(
        s.page,
        Page::Events | Page::Timeline | Page::Diff | Page::Devices | Page::Sensors
    ) && key(Modifiers::CTRL, Key::F)
    {
        crate::find::request(ctx, s.page);
        return;
    }
    if key(Modifiers::ALT, Key::ArrowLeft) {
        if let Some(p) = s.navigation.step(false) {
            s.send(Action::Go(p, None));
        }
    } else if key(Modifiers::ALT, Key::ArrowRight) {
        if let Some(p) = s.navigation.step(true) {
            s.send(Action::Go(p, None));
        }
    } else if !s.busy() {
        if key(Modifiers::NONE, Key::F5) {
            s.send(Action::Refresh);
        } else if s.snapshot.is_some() {
            if key(Modifiers::CTRL | Modifiers::SHIFT, Key::S) {
                s.send(Action::ExportMd);
            } else if key(Modifiers::CTRL, Key::S) {
                s.send(Action::ExportJson);
            }
        }
    }
}

pub(crate) fn panel(ctx: &Context, s: &mut State) {
    let nav = &mut s.navigation;
    if !nav.visible {
        return;
    }
    let lang = s.lang;
    let id = egui::Id::new("navigation.quick");
    let mut chosen = None;
    let mut close = false;
    let response = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .frame(theme::modal_frame())
        .backdrop_color(theme::MODAL_SCRIM)
        .show(ctx, |ui| {
            let size = ctx.content_rect().size();
            ui.set_width((size.x - 90.).clamp(360., 624.));
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(lang.t("快速跳頁", "Go to page"))
                        .size(20.)
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button("Esc").clicked();
                    theme::label(ui, "Ctrl+P   /   F1");
                });
            });
            let pressed = |k| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            let up = pressed(Key::ArrowUp);
            let down = pressed(Key::ArrowDown);
            let enter = pressed(Key::Enter);
            let field = ui.add(
                egui::TextEdit::singleline(&mut nav.query)
                    .hint_text(lang.t(
                        "搜尋頁面或功能，例如 USB、溫度、VRR",
                        "Search pages and features, e.g. USB, temperatures, VRR",
                    ))
                    .char_limit(72)
                    .desired_width(f32::INFINITY),
            );
            let top = nav.focus || field.changed();
            if nav.focus || up || down {
                field.request_focus();
                nav.focus = false;
            }
            if field.changed() {
                nav.selected = 0;
            }
            let items = destinations(&nav.query);
            if up || down {
                nav.move_row(items.len(), if up { -1 } else { 1 });
            }
            if enter {
                chosen = items.get(nav.selected).copied();
            }
            let h = (size.y - 248.).clamp(146., 420.);
            ui.spacing_mut().item_spacing.y = 3.;
            let mut list = egui::ScrollArea::vertical()
                .id_salt("quick.matches")
                .max_height(h)
                .min_scrolled_height(h)
                .auto_shrink([false, false]);
            if top {
                list = list.vertical_scroll_offset(0.);
            }
            list.show(ui, |ui| {
                if items.is_empty() {
                    theme::label(ui, lang.t("沒有符合的頁面", "No matching pages"));
                }
                for (i, &page) in items.iter().enumerate() {
                    let (rect, res) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
                    if res.clicked() {
                        chosen = Some(page);
                    }
                    let selected = nav.selected == i;
                    if selected && (up || down) {
                        res.scroll_to_me(Some(Align::Center));
                    }
                    let paint = ui.painter_at(rect);
                    if selected || res.hovered() {
                        paint.rect_filled(
                            rect,
                            theme::RADIUS_CONTROL,
                            if selected {
                                super::SELECTED
                            } else {
                                theme::HOVER
                            },
                        );
                    }
                    let ink = if selected { TEXT } else { BLUE };
                    theme::glyph(
                        &paint,
                        egui::Rect::from_center_size(
                            rect.left_center() + vec2(18., 0.),
                            vec2(17., 17.),
                        ),
                        theme::Glyph::Page(page),
                        ink,
                    );
                    paint.text(
                        rect.left_center() + vec2(37., 0.),
                        Align2::LEFT_CENTER,
                        caption(page, lang),
                        FontId::proportional(14.5),
                        ink,
                    );
                    if selected || s.page == page {
                        paint.text(
                            rect.right_center() - vec2(13., 0.),
                            Align2::RIGHT_CENTER,
                            if selected {
                                "Enter"
                            } else {
                                lang.t("目前", "Current")
                            },
                            FontId::monospace(12.),
                            MUTED,
                        );
                    }
                    res.on_hover_cursor(egui::CursorIcon::PointingHand);
                }
            });
            ui.add_space(6.);
            ui.separator();
            ui.add_space(3.);
            for row in [
                [
                    ("Alt+← / →", lang.t("上一頁 / 下一頁", "Back / Forward")),
                    ("Ctrl+K", lang.t("代碼快查", "Code lookup")),
                ],
                [
                    ("F5", lang.t("更新快照", "Refresh snapshot")),
                    ("Ctrl+S", "JSON"),
                ],
                [
                    ("↑ ↓  Enter", lang.t("選取頁面", "Select a page")),
                    ("Ctrl+Shift+S", "Markdown"),
                ],
                [
                    ("Ctrl+F", lang.t("頁內搜尋", "Find on page")),
                    ("Esc", lang.t("清除搜尋 / 關閉", "Clear / Close")),
                ],
            ] {
                ui.columns(2, |cols| {
                    for (col, (key, label)) in cols.iter_mut().zip(row) {
                        col.horizontal(|ui| {
                            ui.add_sized(
                                vec2(105., 19.),
                                egui::Label::new(
                                    RichText::new(key).monospace().color(TEXT).size(12.5),
                                )
                                .halign(Align::Min),
                            );
                            ui.label(RichText::new(label).size(12.5).color(MUTED));
                        });
                    }
                });
            }
        });
    if close || response.should_close() || chosen.is_some() {
        nav.visible = false;
        if let Some(page) = chosen {
            s.send(Action::Go(page, None));
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bilingual_aliases_do_not_dispatch_actions() {
        assert_eq!(destinations("USB"), [Page::Devices]);
        for term in [
            "網絡與藍牙",
            "無線",
            "失聯哨兵",
            "Wi-Fi",
            "wifi",
            "bluetooth",
            "WLAN",
            "Ethernet",
            "LAN",
            "跳 Ping",
        ] {
            assert_eq!(destinations(term), [Page::Wireless]);
        }
        assert_eq!(destinations("溫度"), [Page::Sensors]);
        assert_eq!(destinations("cpu vmin"), [Page::CpuDiag]);
        assert_eq!(destinations("平台與裝置"), [Page::Platform]);
        assert_eq!(destinations("平台與韌體"), [Page::Platform]);
        assert_eq!(destinations("MemTest86"), [Page::Ram]);
        assert_eq!(destinations("LLM"), [Page::AiGpu]);
        assert_eq!(destinations("PCIe 矩陣"), [Page::AiGpu]);
        assert_eq!(destinations("RMA"), [Page::Rma]);
        assert_eq!(destinations("WIM"), [Page::Rma]);
        assert_eq!(destinations("ram").first(), Some(&Page::Ram));
        assert_eq!(destinations(""), QUICK_ORDER);
        assert!(destinations("missing phrase").is_empty());
    }
    #[test]
    fn shortcuts_are_exact_one_shot_and_never_run_under_a_modal_or_picker() {
        use crate::state::{Job, PickerPreview};
        use egui::{Event, RawInput};
        let mut s = State {
            snapshot: Some(std::sync::Arc::new(diag_model::SystemSnapshot::new(
                std::time::SystemTime::now().into(),
                14,
                None,
            ))),
            ..Default::default()
        };
        let invoke =
            |s: &mut State, key: Key, modifiers: Modifiers, repeat: bool, blocked: bool| {
                let ctx = Context::default();
                let event = Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat,
                    modifiers,
                };
                // egui derives repeat from the held key set, ignoring the
                // backend's supplied repeat bit. Start one frame earlier.
                if repeat {
                    let _ = ctx.run(
                        RawInput {
                            events: vec![event.clone()],
                            modifiers,
                            ..Default::default()
                        },
                        |_| {},
                    );
                }
                let _ = ctx.run(
                    RawInput {
                        events: vec![event.clone(), event],
                        modifiers,
                        ..Default::default()
                    },
                    |ctx| shortcuts(ctx, s, blocked),
                );
            };
        invoke(&mut s, Key::S, Modifiers::CTRL, false, false);
        assert!(matches!(s.actions.as_slice(), [Action::ExportJson]));
        s.actions.clear();
        invoke(
            &mut s,
            Key::S,
            Modifiers::CTRL | Modifiers::SHIFT,
            false,
            false,
        );
        assert!(matches!(s.actions.pop(), Some(Action::ExportMd)));
        invoke(
            &mut s,
            Key::S,
            Modifiers::CTRL | Modifiers::ALT,
            false,
            false,
        );
        invoke(&mut s, Key::S, Modifiers::CTRL, true, false);
        invoke(&mut s, Key::S, Modifiers::CTRL, false, true);
        s.picker = Some(PickerPreview::Delay(1));
        invoke(&mut s, Key::F5, Modifiers::NONE, false, false);
        s.picker = None;
        s.job = Some(Job::Scan);
        invoke(&mut s, Key::F5, Modifiers::NONE, false, false);
        assert!(s.actions.is_empty());
        invoke(&mut s, Key::P, Modifiers::CTRL, false, false);
        assert!(s.navigation.visible());
        s.navigation.query = "USB".into();
        let ctx = Context::default();
        let enter = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let _ = ctx.run(
            RawInput {
                events: vec![enter],
                ..Default::default()
            },
            |ctx| panel(ctx, &mut s),
        );
        assert!(matches!(
            s.actions.as_slice(),
            [Action::Go(Page::Devices, None)]
        ));
        assert!(!s.navigation.visible());
    }
    #[test]
    fn history_has_no_duplicate_visits_and_drops_unused_forward_branch() {
        let mut nav = Navigation::default();
        for page in [Page::Overview, Page::Events, Page::Events, Page::Timeline] {
            nav.observe(page);
        }
        assert_eq!(nav.step(false), Some(Page::Events));
        nav.observe(Page::Events);
        assert_eq!(nav.step(false), Some(Page::Overview));
        assert_eq!(nav.step(false), None);
        assert_eq!(nav.step(true), Some(Page::Events));
        nav.observe(Page::Platform);
        assert_eq!(nav.step(true), None);
        assert_eq!(nav.step(false), Some(Page::Events));
        for i in 0..120 {
            nav.observe(QUICK_ORDER[i % QUICK_ORDER.len()]);
        }
        assert_eq!(nav.history.len(), 32);
    }
}
