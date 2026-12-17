use super::*;

fn item(pid: u32) -> WindowTargetInfo {
    WindowTargetInfo {
        hwnd: 12,
        pid,
        window_title: format!("Window {pid}"),
        ..Default::default()
    }
}

#[test]
fn waits_for_initial_release_and_resolves_again_on_press() {
    let mut state = ClickState::default();
    assert_eq!(
        state.step(true, |refresh| {
            assert!(!refresh);
            Some(item(12))
        }),
        Some(PickerUpdate::Hover(item(12)))
    );
    assert_eq!(state.step(true, |_| Some(item(12))), None);
    assert_eq!(state.step(false, |_| Some(item(12))), None);
    // Same hosting frame, but a different content PID by the time we click.
    assert_eq!(
        state.step(true, |refresh| {
            assert!(refresh);
            Some(item(19))
        }),
        Some(PickerUpdate::Picked(item(19)))
    );
}

#[test]
fn invalid_hover_clears_preview_and_drag_does_not_pick() {
    let mut state = ClickState::default();
    assert_eq!(
        state.step(false, |_| Some(item(1))),
        Some(PickerUpdate::Hover(item(1)))
    );
    assert_eq!(state.step(false, |_| None), Some(PickerUpdate::Cleared));
    assert_eq!(state.step(true, |_| None), None);
    assert_eq!(
        state.step(true, |_| Some(item(2))),
        Some(PickerUpdate::Hover(item(2)))
    );
    assert_eq!(state.step(false, |_| Some(item(2))), None);
    assert_eq!(
        state.step(true, |_| Some(item(2))),
        Some(PickerUpdate::Picked(item(2)))
    );
}

#[test]
fn countdown_uses_elapsed_time_and_saturates() {
    let ticks = (0..=101).map(|i| remaining(3, Duration::from_millis(i * 30)));
    let mut visible = ticks.collect::<Vec<_>>();
    visible.dedup();
    assert_eq!(visible, [3, 2, 1, 0]);
    assert_eq!(remaining(3, Duration::from_millis(2999)), 1);
    assert_eq!(remaining(0, Duration::ZERO), 0);
    assert_eq!(remaining(1, Duration::MAX), 0);
}

#[test]
fn cancellation_precedes_input_and_never_sends_a_late_selection() {
    for delay in [None, Some(0), Some(3)] {
        let (tx, updates) = unbounded();
        let (cancel, stop) = unbounded();
        cancel.send(()).unwrap();
        run(delay, &stop, &tx, |_| {
            panic!("cancelled worker polled input")
        });
        assert_eq!(
            updates.try_iter().collect::<Vec<_>>(),
            [PickerUpdate::Cancelled]
        );
    }
}

#[test]
fn escape_and_right_click_each_cancel_before_picking_or_countdown() {
    for cancel_key in [VK_ESCAPE, VK_RBUTTON] {
        for delay in [None, Some(0), Some(3)] {
            let (tx, updates) = unbounded();
            let (_cancel, stop) = unbounded();
            run(delay, &stop, &tx, |key| {
                assert_ne!(key, VK_LBUTTON);
                key == cancel_key
            });
            assert_eq!(
                updates.try_iter().collect::<Vec<_>>(),
                [PickerUpdate::Cancelled]
            );
        }
    }
}
