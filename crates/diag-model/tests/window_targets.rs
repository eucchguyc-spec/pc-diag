use diag_model::{SessionConfig, WindowTargetInfo};
use serde_json::{from_str, from_value, json, to_value};

#[test]
fn picker_pixels_stay_out_of_recordings_and_debug_output() {
    let frame = diag_model::WindowThumbnailPayload {
        generation_id: 71,
        hwnd_raw: 38,
        thumbnail: Some(diag_model::RgbaThumbnail {
            width: 1,
            height: 1,
            rgba: vec![10, 20, 30, 255],
        }),
        ..Default::default()
    };
    assert!(!format!("{frame:?}").contains("[10, 20, 30, 255]"));
    let config = SessionConfig {
        target_window_title: Some("Test".into()),
        target_pid: Some(91),
        ..Default::default()
    };
    let wire = to_value(&config).unwrap();
    for name in [
        "thumbnail",
        "icon",
        "hwnd_raw",
        "host_pid",
        "generation_id",
        "rgba",
    ] {
        assert!(wire.get(name).is_none());
    }
    assert_eq!(from_value::<SessionConfig>(wire).unwrap(), config);
}

#[test]
fn old_recording_config_keeps_its_pid_without_a_title() {
    let mut config: SessionConfig =
        from_str(r#"{"duration_secs":30,"interval_ms":100,"target_pid":55,"target_exe":null}"#)
            .unwrap();
    assert_eq!(config.target_window_title, None);
    assert_eq!(config.target_pid, Some(55));
    assert!(
        to_value(&config)
            .unwrap()
            .get("target_window_title")
            .is_none()
    );
    config.target_window_title = Some("測試視窗 · Game".into());
    config.validate().unwrap();
    let wire = json!(config);
    assert_eq!(wire["target_window_title"], "測試視窗 · Game");
    assert_eq!(from_value::<SessionConfig>(wire).unwrap(), config);
}

#[test]
fn windows_round_trip_handles_titles_and_dimensions() {
    let v = WindowTargetInfo {
        hwnd: u64::MAX,
        pid: 9001,
        exe_name: "Game.exe".into(),
        window_title: "遊戲 🚀".into(),
        width: 3840,
        height: 2160,
        is_fullscreen_like: true,
        is_foreground: true,
    };
    assert_eq!(from_value::<WindowTargetInfo>(json!(v)).unwrap(), v);
}
