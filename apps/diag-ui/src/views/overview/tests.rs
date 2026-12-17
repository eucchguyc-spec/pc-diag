use super::*;
use diag_model::{
    CpuDegradationReport, DegradationAnomaly, DevicesDriversReport, HardwareNodeKind,
    HardwareSensorNode, PlatformReport, SensorGroup, SensorRow, SessionReport,
    UnifiedSensorTreeReport,
};
fn snap() -> SystemSnapshot {
    SystemSnapshot::new(SessionReport::default().started_at_utc, 14, None)
}

#[test]
fn fresh_devices_and_last_cpu_evidence_supersede_older_summaries() {
    let mut data = snap();
    data.devices_drivers = Some(DevicesDriversReport {
        problem_device_count: 1,
        tags: vec![Tag::DeviceProblemCode],
        ..Default::default()
    });
    data.platform = Some(PlatformReport {
        tags: vec![Tag::DeviceProblemCode],
        ..Default::default()
    });
    let mut s = State::default();
    let view = Overview::from_snapshot(&data);
    assert_eq!(
        shortcuts::alerts(&view.flags, &data, &s),
        [(Page::Devices, Tag::DeviceProblemCode, RED)]
    );
    s.devices.accept(Arc::new(DevicesDriversReport {
        tags: vec![Tag::UsbErrorOrDisconnect],
        ..Default::default()
    }));
    s.cpu.report = Some(Box::new(CpuDegradationReport {
        tags: vec![Tag::CpuComputationError],
        anomalies: vec![DegradationAnomaly::default()],
        ..Default::default()
    }));
    let flags = shortcuts::alerts(&view.flags, &data, &s);
    assert_eq!(
        flags,
        [
            (Page::CpuDiag, Tag::CpuComputationError, RED),
            (Page::Devices, Tag::UsbErrorOrDisconnect, AMBER)
        ]
    );
    assert_ne!(
        shortcuts::tag_label(Lang::Zh, Page::CpuDiag, Tag::WheaHardwareError),
        shortcuts::tag_label(Lang::Zh, Page::Events, Tag::WheaHardwareError)
    );
    // A new run must not briefly show stale flags as present evidence.
    s.job = Some(Job::CpuDiag);
    assert_eq!(
        shortcuts::alerts(&view.flags, &data, &s),
        [(Page::Devices, Tag::UsbErrorOrDisconnect, AMBER)]
    );
    shortcuts::cpu_result(&mut s, &data);
    assert!(!s.cpu.show_result);
    s.job = None;
    shortcuts::cpu_result(&mut s, &data);
    assert!(s.cpu.show_result);
}

#[test]
fn show_high_risk_disks_before_low_indices() {
    let mut data = snap();
    let mut drives: Vec<_> = (0..5)
        .map(|device_index| DriveStorageReport {
            device_index,
            ..Default::default()
        })
        .collect();
    drives[4].tags.push(Tag::MediaHealth);
    drives[3].tags.push(Tag::InterfaceLink);
    data.storage = Some(drives);
    assert_eq!(Overview::from_snapshot(&data).top_drives, [4, 3, 0]);
}

#[test]
fn compact_shortcuts_resolve_cpu_and_only_navigate() {
    use egui::{Event, Modifiers, PointerButton, RawInput, Shape};
    let mut data = snap();
    data.sensor_tree = Some(UnifiedSensorTreeReport {
        nodes: vec![HardwareSensorNode {
            kind: HardwareNodeKind::Cpu,
            name: "Example CPU".into(),
            groups: vec![SensorGroup {
                rows: [
                    "cpu.load.core.0",
                    "cpu.load.core.1",
                    "cpu.clock.core.0",
                    "cpu.load.total",
                ]
                .map(|id| SensorRow {
                    id: id.into(),
                    ..Default::default()
                })
                .into(),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    });
    let cpu = shortcuts::Processor::from_snapshot(&data);
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        ..Default::default()
    };
    let mut render = |events| {
        ctx.run(
            RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(712., 360.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| shortcuts::show(ui, &mut s, &data, &cpu));
            },
        )
    };
    for name in ["Sensors  ·  2 cores", "Not tested", "Devices & drivers"] {
        let out = render(vec![]);
        let pos = out
            .shapes
            .iter()
            .find_map(|v| {
                if let Shape::Text(t) = &v.shape
                    && t.galley.text() == name
                {
                    assert!(!t.galley.elided);
                    Some(t.pos + t.galley.size() * 0.5)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("missing {name}"));
        render(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            render(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
    }
    assert!(matches!(
        s.actions.as_slice(),
        [
            Action::Go(Page::Sensors, None),
            Action::Go(Page::CpuDiag, None),
            Action::Go(Page::Devices, None)
        ]
    ));
}
