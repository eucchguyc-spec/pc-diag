use super::*;
use crate::state::Lang;
use diag_model::TestCompletionVerdict as Verdict;
use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

pub(crate) fn report(id: u64, verdict: Verdict) -> TestCompletionSummary {
    TestCompletionSummary {
        run_id: id,
        verdict,
        title: "記憶體測試完成".into(),
        finished_at_local: "23:19:58".into(),
        highlights: vec![("完成輪次".into(), "3 / 3".into())],
        duration_secs: 522.4,
        ..Default::default()
    }
}

#[test]
fn popup_and_worker_deduplicate_independently_even_after_dismissal() {
    let mut panel = Panel::default();
    let ctx = Context::default();
    panel.bind(&ctx, &eframe::Frame::_new_kittest());
    let first = report(1, Verdict::Passed);
    let second = report(2, Verdict::CancelledByUser);
    let third = report(3, Verdict::AbortedByGuard);
    panel.accept(first.clone());
    assert!(panel.pending.take().is_some());
    panel.accept(first.clone());
    panel.accept(second.clone());
    assert!(!panel.visible());
    panel.accept(third.clone());
    panel.accept(first.clone());
    assert_eq!(panel.pending.as_ref(), Some(&third));
    let mut signal = panel.signal.lock().unwrap();
    assert!(signal.take_alert(&first).is_some());
    assert!(signal.take_alert(&first).is_none());
    assert!(signal.take_alert(&second).is_none());
    assert!(signal.take_alert(&third).is_some());
    assert!(signal.take_alert(&first).is_none());
}

#[test]
fn live_changes_do_not_replay_a_suppressed_popup() {
    let mut prefs = UiPreferences::default();
    let mut panel = Panel::new(&prefs);
    panel.settings.popup = false;
    panel.settings.sound = true;
    assert!(panel.sync(&mut prefs));
    assert!(
        !prefs.test_complete_popup
            && prefs.test_complete_flash_taskbar
            && prefs.test_complete_sound
    );
    panel.bind(&Context::default(), &eframe::Frame::_new_kittest());
    let s = report(1, Verdict::Failed);
    let (_, _, settings) = panel.signal.lock().unwrap().take_alert(&s).unwrap();
    assert!(settings.flash && settings.sound && !settings.popup);
    panel.accept(s.clone());
    assert!(!panel.visible());
    panel.settings.popup = true;
    assert!(panel.sync(&mut prefs));
    assert!(!panel.sync(&mut prefs));
    panel.accept(s);
    assert!(!panel.visible());
    panel.accept(report(2, Verdict::CompletedWithWarnings));
    assert!(panel.visible());
}

fn frame(ctx: &Context, s: &mut State, events: Vec<Event>) -> egui::FullOutput {
    ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 560.))),
            events,
            ..Default::default()
        },
        |ctx| show(ctx, s),
    )
}

#[test]
fn details_opens_the_right_page_or_storage_subtab_and_closes() {
    for (lang, tab, page) in [
        (Lang::Zh, NavTab::StorageBenchmark, Page::Storage),
        (Lang::En, NavTab::StorageScan, Page::Storage),
        (Lang::Zh, NavTab::AiGpu, Page::AiGpu),
        (Lang::En, NavTab::AiGpu, Page::AiGpu),
        (Lang::Zh, NavTab::Ping, Page::Wireless),
        (Lang::En, NavTab::Ping, Page::Wireless),
    ] {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut s = State {
            lang,
            page: Page::Storage,
            bench_tab: tab == NavTab::StorageScan,
            ..Default::default()
        };
        s.completion.accept(TestCompletionSummary {
            target_tab: tab,
            ..report(1, Verdict::Passed)
        });
        frame(&ctx, &mut s, vec![]);
        let drawn = frame(&ctx, &mut s, vec![]);
        let pos = drawn
            .shapes
            .iter()
            .find_map(|shape| {
                let Shape::Text(t) = &shape.shape else {
                    return None;
                };
                (t.galley.text() == lang.t("查看詳情", "Details"))
                    .then(|| t.pos + t.galley.size() * 0.5)
            })
            .unwrap();
        frame(&ctx, &mut s, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut s,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        assert!(!s.completion.visible());
        // Page changes are dispatched after drawing. This harness only
        // renders the modal, so consume its queued destination explicitly.
        let [Action::Go(target, None)] = s.actions.as_slice() else {
            panic!("missing details navigation");
        };
        assert_eq!(*target, page);
        s.page = *target;
        assert!(at_target(&s, tab));
    }
}

#[test]
fn enter_and_escape_close_without_navigating() {
    for key in [Key::Enter, Key::Escape] {
        let ctx = Context::default();
        let mut s = State::default();
        s.completion
            .accept(report(1, Verdict::CompletedWithWarnings));
        frame(&ctx, &mut s, vec![]);
        frame(
            &ctx,
            &mut s,
            vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(!s.completion.visible() && s.actions.is_empty());
    }
}
