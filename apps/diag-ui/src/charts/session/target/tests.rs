use super::*;
use diag_core::ProcessInfo;
use diag_model::WindowTargetInfo;
fn candidate() -> Candidate {
    let w = game();
    Candidate {
        pid: w.pid,
        title: w.window_title,
        process_name: w.exe_name,
        window_size: (w.width, w.height),
        hwnd_raw: 32,
        ..Default::default()
    }
}
use eframe::egui::{Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Shape};

fn game() -> WindowTargetInfo {
    WindowTargetInfo {
        pid: 14820,
        window_title: "測試遊戲 Arena".into(),
        exe_name: "VALORANT-Win64-Shipping.exe".into(),
        width: 2560,
        height: 1440,
        is_fullscreen_like: true,
        ..Default::default()
    }
}

fn sample() -> State {
    State {
        lang: Lang::En,
        windows: vec![candidate()],
        processes: vec![ProcessInfo {
            pid: 8567,
            name: "audiodg.exe".into(),
        }],
        ..Default::default()
    }
}

#[test]
fn changing_target_preserves_the_completed_recordings_identity() {
    let mut s = sample();
    s.session_config.target_pid = Some(42);
    s.session_config.target_window_title = Some("Arena\n競技場".into());
    s.recording = Some(std::sync::Arc::new(diag_model::SessionReport {
        config: s.session_config.clone(),
        ..Default::default()
    }));
    assert!(previous_settings(&s).is_none());
    s.select_auto();
    for lang in [Lang::En, Lang::Zh] {
        s.lang = lang;
        let line = previous_settings(&s).unwrap();
        assert!(line.contains("PID 42") && line.contains("Arena 競技場"));
        assert!(!line.contains(char::is_control));
        assert!(!line.contains(automatic(lang)));
    }
}

#[test]
fn search_matches_title_executable_and_pid_only_in_the_selected_list() {
    let mut s = sample();
    for query in [
        "",
        "  ",
        "試遊",
        " aREna ",
        "Valorant",
        "ShIpPiNg.EXE",
        "482",
        "14820",
    ] {
        assert_eq!(matches(&s, query), [0], "{query}");
    }
    for query in ["audiodg", "8567", "2560", "explorer"] {
        assert!(matches(&s, query).is_empty(), "{query}");
    }
    s.show_background = true;
    assert!(matches(&s, "aREna").is_empty());
    assert_eq!(matches(&s, "AUDIOdG"), [0]);
    assert_eq!(matches(&s, "856"), [0]);
    assert_eq!(
        metadata(&candidate()),
        "VALORANT-Win64-Shipping.exe · PID 14820 · 2560×1440"
    );
}

// Drive egui alone. The tests inspect queued actions before any native
// worker, input polling or recording is allowed to run.
struct Panel {
    ctx: Context,
    state: State,
    search: String,
}

impl Panel {
    fn new() -> Self {
        let ctx = Context::default();
        theme::install(&ctx);
        Self {
            ctx,
            state: sample(),
            search: String::new(),
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        if self.state.gallery.fixture.is_none() {
            self.state.gallery.fixture = Some(self.state.windows.clone());
        }
        if self.state.show_background && self.state.processes.is_empty() {
            self.state.processes = sample().processes;
        }
        self.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(756., 560.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(740.);
                    super::super::setup(ui, &mut self.state, &mut self.search, &mut None);
                    assert!(
                        ui.min_rect().width() <= 742.,
                        "picker overflow {}",
                        ui.min_rect().width()
                    );
                });
            },
        )
    }

    fn click(&mut self, text: &str) {
        let screen = self.frame(vec![]);
        let pos = point(&screen, text);
        let mouse = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        for input in [Event::PointerMoved(pos), mouse(true), mouse(false)] {
            self.frame(vec![input]);
        }
        self.frame(vec![]);
    }
}

fn point(frame: &FullOutput, label: &str) -> Pos2 {
    let mut labels = vec![];
    for s in &frame.shapes {
        if let Shape::Text(t) = &s.shape {
            let caption = t.galley.text();
            labels.push(caption);
            if caption == label {
                assert!(!t.galley.elided, "Truncated {label}");
                let p = t.pos + vec2(4., 5.);
                assert!(s.clip_rect.contains(p), "{label} outside clip");
                return p;
            }
        }
    }
    panic!("Missing {label:?} in {labels:?}");
}

#[test]
fn recording_countdown_is_distinct_from_selection_and_hud_corners_fit() {
    for lang in [Lang::Zh, Lang::En] {
        let mut p = Panel::new();
        p.state.lang = lang;
        p.state.fps_hud = true;
        p.state.fps_hud_graph_secs = 10;
        p.click(lang.t("波形  10 s", "Graph  10 s"));
        p.click(lang.t("波形  30 s", "Graph  30 s"));
        assert_eq!(p.state.fps_hud_graph_secs, 30);
        p.click(lang.t("右下", "Bottom right"));
        assert_eq!(p.state.fps_hud_corner, 3);
        p.click(lang.t("3 秒後鎖定並錄製", "Record foreground in 3s"));
        assert!(matches!(
            p.state.actions.pop(),
            Some(Action::RecordForeground)
        ));
        p.state.job = Some(crate::state::Job::Session);
        p.state.session_countdown = Some(3);
        p.click(lang.t("取消倒數", "Cancel countdown"));
        assert!(matches!(p.state.actions.pop(), Some(Action::StopSession)));
    }
}

#[test]
fn window_grid_excludes_services_until_checked_and_auto_resets_selection() {
    let mut p = Panel::new();
    p.click(automatic(Lang::En));
    let initial = p.frame(vec![]);
    let title = game().window_title;
    point(&initial, &title);
    assert!(
        initial
            .shapes
            .iter()
            .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains("PID 14820")))
    );
    assert!(
        initial
            .shapes
            .iter()
            .all(|s| !matches!(&s.shape,Shape::Text(t) if t.galley.text().contains("audiodg.exe")))
    );
    p.click(&title);
    assert_eq!(p.state.session_config.target_pid, Some(14820));
    assert_eq!(
        p.state.session_config.target_window_title.as_deref(),
        Some(title.as_str())
    );
    p.state.session_config.validate().unwrap();
    p.click("·  VALORANT-Win64-Shipping.exe (PID 14820)");
    p.click("Show all background processes");
    assert!(p.state.show_background);
    assert!(matches!(
        p.state.actions.as_slice(),
        [Action::ListProcesses]
    ));
    p.click("audiodg.exe  ·  PID 8567");
    assert_eq!(p.state.session_config.target_pid, Some(8567));
    assert_eq!(p.state.session_config.target_window_title, None);
    p.click("audiodg.exe");
    p.click(automatic(Lang::En));
    assert!(p.state.session_config.target_pid.is_none());
    assert!(p.state.target_name.is_none());
}

#[test]
fn picker_controls_show_cancel_and_block_recording_without_overwriting_selection() {
    let mut p = Panel::new();
    let mut selected = game();
    selected.window_title = "超長遊戲標題".repeat(120);
    p.state.select_window(&selected);
    let view = p.frame(vec![]);
    point(&view, "·  VALORANT-Win64-Shipping.exe (PID 14820)");
    p.click("Pick window");
    assert!(matches!(p.state.actions.pop(), Some(Action::PickWindow)));
    p.state.picker = Some(PickerPreview::Click(Some(game())));
    let view = p.frame(vec![]);
    point(&view, "(14820)  ·  Esc to cancel");
    p.click("Change");
    p.click("Lock in 3s");
    p.click("Start recording");
    assert!(p.state.actions.is_empty());
    p.click("Picking…");
    assert!(matches!(p.state.actions.pop(), Some(Action::CancelPicker)));
    p.state.picker = None;
    p.click("Lock in 3s");
    assert!(matches!(
        p.state.actions.pop(),
        Some(Action::PickForeground)
    ));
    for n in (1..=3).rev() {
        p.state.picker = Some(PickerPreview::Delay(n));
        point(&p.frame(vec![]), &format!("{n}s…"));
    }
    p.click("1s…");
    assert!(matches!(p.state.actions.pop(), Some(Action::CancelPicker)));
    assert_eq!(
        p.state.session_config.target_window_title,
        Some(selected.window_title)
    );
}

#[test]
fn search_focus_scroll_and_footer_remain_available_with_many_windows() {
    let mut p = Panel::new();
    p.state.lang = Lang::Zh;
    for pid in 101..201 {
        p.state.windows.push(Candidate {
            hwnd_raw: pid as usize,
            z_order: (pid - 100) as usize,
            title: format!("測試 {pid}"),
            process_name: format!("{pid}.exe"),
            pid,
            ..Default::default()
        });
    }
    p.click(automatic(Lang::Zh));
    let view = p.frame(vec![]);
    point(&view, "顯示所有背景進程");
    point(&view, "搜尋視窗標題、exe 或 PID");
    // The fixed footer must not cover half of a visible window entry.
    for shape in &view.shapes {
        if let Shape::Text(t) = &shape.shape
            && t.galley.text().starts_with("測試 ")
            && shape.clip_rect.contains(t.pos)
        {
            let pid = t
                .galley
                .text()
                .trim_start_matches("測試 ")
                .parse::<u32>()
                .unwrap();
            let item = p.state.windows.iter().find(|w| w.pid == pid).unwrap();
            assert!(
                view.shapes
                    .iter()
                    .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text()==metadata(item)))
            );
        }
    }
    p.frame(vec![Event::Text("200.exe".into())]);
    assert_eq!(p.search, "200.exe");
    p.click("測試 200");
    assert_eq!(p.state.session_config.target_pid, Some(200));
    assert!(p.search.is_empty());
    p.click("·  200.exe (PID 200)");
    point(&p.frame(vec![]), &game().window_title);
}

fn press(key: egui::Key, shift: bool) -> Vec<Event> {
    vec![true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers {
                shift,
                ..Default::default()
            },
        })
        .collect()
}

#[test]
fn modal_keys_commit_only_the_requested_hwnd_or_preserve_selection_on_esc() {
    use egui::Key;
    let mut p = Panel::new();
    for n in 1..8 {
        p.state.windows.push(Candidate {
            z_order: n,
            hwnd_raw: 32 + n,
            pid: 14820,
            title: format!("Sibling {n}"),
            process_name: game().exe_name,
            ..Default::default()
        });
    }
    p.click(automatic(Lang::En));
    p.frame(press(Key::Tab, true));
    assert_eq!(p.state.gallery.focus, 7);
    p.frame(press(Key::Tab, false));
    p.frame(press(Key::ArrowDown, false));
    p.frame(press(Key::ArrowRight, false));
    assert_eq!(p.state.gallery.focus, 4);
    p.frame(press(Key::Enter, false));
    assert!(!p.state.gallery.visible);
    assert_eq!(p.state.target_hwnd, Some(36));
    assert_eq!(
        p.state.session_config.target_window_title.as_deref(),
        Some("Sibling 4")
    );
    p.click("Change");
    p.frame(press(Key::Escape, false));
    assert!(!p.state.gallery.visible);
    assert_eq!(p.state.target_hwnd, Some(36));
    p.click("Change");
    p.frame(press(Key::Enter, false));
    assert_eq!(p.state.target_hwnd, Some(32));
    assert!(p.state.actions.is_empty());
}

#[test]
fn access_denied_surface_uses_pid_only() {
    let mut p = Panel::new();
    p.state.windows[0].process_name.clear();
    p.click(automatic(Lang::En));
    p.frame(press(egui::Key::Enter, false));
    assert_eq!(p.state.session_config.target_pid, Some(14820));
    assert!(p.state.target_name.is_none());
    assert_eq!(
        p.state.session_config.target_window_title.as_deref(),
        Some("測試遊戲 Arena")
    );
    p.state.session_config.validate().unwrap();
}

#[test]
fn minimized_uwp_keeps_child_identity_through_refresh_and_keyboard_selection() {
    let mut p = Panel::new();
    p.state.windows.push(Candidate {
        z_order: 1,
        hwnd_raw: 44,
        pid: 1234,
        host_pid: Some(555),
        process_name: "StoreGame.exe".into(),
        title: "Night".into(),
        is_minimized: true,
        is_uwp_core_window: true,
        window_size: (1440, 900),
        ..Default::default()
    });
    p.click(automatic(Lang::En));
    p.click("Refresh previews");
    let view = p.frame(vec![]);
    point(&view, "Minimized");
    point(&view, "UWP");
    p.frame(press(egui::Key::Tab, false));
    p.frame(press(egui::Key::Enter, false));
    assert_eq!(p.state.session_config.target_pid, Some(1234));
    assert_eq!(p.state.target_name.as_deref(), Some("StoreGame.exe"));
    assert_eq!(p.state.target_hwnd, Some(44));
    p.click("Change");
    point(&p.frame(vec![]), "Locked");
    p.frame(vec![Event::Text("no-such-process".into())]);
    p.frame(press(egui::Key::Enter, false));
    assert!(p.state.gallery.visible);
    p.frame(press(egui::Key::Escape, false));
    assert_eq!(p.state.session_config.target_pid, Some(1234));
}
