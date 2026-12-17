//! Exercise the actual egui hit targets, stopping before the desktop drains
//! the request. No system tool, clipboard backend or file is touched here.
use super::*;
use crate::{codes, theme};
use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};

fn frame(ctx: &Context, events: Vec<Event>, mut paint: impl FnMut(&Context)) -> FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 580.))),
        events,
        ..Default::default()
    };
    ctx.run(input, |ctx| paint(ctx))
}

fn point(out: &FullOutput, text: &str) -> Pos2 {
    out.shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                assert!(!t.galley.elided, "{text}");
                Some(t.pos + vec2(5., 5.))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {text}"))
}

fn click(
    paint: &mut impl FnMut(Vec<Event>) -> FullOutput,
    pos: Pos2,
    button: PointerButton,
) -> FullOutput {
    paint(vec![Event::PointerMoved(pos)]);
    let switch = |pressed| Event::PointerButton {
        pos,
        pressed,
        button,
        modifiers: Modifiers::NONE,
    };
    paint(vec![switch(true)]);
    paint(vec![switch(false)])
}

#[test]
fn feedback_distinguishes_an_expired_record_from_export_and_file_errors() {
    let target = Target::event_record("System", 78);
    let fallback = |record_missing| {
        Ok(JumpOutcome {
            fallback_used: true,
            record_missing,
            record_id: Some(78),
            message: "Event #78 not found in live log · opened System channel".into(),
            view_path: None,
        })
    };
    for (l, missing, expected) in [
        (Lang::Zh, true, "已不在記錄中"),
        (Lang::Zh, false, "無法匯出"),
        (Lang::En, true, "not found"),
    ] {
        let note = notice(l, &target, fallback(missing)).unwrap();
        assert!(note.kind == NoticeKind::Fallback);
        for text in ["System", "#78", expected] {
            assert!(note.message.contains(text));
        }
    }
    for l in [Lang::Zh, Lang::En] {
        let target = Target::FileInExplorer {
            path: "missing.dmp".into(),
        };
        let note = notice(l, &target, Err(JumpError::MissingFile)).unwrap();
        assert!(
            note.kind == NoticeKind::Failure && note.message.contains(l.t("找不到", "not found"))
        );
    }
}

#[test]
fn successful_jump_identifies_the_exported_record_and_scope() {
    for l in [Lang::En, Lang::Zh] {
        for radius in [0, 5] {
            let target = Target::EventRecord {
                channel: "System".into(),
                record_id: 7213,
                context_radius: radius,
            };
            let result = JumpOutcome {
                fallback_used: false,
                record_missing: false,
                record_id: Some(7213),
                message: String::new(),
                view_path: Some("jump_System_7213.evtx".into()),
            };
            let note = notice(l, &target, Ok(result)).unwrap();
            assert!(matches!(note.kind, NoticeKind::Opened(_)));
            assert!(note.message.contains("System #7213"));
            assert!(note.message.contains(if radius == 0 {
                l.t("只看這筆", "Exact event")
            } else {
                "±5"
            }));
        }
    }
}

#[test]
fn viewer_click_exact_and_live_menu_keep_the_native_id() {
    for option in [
        "",
        "Open Exact Event Only (#48219)",
        "Open Live Channel (/c:System)",
    ] {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut paint = |events| {
            frame(&ctx, events, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_width(106.);
                        event(ui, Lang::En, Some("System"), Some(48219));
                    });
                });
            })
        };
        let pos = point(&paint(vec![]), "Event Viewer");
        assert_eq!(take(&ctx), None);
        if option.is_empty() {
            click(&mut paint, pos, PointerButton::Primary);
            assert_eq!(take(&ctx), Some(Target::event_record("System", 48219)));
        } else {
            click(&mut paint, pos, PointerButton::Secondary);
            assert_eq!(take(&ctx), None);
            let choice = point(&paint(vec![]), option);
            let out = click(&mut paint, choice, PointerButton::Primary);
            let copied = out
                .platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(value) if value == "48219"));
            if option.contains("Exact") {
                assert_eq!(
                    take(&ctx),
                    Some(Target::EventRecord {
                        channel: "System".into(),
                        record_id: 48219,
                        context_radius: 0,
                    })
                );
                assert!(!copied);
            } else {
                assert_eq!(
                    take(&ctx),
                    Some(Target::EventChannel {
                        channel: "System".into()
                    })
                );
                assert!(copied);
            }
        }
        assert_eq!(take(&ctx), None);
    }
}

#[test]
fn event_badge_uses_actual_channel_and_global_lookup_can_only_open_a_log() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut panel = codes::Lookup::default();
    let mut paint = |events| {
        frame(&ctx, events, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                codes::event_badge(
                    ui,
                    Lang::En,
                    "KP41",
                    None,
                    Some("ForwardedEvents"),
                    Some(381),
                );
            });
            panel.show(ctx, Lang::En);
        })
    };
    let badge = point(&paint(vec![]), "KP41");
    click(&mut paint, badge, PointerButton::Primary);
    assert_eq!(take(&ctx), None);
    let button = point(&paint(vec![]), "Open in Event Viewer");
    click(&mut paint, button, PointerButton::Primary);
    assert_eq!(
        take(&ctx),
        Some(Target::event_record("ForwardedEvents", 381))
    );
    codes::open(&ctx, "stornvme 129", None);
    paint(vec![]);
    let button = point(&paint(vec![]), "Open System Log");
    click(&mut paint, button, PointerButton::Primary);
    assert_eq!(
        take(&ctx),
        Some(Target::EventChannel {
            channel: "System".into()
        })
    );
}

#[test]
fn file_device_and_services_submit_only_the_requested_target() {
    let ctx = Context::default();
    theme::install(&ctx);
    let path = r"C:\Windows\測試 folder\Report.wer";
    let device_id = r"USB\VID_1234&PID_ABCD\INSTANCE";
    let mut paint = |events| {
        frame(&ctx, events, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    event(ui, Lang::En, Some("System"), None);
                    event(ui, Lang::En, None, Some(77));
                    file(ui, Lang::En, path);
                    device(ui, Lang::En, device_id);
                    services(ui, Lang::En);
                });
            });
        })
    };
    let first = paint(vec![]);
    assert!(
        first.shapes.iter().all(
            |s| !matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Event Viewer")
        )
    );
    for (caption, expected) in [
        ("Show file", Target::FileInExplorer { path: path.into() }),
        (
            "Properties",
            Target::DeviceProperties {
                instance_id: device_id.into(),
            },
        ),
        ("Services", Target::ServicesConsole),
    ] {
        click(&mut paint, point(&first, caption), PointerButton::Primary);
        assert_eq!(take(&ctx), Some(expected));
    }
}
