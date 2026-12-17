use super::*;
use egui::{Event as InputEvent, Modifiers, PointerButton, RawInput, Shape};

const INSTANCE: &str = r"USB\VID_046D&PID_C52B\5&2&0&1";
fn report() -> Report {
    let mut r = Report {
        devices: vec![
            Device {
                instance_id: INSTANCE.into(),
                friendly_name: "USB Receiver".into(),
                subsystem: diag_model::DeviceSubsystem::Usb,
                class_name: "USB".into(),
                status: Status::Problem {
                    problem_code: 43,
                    code_name: "CM_PROB_FAILED_POST_START".into(),
                },
                driver_binary_path: Some(r"System32\drivers\USBCCGP.SYS".into()),
                ..Default::default()
            },
            Device {
                friendly_name: "Network Adapter".into(),
                instance_id: r"PCI\VEN_8086&DEV_1234\1".into(),
                status: Status::Healthy,
                ..Default::default()
            },
        ],
        recent_usb_events: vec![Event {
            channel: "System".into(),
            event_id: 219,
            event_record_id: Some(4455),
            device_instance_id: Some(INSTANCE.to_lowercase()),
            kind: "DriverLoadFailed219".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    r.summarize();
    r
}

#[test]
fn event_search_finds_display_labels_record_identifiers_and_raw_names() {
    let mut e = Event {
        event_id: 219,
        channel: "System".into(),
        event_record_id: Some(7250),
        kind: "DriverLoadFailed219".into(),
        ..Default::default()
    };
    for q in [
        "驅動載入",
        "driver load",
        "driverloadfailed219",
        "219",
        "7250",
        "#7250",
    ] {
        assert!(event_matches(&e, q), "{q}");
    }
    assert!(!event_matches(&e, "#219"));
    e.kind = "UsbPortReset".into();
    e.event_id = 120;
    assert_eq!(event_title(&e, Lang::Zh), "開始重設");
    e.event_id = 122;
    assert_eq!(event_title(&e, Lang::En), "Reset failed");
    e.kind = "FutureUsbEvent".into();
    assert_eq!(event_title(&e, Lang::Zh), "FutureUsbEvent");
}

#[test]
fn umdf_evidence_explains_boot_timing_and_preserves_search_and_identity() {
    let mut e = Event {
        kind: "DriverLoadFailed219".into(),
        event_id: 219,
        event_record_id: Some(7250),
        channel: "System".into(),
        device_name: Some("Virtual Display".into()),
        device_instance_id: Some(r"ROOT\DISPLAY\0000".into()),
        umdf_boot: Some(boot_evidence()),
        ..Default::default()
    };
    assert_eq!(event_title(&e, Lang::Zh), "疑似開機時序");
    assert_eq!(event_title(&e, Lang::En), "Likely boot timing");
    for q in [
        "開機時序",
        "boot timing",
        "驅動載入失敗",
        "driver load failed",
        "219",
        "10118",
        "umdf",
        "#7249",
        "#7216",
        "#7250",
        "virtual display",
        r"root\display\0000",
    ] {
        assert!(event_matches(&e, q), "{q}");
    }
    assert_eq!(event_record(&e), Some(("System", 7250)));
    for current in [
        None,
        Some(Status::Unknown),
        Some(Status::NotStarted),
        Some(Status::Disabled),
        Some(Status::Problem {
            problem_code: 10,
            code_name: String::new(),
        }),
    ] {
        e.umdf_boot.as_mut().unwrap().current_status = current;
        assert_eq!(event_title(&e, Lang::En), "Driver load failed");
    }
    e.umdf_boot = None;
    assert!(!event_matches(&e, "10118"));
    assert!(!event_matches(&e, "#7249"));
    assert_eq!(event_title(&e, Lang::En), "Driver load failed");
}

fn boot_evidence() -> diag_model::UmdfBootEvidence {
    diag_model::UmdfBootEvidence {
        boot_record_id: 7216,
        retry_record_id: 7249,
        after_boot_ms: 1569,
        after_retry_us: 2419,
        process_id: 4,
        thread_id: 520,
        current_status: Some(Status::Healthy),
    }
}

#[test]
fn filters_keep_only_matching_devices_and_original_log_location() {
    let r = report();
    let mut p = Panel {
        mode: View::Usb,
        ..Default::default()
    };
    p.accept(Arc::new(r.clone()));
    for query in ["Code 43", "vid_046d", "uSBccgp.sYs", "receiver"] {
        p.query = query.into();
        p.changed();
        p.rebuild(&r);
        assert_eq!(p.rows, [0]);
        assert_eq!(p.issues, [0]);
        assert_eq!(p.events, [0]);
    }
    p.query = "219".into();
    p.changed();
    p.rebuild(&r);
    assert!(p.rows.is_empty());
    assert_eq!(p.events, [0]);
    p.mode = View::Drivers;
    p.query.clear();
    p.changed();
    p.rebuild(&r);
    assert_eq!(p.rows, [0]);
    assert!(p.events.is_empty());
    assert_eq!(
        status(&Device::default(), Lang::En),
        ("Unknown".into(), MUTED)
    );
}

#[test]
fn device_and_event_buttons_preserve_exact_identity_both_languages() {
    for (lang, size) in [(Lang::En, vec2(759., 391.)), (Lang::Zh, vec2(1076., 758.))] {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut state = State {
            lang,
            ..Default::default()
        };
        state.devices.accept(Arc::new(report()));
        let click = |s: &mut State, label: &str| {
            let mut frame = |events| {
                ctx.run(
                    RawInput {
                        events,
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let right = ui.max_rect().right();
                            show(ui, s);
                            assert!(
                                ui.min_rect().right() <= right + 1.,
                                "{label} {} > {right}",
                                ui.min_rect().right()
                            );
                        });
                    },
                )
            };
            let output = frame(vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|draw| {
                    if let Shape::Text(t) = &draw.shape
                        && t.galley.text() == label
                    {
                        let pos = t.pos + t.galley.size() * 0.5;
                        assert!(
                            !t.galley.elided && draw.clip_rect.contains(pos),
                            "clipped {label}"
                        );
                        Some(pos)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            let mouse = |pressed| InputEvent::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            for event in [InputEvent::PointerMoved(pos), mouse(true), mouse(false)] {
                frame(vec![event]);
            }
            frame(vec![]);
        };
        click(&mut state, lang.t("重新掃描", "Rescan"));
        assert!(matches!(state.actions.pop(), Some(Action::RefreshDevices)));
        click(&mut state, lang.t("即時熱插拔監聽", "Watch hot-plug"));
        assert!(matches!(
            state.actions.pop(),
            Some(Action::WatchDevices(false))
        ));
        click(
            &mut state,
            lang.t("開啟 Windows 裝置內容", "Windows properties"),
        );
        assert_eq!(
            jump::take(&ctx),
            Some(Target::DeviceProperties {
                instance_id: INSTANCE.into()
            })
        );
        click(&mut state, lang.t("查看相關事件", "Related event"));
        assert_eq!(jump::take(&ctx), Some(Target::event_record("System", 4455)));
        click(&mut state, View::Usb.label(lang));
        assert_eq!(state.devices.mode, View::Usb);
        click(&mut state, lang.t("事件檢視器", "Event Viewer"));
        assert_eq!(jump::take(&ctx), Some(Target::event_record("System", 4455)));
        let mut r = report();
        r.devices[0].status = Status::Healthy;
        r.summarize();
        r.recent_usb_events[0].umdf_boot = Some(boot_evidence());
        r.recent_usb_events[0].event_record_id = Some(7250);
        state.devices.accept(Arc::new(r));
        click(&mut state, "UMDF 10118");
        assert_eq!(jump::take(&ctx), Some(Target::event_record("System", 7249)));
        click(&mut state, lang.t("事件檢視器", "Event Viewer"));
        assert_eq!(jump::take(&ctx), Some(Target::event_record("System", 7250)));
        click(&mut state, View::Drivers.label(lang));
        assert_eq!(state.devices.mode, View::Drivers);
        click(&mut state, lang.t("裝置內容", "Properties"));
        assert_eq!(
            jump::take(&ctx),
            Some(Target::DeviceProperties {
                instance_id: INSTANCE.into()
            })
        );
    }
}

#[test]
fn issue_card_reserves_all_guidance_rows_before_the_device_header() {
    for (width, height) in [(759., 391.), (1076., 758.)] {
        let mut state = State {
            lang: Lang::En,
            ..Default::default()
        };
        state.devices.mode = View::Usb;
        state.devices.accept(Arc::new(report()));
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let frame = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, height))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| show(ui, &mut state));
            },
        );
        let bounds = |label: &str| {
            frame
                .shapes
                .iter()
                .find_map(|shape| {
                    if let Shape::Text(t) = &shape.shape
                        && t.galley.text() == label
                    {
                        let r = Rect::from_min_size(t.pos, t.galley.size());
                        assert!(shape.clip_rect.contains(r.center()), "{label}");
                        return Some(r);
                    }
                    None
                })
                .unwrap_or_else(|| panic!("Missing {label}"))
        };
        assert!(bounds("Spec").bottom() <= bounds("Causes").top() + 1.);
        assert!(bounds("Causes").bottom() <= bounds("Check").top() + 1.);
        assert!(bounds("Check").bottom() < bounds("Status").top());
        assert!(bounds("Status").bottom() < bounds("Event Viewer").top());
    }
}

#[test]
fn long_inventory_only_paints_visible_rows() {
    let mut s = State::default();
    let mut r = Report {
        devices: (0..4096)
            .map(|i| Device {
                instance_id: format!(r"ROOT\TEST\{i}"),
                friendly_name: format!("Row {i}"),
                status: Status::Healthy,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    r.summarize();
    s.devices.accept(Arc::new(r));
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let output = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(850., 510.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, &mut s));
        },
    );
    assert_eq!(s.devices.rows.len(), 4096);
    assert!(output.shapes.len() < 650);
}

#[test]
fn live_delta_does_not_invent_an_event_record() {
    let live = Event {
        channel: "Live".into(),
        event_record_id: Some(100),
        ..Default::default()
    };
    assert!(event_record(&live).is_none());
    let log = Event {
        channel: "System".into(),
        ..live
    };
    assert_eq!(event_record(&log), Some(("System", 100)));
}

#[test]
fn non_usb_pnp_history_is_kept_without_a_current_problem() {
    let mut p = Panel {
        mode: View::Usb,
        ..Default::default()
    };
    let r = Report {
        recent_usb_events: vec![Event {
            device_instance_id: Some(r"ROOT\DISPLAY\0000".into()),
            event_id: 219,
            channel: "System".into(),
            event_record_id: Some(9001),
            ..Default::default()
        }],
        ..Default::default()
    };
    p.accept(Arc::new(r.clone()));
    p.rebuild(&r);
    assert_eq!(p.events, [0]);
    assert_eq!(
        event_record(&r.recent_usb_events[p.events[0]]),
        Some(("System", 9001))
    );
    assert!(p.issues.is_empty() && p.rows.is_empty());
}
