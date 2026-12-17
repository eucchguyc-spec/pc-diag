use super::*;

fn bounds(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn window(pid: u32, title: &str, width: u32, height: u32, fs: bool) -> WindowTargetInfo {
    WindowTargetInfo {
        hwnd: u64::from(pid) + u64::from(width),
        pid,
        exe_name: format!("{title}.exe"),
        window_title: title.into(),
        width,
        height,
        is_fullscreen_like: fs,
        ..Default::default()
    }
}

#[test]
fn refuses_blank_titles_tiny_and_inverted_rectangles() {
    let good = bounds(-120, -20, 0, 60);
    assert_eq!(dimensions(good, "遊戲"), Some((120, 80)));
    for name in ["", "    ", "\t\n", "\u{3000}"] {
        assert_eq!(dimensions(good, name), None);
    }
    for rect in [
        bounds(-119, 0, 0, 80),
        bounds(0, 0, 120, 79),
        bounds(125, 0, 0, 120),
        RECT::default(),
    ] {
        assert_eq!(dimensions(rect, "game"), None);
    }
}

#[test]
fn ignores_hidden_minimized_owned_tool_cloaked_and_shell_windows() {
    assert!(eligible_style(true, false, false, false));
    for (visible, minimized, owned, tool) in [
        (false, false, false, false),
        (true, true, false, false),
        (true, false, true, false),
        (true, false, false, true),
    ] {
        assert!(!eligible_style(visible, minimized, owned, tool));
    }
    assert!(exposed_application("ApplicationFrameWindow", 0));
    for cloak in [1, 2, 4, 5, 0x8000_0000] {
        assert!(!exposed_application("Game", cloak));
    }
    for class in [
        "",
        "Progman",
        "WorkerW",
        "SHELL_TRAYWND",
        "Shell_SecondaryTrayWnd",
        "Windows.UI.Core.CoreWindow",
    ] {
        assert!(!exposed_application(class, 0));
    }
}

#[test]
fn fullscreen_requires_coverage_of_the_correct_monitor_or_work_area() {
    let screen = bounds(-2560, -240, 0, 1200);
    let work = bounds(-2560, -240, 0, 1152);
    let maximized = bounds(-2568, -248, 8, 1160);
    assert!(covers(screen, screen));
    assert!(covers(maximized, work));
    assert!(!covers(maximized, screen));
    assert!(!covers(bounds(-2561, -240, -1, 1200), work));
    assert!(!covers(bounds(0, 0, 3840, 2160), screen));
    assert!(!covers(maximized, RECT::default()));
}

#[test]
fn hosted_game_uses_content_pid_and_never_leaks_the_host() {
    let names = HashMap::from([
        (21, "ApplicationFrameHost.EXE".into()),
        (22, "Game.exe".into()),
        (23, "applicationframehost.exe".into()),
    ]);
    assert_eq!(
        application_pid(&names, 21, || Some(22)),
        Some((22, "Game.exe"))
    );
    assert_eq!(
        application_pid(&names, 22, || panic!("ordinary app must skip children")),
        Some((22, "Game.exe"))
    );
    for missing in [None, Some(21), Some(23), Some(99)] {
        assert!(application_pid(&names, 21, || missing).is_none());
    }
}

#[test]
fn sorts_fullscreen_before_area_then_case_insensitive_title() {
    let mut list = vec![
        window(1, "Zeta", 1920, 1080, true),
        window(2, "Alpha", 1280, 720, true),
        window(3, "apple", 1920, 1080, true),
        window(4, "Desktop", 3000, 2000, false),
        window(5, "Music", 1024, 688, false),
    ];
    let ordered = rank(list.clone());
    assert_eq!(
        ordered.iter().map(|w| w.pid).collect::<Vec<_>>(),
        [3, 1, 2, 4, 5]
    );
    list.reverse();
    assert_eq!(rank(list), ordered);
}

#[test]
fn deduplicates_by_content_pid_before_fullscreen_priority_and_keeps_titles_distinct() {
    let large = window(100, "Main", 2560, 1440, false);
    let small = window(100, "Game", 1280, 720, true);
    let other = window(101, "Main", 1920, 1080, true);
    let ranked = rank(vec![small, other.clone(), large.clone()]);
    assert_eq!(ranked, [other, large]);
    assert_eq!(
        area(&window(1, "Huge", 100_000, 100_000, false)),
        10_000_000_000
    );
}
