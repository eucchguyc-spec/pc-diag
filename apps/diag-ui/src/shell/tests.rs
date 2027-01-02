//! Exercise the global controls with real egui hit testing, without a window,
//! elevation request, filesystem access, or diagnostics worker.
use super::*;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput};

fn frame(ctx: &Context, s: &mut State, width: f32, events: Vec<Event>) -> Rect {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 720.))),
        events,
        ..Default::default()
    };
    let mut body = Rect::NOTHING;
    let _ = ctx.run(input, |ctx| {
        show(ctx, s);
        body = ctx.available_rect();
    });
    body
}

fn click(ctx: &Context, s: &mut State, pos: Pos2) {
    frame(ctx, s, 1240., vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            ctx,
            s,
            1240.,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
}

fn sidebar_labels(ctx: &Context, s: &mut State, size: egui::Vec2) -> Vec<(String, Rect)> {
    let mut edge = 0.;
    let frame = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        },
        |ctx| {
            show(ctx, s);
            edge = ctx.available_rect().left();
        },
    );
    frame
        .shapes
        .iter()
        .filter_map(|shape| {
            let egui::Shape::Text(t) = &shape.shape else {
                return None;
            };
            if t.pos.x >= edge || t.pos.y < HEIGHT {
                return None;
            }
            let rect = Rect::from_min_size(t.pos, t.galley.size());
            assert!(
                rect.right() <= edge && rect.bottom() <= size.y,
                "{} exceeds sidebar at {size:?}",
                t.galley.text()
            );
            Some((t.galley.text().to_owned(), rect))
        })
        .collect()
}

#[test]
fn sidebar_has_one_ungrouped_overview_and_four_ordered_sections() {
    let expected = [
        "總覽",
        "紀錄與比對",
        "統一時間軸",
        "系統事件",
        "快照比較",
        "硬體與系統",
        "硬體監控",
        "儲存裝置",
        "顯卡與螢幕",
        "裝置與驅動",
        "網絡與藍牙",
        "平台與韌體",
        "效能與壓力測試",
        "CPU 縮缸檢測",
        "記憶體測試",
        "Local AI 顯卡測試",
        "FPS 錄製",
        "RMA 工具",
        "系統複製與遷移",
    ];
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State::default();
    for size in [
        vec2(988., 560.),
        vec2(1000., 704.),
        vec2(1109., 705.),
        vec2(1240., 720.),
        vec2(1320., 860.),
    ] {
        for lang in [Lang::Zh, Lang::En] {
            s.lang = lang;
            let labels = sidebar_labels(&ctx, &mut s, size);
            let names = labels
                .iter()
                .take(expected.len())
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>();
            if lang == Lang::Zh {
                assert_eq!(names, expected);
            } else {
                assert_eq!(names[0], "Overview");
                assert_eq!(names[1], "LOGS & COMPARISON");
                assert_eq!(names[5], "HARDWARE & SYSTEM");
                assert_eq!(names[10], "Network & BT");
                assert_eq!(names[12], "PERFORMANCE & STRESS");
                assert_eq!(names[15], "Local AI GPU");
                assert_eq!(names[17], "RMA TOOLS");
                assert_eq!(names[18], "Clone & migrate");
            }
            assert!(labels.iter().any(|(n, _)| n == "UTC"));
            for pair in labels[..=expected.len()].windows(2) {
                assert!(pair[0].1.bottom() <= pair[1].1.top(), "{size:?} {pair:?}");
            }
        }
    }
}

#[test]
fn each_sidebar_label_still_opens_its_original_page() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State::default();
    let labels = sidebar_labels(&ctx, &mut s, vec2(1240., 720.));
    let mut pages = std::collections::HashSet::new();
    for &page in SECTIONS.iter().flat_map(|(_, _, p)| p.iter()) {
        assert!(pages.insert(page));
        let (_, r) = labels
            .iter()
            .find(|(label, _)| label == caption(page, Lang::Zh))
            .unwrap();
        click(&ctx, &mut s, r.center());
        assert!(matches!(s.actions.as_slice(),[Action::Go(p,None)] if *p==page));
        s.actions.clear();
    }
    assert_eq!(pages.len(), 15);
}

#[test]
fn minimum_rail_keeps_wireless_last_page_and_footer_accessible() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State::default();
    let draw = |s: &mut State, events| {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 560.))),
                events,
                ..Default::default()
            },
            |ctx| show(ctx, s),
        );
    };
    let tap = |s: &mut State, y| {
        let pos = pos2(31., y);
        draw(s, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                s,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
    };
    draw(&mut s, vec![]);
    for (y, page) in [
        (289., Page::Wireless),
        (393., Page::AiGpu),
        (416., Page::Session),
        (451., Page::Rma),
    ] {
        tap(&mut s, y);
        assert!(matches!(s.actions.as_slice(),[Action::Go(target,None)] if *target==page));
        s.actions.clear();
    }
    let clock = s.local_time;
    tap(&mut s, 490.);
    assert_ne!(s.local_time, clock);
    tap(&mut s, 529.);
    assert_eq!(s.lang, Lang::En);
    assert!(s.actions.is_empty());
}

#[test]
fn sensor_toggle_locks_during_transitions_but_anti_cheat_is_advisory() {
    use diag_model::PawnioStatus;
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State::default();
    for lang in [Lang::Zh, Lang::En] {
        s.lang = lang;
        s.sensors
            .transition(PawnioStatus::Disabled, &mut s.snapshot);
        click(&ctx, &mut s, pos2(574., 31.));
        assert!(matches!(s.actions.as_slice(), [Action::Pawnio(true)]));
        s.actions.clear();
        s.sensors.pending = Some(true);
        click(&ctx, &mut s, pos2(574., 31.));
        assert!(s.actions.is_empty());
        s.sensors
            .transition(PawnioStatus::ActiveManaged, &mut s.snapshot);
        click(&ctx, &mut s, pos2(574., 31.));
        assert!(matches!(s.actions.as_slice(), [Action::Pawnio(false)]));
        s.actions.clear();
        s.sensors
            .transition(PawnioStatus::Disabled, &mut s.snapshot);
        s.sensors.advisory.detected_anti_cheats = vec!["vgk".into()];
        click(&ctx, &mut s, pos2(574., 31.));
        assert!(matches!(s.actions.pop(), Some(Action::Pawnio(true))));
        s.sensors.consent = Some(crate::sensors::Consent::Install);
        click(&ctx, &mut s, pos2(574., 31.));
        assert!(s.actions.is_empty());
        s.sensors.consent = None;
    }
}

#[test]
fn resizing_between_sidebar_and_rail_leaves_body_accessible() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State::default();
    for (width, left) in [(1240., 196.), (1000., 174.), (920., 62.), (1240., 196.)] {
        let r = frame(&ctx, &mut s, width, vec![]);
        assert_eq!(r.top(), HEIGHT);
        assert_eq!(r.left(), left);
        assert!(r.width() > 800.);
    }
    s.error = Some("test".into());
    let r = frame(&ctx, &mut s, 1240., vec![]);
    assert_eq!(r.bottom(), 672.);
    click(&ctx, &mut s, pos2(1203., 696.));
    assert!(s.error.is_none());
}

#[test]
fn jump_notice_dismissal_preserves_the_previous_feedback_and_running_job() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        jump_notice: Some(crate::jump::Notice::failure("Missing\r\nfile".into())),
        job: Some(Job::Session),
        status: "Recording".into(),
        error: Some("Snapshot warning".into()),
        saved: Some("report.md".into()),
        ..Default::default()
    };
    assert!(
        !s.jump_notice
            .as_ref()
            .unwrap()
            .message
            .contains(['\n', '\r'])
    );
    frame(&ctx, &mut s, 1240., vec![]);
    click(&ctx, &mut s, pos2(1203., 696.));
    assert!(s.jump_notice.is_none());
    assert_eq!(s.status, "Recording");
    assert_eq!(s.job, Some(Job::Session));
    assert_eq!(s.error.as_deref(), Some("Snapshot warning"));
    assert_eq!(s.saved, Some("report.md".into()));
}

#[test]
fn language_and_navigation_stay_available_during_recording() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        job: Some(Job::Session),
        lang: Lang::Zh,
        ..Default::default()
    };
    click(&ctx, &mut s, pos2(148., 660.));
    assert_eq!(s.lang, Lang::En);
    let labels = sidebar_labels(&ctx, &mut s, vec2(1240., 720.));
    let (_, events) = labels.iter().find(|(name, _)| name == "Events").unwrap();
    click(&ctx, &mut s, events.center());
    assert!(matches!(
        s.actions.as_slice(),
        [Action::Go(Page::Events, None)]
    ));
}

#[test]
fn task_progress_and_navigation_remain_usable_with_a_notice() {
    let mut s = State {
        lang: Lang::En,
        job: Some(Job::Benchmark),
        page: Page::Overview,
        bench_progress: Some(Box::new(diag_model::BenchProgress {
            progress_pct: 63.,
            ..Default::default()
        })),
        error: Some("No event channel".into()),
        ..Default::default()
    };
    assert_eq!(progress(&s), Some(0.63));
    let ctx = Context::default();
    theme::install(&ctx);
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1240., 720.))),
        ..Default::default()
    };
    let frame = ctx.run(input, |ctx| show(ctx, &mut s));
    let point = |label: &str| {
        frame
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(t) = &shape.shape
                    && t.galley.text() == label
                    && t.pos.y > 675.
                {
                    Some(t.pos + t.galley.size() * 0.5)
                } else {
                    None
                }
            })
            .unwrap()
    };
    click(&ctx, &mut s, point("Storage"));
    assert!(s.bench_tab);
    assert!(matches!(
        s.actions.pop(),
        Some(Action::Go(Page::Storage, None))
    ));
    click(&ctx, &mut s, point("Stop"));
    assert!(matches!(s.actions.pop(), Some(Action::StopBenchmark)));
    assert!(s.error.is_some());
}

#[test]
fn ai_job_stays_reachable_behind_a_long_hardware_notice() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        job: Some(Job::AiGpu),
        page: Page::Overview,
        status: "Driver status ".repeat(128),
        ..Default::default()
    };
    s.ai_gpu.progress = Some(Box::new(diag_model::AiGpuReport {
        compute_secs: 90.,
        ..Default::default()
    }));
    assert_eq!(progress(&s), Some(0.5));
    let frame = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1240., 720.))),
            ..Default::default()
        },
        |ctx| show(ctx, &mut s),
    );
    let point = |name: &str| {
        frame
            .shapes
            .iter()
            .find_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                (t.pos.y > 675. && t.galley.text() == name).then(|| t.pos + t.galley.size() * 0.5)
            })
            .unwrap_or_else(|| panic!("Missing {name} in task bar"))
    };
    click(&ctx, &mut s, point("Local AI GPU"));
    assert!(matches!(
        s.actions.pop(),
        Some(Action::Go(Page::AiGpu, None))
    ));
    click(&ctx, &mut s, point("Stop"));
    assert!(matches!(s.actions.pop(), Some(Action::StopAiGpu)));
}

#[test]
fn ping_controls_remain_reachable_from_inspection_in_the_same_page() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        job: Some(Job::Ping),
        page: Page::Wireless,
        ..Default::default()
    };
    assert!(!s.wireless.on_ping());
    let frame = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1240., 720.))),
            ..Default::default()
        },
        |ctx| show(ctx, &mut s),
    );
    let point = |name: &str| {
        frame
            .shapes
            .iter()
            .find_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                (t.pos.y > 675. && t.galley.text() == name).then(|| t.pos + t.galley.size() * 0.5)
            })
            .unwrap_or_else(|| panic!("Missing {name} in task bar"))
    };
    click(&ctx, &mut s, point("Stop"));
    assert!(matches!(s.actions.pop(), Some(Action::StopPing)));
    click(&ctx, &mut s, point("Network & BT"));
    assert!(matches!(
        s.actions.pop(),
        Some(Action::Go(Page::Wireless, None))
    ));
    assert!(s.wireless.on_ping());
}

#[test]
fn clock_has_an_independent_hit_target() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        ..Default::default()
    };
    frame(&ctx, &mut s, 1240., vec![]);
    click(&ctx, &mut s, pos2(48., 620.));
    assert!(s.local_time);
    assert_eq!(s.lang, Lang::En);
    click(&ctx, &mut s, pos2(144., 620.));
    assert!(!s.local_time);
    assert!(s.actions.is_empty());
}
#[test]
fn exports_require_a_snapshot_and_refresh_cannot_start_two_tasks() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        ..Default::default()
    };
    let out = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1240., 720.))),
            ..Default::default()
        },
        |ctx| show(ctx, &mut s),
    );
    let target = |label: &str| {
        out.shapes
            .iter()
            .find_map(|item| {
                if let egui::Shape::Text(t) = &item.shape
                    && t.galley.text() == label
                {
                    return Some(t.pos + t.galley.size() * 0.5);
                }
                None
            })
            .unwrap_or_else(|| panic!("Missing toolbar button {label}"))
    };
    click(&ctx, &mut s, target("Markdown"));
    assert!(s.actions.is_empty());
    s.job = Some(Job::Snapshot);
    click(&ctx, &mut s, target("Refresh snapshot"));
    assert!(s.actions.is_empty());
    s.job = None;
    click(&ctx, &mut s, target("Refresh snapshot"));
    assert!(matches!(s.actions.as_slice(), [Action::Refresh]));
}
