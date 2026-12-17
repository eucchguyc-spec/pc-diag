use super::*;
use diag_model::{
    DisplayOutputReport, DriveStorageReport, EventsReport, GpuAdapterReport, GpuAndDisplayReport,
    Incident, PlatformReport, SessionReport, SnapshotDiff,
};

fn sample() -> SystemSnapshot {
    let now = SessionReport::default().started_at_utc;
    let mut events = EventsReport::default();
    events.incidents.push(Incident {
        id: "test".into(),
        timestamp_utc: now,
        category: IncidentCategory::ForcedPowerOff,
        severity: Severity::Fail,
        tags: vec![Tag::ForcedPowerOff, Tag::GpuTdr],
        primary_code: "KP41".into(),
        bugcheck_name: None,
        device_or_file: None,
        related_events: vec![],
        related_dumps: vec![],
        related_wer: vec![],
    });
    let mut s = SystemSnapshot::new(now, 14, Some(events));
    s.gpu = Some(GpuAndDisplayReport {
        adapters: vec![GpuAdapterReport {
            name: "Example GPU".into(),
            ..Default::default()
        }],
        displays: vec![
            DisplayOutputReport {
                monitor_name: Some("Monitor".into()),
                width: 1080,
                height: 1920,
                current_refresh_hz: 60.,
                is_primary: true,
                tags: vec![Tag::RefreshRateMismatch],
                ..Default::default()
            };
            3
        ],
        tags: vec![Tag::RefreshRateMismatch],
        ..Default::default()
    });
    s.storage = Some(vec![
        DriveStorageReport {
            model: "Model".repeat(25),
            ..Default::default()
        };
        3
    ]);
    s.platform = Some(PlatformReport::default());
    s
}

fn render(ctx: &egui::Context, views: &mut Views, state: &mut State, width: f32) -> f32 {
    let mut content = 0.;
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(width, 770.))),
        ..Default::default()
    };
    let out = ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                ScrollArea::vertical().id_salt(state.page).show(ui, |ui| {
                    views.show(ui, state);
                    content = ui.min_rect().width();
                });
            });
    });
    assert!(!out.shapes.is_empty());
    content
}

#[test]
fn sensor_views_keep_narrow_layout_and_leave_the_capture_immutable() {
    use diag_model::{FanReading, KernelSensorSnapshot, PawnioStatus, TempReading};
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut views = Views::default();
    let mut s = State {
        snapshot: Some(Arc::new(sample())),
        ..Default::default()
    };
    s.sensors
        .transition(PawnioStatus::ActiveAttached, &mut s.snapshot);
    s.sensors.accept(Box::new(KernelSensorSnapshot {
        status: PawnioStatus::ActiveAttached,
        cpu_core_temps: vec![TempReading {
            label: "Core #0".into(),
            celsius: 39.,
        }],
        superio_chip: Some("Nuvoton NCT6799D / NCT6796D-S".into()),
        fans: vec![FanReading {
            label: "Fan #1".into(),
            rpm: 2100,
        }],
        ..Default::default()
    }));
    for lang in [Lang::Zh, Lang::En] {
        s.lang = lang;
        for page in [Page::Overview, Page::Platform] {
            s.page = page;
            let width = render(&ctx, &mut views, &mut s, 712.);
            assert!(width <= 714., "{lang:?} {page:?}: {width}");
        }
    }
    assert!(s.snapshot.as_ref().unwrap().kernel_sensors.is_none());
    assert!(s.actions.is_empty());
}

#[test]
fn bilingual_views_fit_narrow_and_regular_widths() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut views = Views::default();
    let mut s = sample();
    s.platform
        .as_mut()
        .unwrap()
        .device_problems
        .push(diag_model::DeviceProblemEntry {
            instance_id: r"PCI\VEN_0001&DEV_0002\1".into(),
            problem_code: 43,
            problem_name: "CM_PROB_FAILED_POST_START".into(),
            ..Default::default()
        });
    s.correlations = Some(diag_model::CrossCorrelationSummary {
        gpus: vec![diag_model::GpuEventBinding {
            event_locations: vec![diag_model::EventLocation {
                channel: "System".into(),
                event_record_id: u64::MAX,
                event_id: 4101,
                provider: "Display".into(),
                ..Default::default()
            }],
            wer_paths: vec![r"C:\Report Archive\Report.wer".into()],
            ..Default::default()
        }],
        ..Default::default()
    });
    s.events.as_mut().unwrap().incidents[0]
        .related_events
        .push(raw("Kernel-Power", 41, 87));
    let mut state = State {
        days: 14,
        diff: Some(SnapshotDiff::between(&s, &s)),
        snapshot: Some(Arc::new(s)),
        ..Default::default()
    };
    for width in [712., 800., 1060.] {
        for lang in [Lang::En, Lang::Zh] {
            state.lang = lang;
            for page in [
                Page::Overview,
                Page::Events,
                Page::Gpu,
                Page::Platform,
                Page::Diff,
            ] {
                state.page = page;
                let w = render(&ctx, &mut views, &mut state, width);
                assert!(w <= width + 2., "{page:?} {lang:?} at {width} uses {w}");
            }
        }
    }
    assert!(state.actions.is_empty());
}

fn raw(provider: &str, event_id: u32, record: u64) -> diag_model::RawEventRecord {
    diag_model::RawEventRecord {
        timestamp_utc: SessionReport::default().started_at_utc,
        provider: format!("Microsoft-Windows-{provider}"),
        event_id,
        channel: Some("System".into()),
        event_record_id: Some(record),
        fields: Default::default(),
        level: 2,
        raw_xml: None,
    }
}

#[test]
fn incident_button_follows_the_primary_fault_instead_of_the_first_related_event() {
    use diag_model::NativeJumpTarget;
    let mut item = sample().events.unwrap().incidents.remove(0);
    item.related_events = vec![raw("Kernel-Power", 41, 90), raw("WHEA-Logger", 18, 89)];
    let ctx = egui::Context::default();
    theme::install(&ctx);
    for (category, code, expected) in [
        (IncidentCategory::WheaHardwareError, "WHEA-18", Some(89)),
        (IncidentCategory::ForcedPowerOff, "KP41", Some(90)),
        (IncidentCategory::StorageResetError, "disk-153", None),
    ] {
        item.category = category;
        item.primary_code = code.into();
        native::click(&ctx, pos2(635., 15.), |ui| {
            assert!(!events::incident_row(ui, Lang::En, &item, false).clicked());
        });
        assert_eq!(
            crate::jump::take(&ctx),
            expected.map(|id| NativeJumpTarget::event_record("System", id))
        );
    }
}

#[test]
fn linked_rows_distinguish_repeated_ids_and_wer_files() {
    use diag_model::{EventLocation, NativeJumpTarget};
    let rows = [432, 217].map(|event_record_id| EventLocation {
        provider: "stornvme".into(),
        event_id: 129,
        channel: "System".into(),
        event_record_id,
        ..Default::default()
    });
    let file = r"C:\Report Archive\Report.wer";
    let files = [file.to_owned()];
    let ctx = egui::Context::default();
    theme::install(&ctx);
    for (y, target) in [
        (38., NativeJumpTarget::event_record("System", 432)),
        (75., NativeJumpTarget::event_record("System", 217)),
        (112., NativeJumpTarget::FileInExplorer { path: file.into() }),
    ] {
        native::click(&ctx, pos2(635., y), |ui| {
            native::linked(ui, Lang::En, &rows, &files)
        });
        assert_eq!(crate::jump::take(&ctx), Some(target));
    }
}

#[test]
fn missing_modules_and_stale_selection_survive_refresh() {
    let ctx = egui::Context::default();
    let mut views = Views::default();
    let mut s = State {
        page: Page::Events,
        snapshot: Some(Arc::new(sample())),
        focus: Some(Tag::GpuTdr),
        ..Default::default()
    };
    render(&ctx, &mut views, &mut s, 800.);
    assert!(s.focus.is_none());
    let mut partial = sample();
    partial.events = None;
    partial.platform = None;
    partial.storage = None;
    partial.gpu = None;
    s.snapshot = Some(Arc::new(partial));
    for page in [
        Page::Overview,
        Page::Events,
        Page::Platform,
        Page::Gpu,
        Page::Diff,
    ] {
        s.page = page;
        render(&ctx, &mut views, &mut s, 800.);
    }
    s.snapshot = None;
    s.page = Page::Overview;
    render(&ctx, &mut views, &mut s, 800.);
    assert!(s.actions.is_empty());
}

#[test]
fn summary_cards_dispatch_exactly_one_navigation_action() {
    use egui::{Event, Modifiers, PointerButton, RawInput};
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut views = Views::default();
    let mut state = State {
        snapshot: Some(Arc::new(sample())),
        ..Default::default()
    };
    for (x, expected) in [
        (85., Page::Events),
        (378., Page::Storage),
        (660., Page::Gpu),
        (910., Page::Platform),
    ] {
        let pos = pos2(x, 110.);
        for events in [
            vec![Event::PointerMoved(pos)],
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
        ] {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1060., 770.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        views.show(ui, &mut state);
                    });
                },
            );
        }
        assert!(matches!(state.actions.as_slice(),[Action::Go(page,None)] if *page==expected));
        state.actions.clear();
    }
}
