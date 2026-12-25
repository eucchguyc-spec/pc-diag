use super::*;
use windows::Win32::Foundation::{POINT, RECT};

#[test]
fn negative_monitor_origin_and_dpi_preserve_each_corner_margin() {
    let monitor = RECT {
        left: -1920,
        top: -900,
        right: 0,
        bottom: 180,
    };
    for (corner, x, y) in [
        (Corner::TopLeft, -1902, -882),
        (Corner::TopRight, -420, -882),
        (Corner::BottomLeft, -1902, 36),
        (Corner::BottomRight, -420, 36),
    ] {
        let at = native::placement(monitor, corner, 144, false).unwrap();
        assert_eq!((at.width, at.height), (402, 126));
        assert_eq!(at.origin, POINT { x, y });
    }
    assert!(native::placement(RECT::default(), Corner::TopLeft, 96, true).is_none());
    let small = RECT {
        left: 12,
        top: 10,
        right: 280,
        bottom: 94,
    };
    assert_eq!(
        native::placement(small, Corner::BottomRight, 96, true)
            .unwrap()
            .origin,
        POINT { x: 12, y: 10 }
    );
    assert!(native::placement(small, Corner::TopLeft, 144, true).is_none());
    let chart = native::placement(monitor, Corner::BottomRight, 144, true).unwrap();
    assert_eq!(chart.height, 327);
    assert_eq!(chart.origin, POINT { x: -420, y: -165 });
    let bad = RECT {
        left: i32::MIN,
        right: i32::MAX,
        ..small
    };
    assert!(native::placement(bad, Corner::TopLeft, 96, false).is_none());
}

#[test]
fn hud_does_not_invent_fps_or_turn_missing_load_into_zero() {
    let mut frame = Frame {
        fps: Some(120.),
        ..Default::default()
    };
    assert_eq!(paint::fps_text(&frame), ("ETW OFF".into(), false));
    frame.etw = true;
    assert_eq!(paint::fps_text(&frame), ("120".into(), true));
    for value in [None, Some(f64::NAN), Some(-1.)] {
        frame.fps = value;
        assert_eq!(paint::fps_text(&frame), ("WAITING".into(), false));
    }
    assert_eq!(paint::percent(Some(0.)), "0%");
    assert_eq!(paint::percent(None), "—");
    assert_eq!(paint::percent(Some(f32::NAN)), "—");
    assert_eq!(paint::clock(65_001), "01:05");
    assert_eq!(paint::clock(3_600_000), "1:00:00");
    assert_eq!(paint::clock(36_000_000), "10h00m");
}

#[test]
fn publisher_replaces_pending_frames_instead_of_blocking() {
    let (tx, pending) = bounded(1);
    let hud = Hud {
        tx: Some(tx),
        pending,
        worker: None,
    };
    for i in 1..=10_000 {
        hud.show(Frame {
            elapsed_ms: i,
            ..Frame::default()
        });
    }
    assert_eq!(hud.pending.try_recv().unwrap().1.elapsed_ms, 10_000);
    assert!(hud.pending.is_empty());
}
