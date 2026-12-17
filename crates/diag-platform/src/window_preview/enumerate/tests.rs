use super::*;

const THIS: u32 = 11;
const FRAME: u32 = 12;
const GAME: u32 = 13;

fn app() -> RawWindowMeta {
    RawWindowMeta {
        window: CaptureWindowCandidate {
            title: "遊戲".into(),
            pid: FRAME,
            hwnd_raw: 123,
            window_size: (1920, 1080),
            ..Default::default()
        },
        class: "App".into(),
        visible: true,
        ..Default::default()
    }
}

#[test]
fn appwindow_cannot_restore_hidden_self_blank_cloaked_or_shell_windows() {
    let allowed = |meta: &RawWindowMeta| should_include_alt_tab_window(meta, THIS);
    let mut w = app();
    w.style = WS_EX_APPWINDOW.0;
    assert!(allowed(&w));
    w.window.pid = THIS;
    assert!(!allowed(&w));
    w.window.pid = FRAME;
    w.visible = false;
    assert!(!allowed(&w));
    w.visible = true;
    for cloak in [1, 2, 4, 5, 8, u32::MAX] {
        w.cloaked = cloak;
        assert!(!allowed(&w));
    }
    w.cloaked = 0;
    for title in ["", "   ", "\u{3000}\t\n"] {
        w.window.title = title.into();
        assert!(!allowed(&w));
    }
    w.window.title = "Game".into();
    for class in [
        "Progman",
        "WorkerW",
        "SHELL_TRAYWND",
        "Shell_SecondaryTrayWnd",
        CORE,
    ] {
        w.class = class.into();
        assert!(!allowed(&w), "{class}");
    }
}

#[test]
fn explicit_appwindow_overrides_tool_noactivate_and_visible_owner() {
    for style in [
        0,
        WS_EX_TOOLWINDOW.0,
        WS_EX_NOACTIVATE.0,
        WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0,
    ] {
        for visible_owner in [false, true] {
            let mut w = RawWindowMeta {
                style,
                visible_owner,
                ..app()
            };
            assert_eq!(
                should_include_alt_tab_window(&w, THIS),
                style == 0 && !visible_owner
            );
            w.style |= WS_EX_APPWINDOW.0;
            assert!(should_include_alt_tab_window(&w, THIS));
        }
    }
}

#[test]
fn minimized_and_process_access_denied_still_keep_pid_title_and_placement() {
    let mut w = app();
    w.window.is_minimized = true;
    w.style = WS_EX_TOPMOST.0;
    let entry = resolve(w, THIS, |_| String::new(), || panic!("not a frame")).unwrap();
    assert!(entry.is_minimized && entry.is_topmost);
    assert_eq!(entry.pid, FRAME);
    assert_eq!(entry.title, "遊戲");
    assert_eq!(entry.window_size, (1920, 1080));
    assert!(entry.process_name.is_empty());
    assert!(entry.host_pid.is_none());
    assert!(!entry.is_uwp_core_window);
}

#[test]
fn frame_selects_only_foreign_core_child_and_retains_root_coordinates() {
    let children = [
        (GAME + 1, "Renderer".into()),
        (FRAME, CORE.into()),
        (THIS, CORE.into()),
        (GAME, "Windows.UI.Core.CoreWindow".into()),
        (GAME + 2, CORE.into()),
    ];
    let mut w = app();
    w.window.z_order = 3;
    w.class = "ApplicationFrameWindow".into();
    let entry = resolve(
        w,
        THIS,
        |pid| match pid {
            FRAME => "applicationframehost.EXE".into(),
            GAME => "Game.exe".into(),
            _ => unreachable!(),
        },
        || core_pid(FRAME, THIS, children),
    )
    .unwrap();
    assert_eq!((entry.pid, entry.host_pid), (GAME, Some(FRAME)));
    assert!(entry.is_uwp_core_window);
    assert_eq!(entry.process_name, "Game.exe");
    assert_eq!(entry.hwnd_raw, 123);
    assert_eq!(entry.title, "遊戲");
    assert_eq!(entry.z_order, 3);
    assert_eq!(entry.window_size, (1920, 1080));
}

#[test]
fn no_usable_child_never_selects_frame_host() {
    let children = [
        (GAME, "Other".into()),
        (FRAME, CORE.into()),
        (THIS, CORE.into()),
    ];
    assert!(
        resolve(
            app(),
            THIS,
            |_| HOST.into(),
            || core_pid(FRAME, THIS, children)
        )
        .is_none()
    );
    assert!(resolve(app(), THIS, |_| HOST.into(), || Some(GAME)).is_none());
    let mut w = app();
    w.class = "ApplicationFrameWindow".into();
    assert!(resolve(w, THIS, |_| String::new(), || None).is_none());
}

#[test]
fn monitor_offsets_do_not_change_dimensions_and_bad_rectangles_never_wrap() {
    assert_eq!(
        dimensions(RECT {
            left: -1920,
            top: -30,
            right: 0,
            bottom: 1050
        }),
        (1920, 1080)
    );
    assert_eq!(
        dimensions(RECT {
            left: i32::MAX,
            top: 10,
            right: i32::MIN,
            bottom: 0
        }),
        (0, 0)
    );
}
