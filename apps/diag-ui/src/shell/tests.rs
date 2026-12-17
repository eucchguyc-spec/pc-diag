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

#[test]
fn sensor_toggle_locks_during_transitions_and_blocked_services() {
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
        s.sensors.transition(
            PawnioStatus::BlockedByAntiCheat {
                detected: vec!["vgk".into()],
            },
            &mut s.snapshot,
        );
        click(&ctx, &mut s, pos2(574., 31.));
        assert!(s.actions.is_empty());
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
    click(&ctx, &mut s, pos2(60., 170.));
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
