use super::*;
use diag_model::{HardwareSensorNode, SensorGroup, SensorRow};

fn report(status: PawnioStatus) -> Arc<Report> {
    let node = |id: &str, label: &str, category: SensorCategory, tier: SensorSourceTier| {
        HardwareSensorNode {
            id: id.into(),
            name: id.into(),
            groups: vec![SensorGroup {
                category,
                rows: vec![SensorRow {
                    id: format!("{id}.input"),
                    label: label.into(),
                    source_tier: tier,
                    value: Some(45.),
                    min: Some(41.),
                    max: Some(60.),
                    ..Default::default()
                }],
            }],
            ..Default::default()
        }
    };
    Arc::new(Report {
        pawnio_status: status,
        nodes: vec![
            node(
                "board",
                "VRM MOS",
                SensorCategory::Temperatures,
                SensorSourceTier::PawnIo,
            ),
            node(
                "gpu",
                "Hot Spot",
                SensorCategory::Temperatures,
                SensorSourceTier::UserMode,
            ),
            node(
                "disk",
                "Power On Hours",
                SensorCategory::Data,
                SensorSourceTier::UserMode,
            ),
        ],
        ..Default::default()
    })
}

#[test]
fn missing_filter_preserves_counts_search_and_original_readings() {
    let mut monitor = Monitor::default();
    let mut panel = Panel::default();
    panel.transition(PawnioStatus::ActiveAttached, &mut None);
    let mut sample = (*report(panel.status.clone())).clone();
    sample.nodes[1].groups[0].rows[0].value = None;
    monitor.accept(Arc::new(sample), &panel);
    monitor.set_all(false);
    monitor.toggle_missing();
    monitor.rebuild();
    assert_eq!(monitor.counts, (2, 3));
    assert_eq!(monitor.lines.len(), 3);
    assert_eq!(monitor.filtered.as_ref().unwrap().nodes[0].id, "gpu");
    monitor.query = "溫度".into();
    monitor.search_changed();
    monitor.rebuild();
    assert_eq!(monitor.counts, (1, 2));
    assert_eq!(monitor.sample().unwrap().nodes.len(), 3);
    monitor.accept(report(panel.status.clone()), &panel);
    monitor.rebuild();
    assert_eq!(monitor.counts, (2, 2));
    assert!(monitor.lines.is_empty());
    monitor.toggle_missing();
    monitor.query.clear();
    monitor.search_changed();
    monitor.rebuild();
    assert_eq!(monitor.lines.len(), 3);
    assert!(
        monitor
            .lines
            .iter()
            .all(|l| matches!(l, Line::Device(_, false)))
    );
}

#[test]
fn search_opens_matching_parents_without_changing_previous_expansion() {
    let mut view = Monitor::default();
    let status = PawnioStatus::ActiveManaged;
    let mut panel = Panel::default();
    panel.transition(status.clone(), &mut None);
    view.accept(report(status), &panel);
    view.set_all(false);
    view.rebuild();
    assert_eq!(view.lines.len(), 3);
    for (q, name, rows) in [
        ("hotspot", "gpu", 3),
        ("VrM", "board", 3),
        ("溫度", "board", 6),
    ] {
        view.query = q.into();
        view.search_changed();
        view.rebuild();
        assert_eq!(view.lines.len(), rows);
        assert!(matches!(
            view.lines.as_slice(),
            [
                Line::Device(0, true),
                Line::Group(0, 0, true, _),
                Line::Reading(0, 0, 0),
                ..
            ]
        ));
        assert_eq!(view.filtered.as_ref().unwrap().nodes[0].name, name);
    }
    view.query.clear();
    view.search_changed();
    view.rebuild();
    assert!(
        view.lines
            .iter()
            .all(|row| matches!(row, Line::Device(_, false)))
    );
    view.set_all(true);
    view.rebuild();
    assert_eq!(view.lines.len(), 9);
}

#[test]
fn late_driver_data_never_restores_its_values_or_extrema_during_teardown() {
    let mut view = Monitor::default();
    let mut panel = Panel::default();
    panel.transition(PawnioStatus::ActiveAttached, &mut None);
    let previous = report(panel.status.clone());
    view.accept(previous.clone(), &panel);
    panel.pending = Some(false);
    view.invalidate(PawnioStatus::Disabled);
    view.accept(previous, &panel);
    view.rebuild();
    let tree = view.filtered.as_ref().unwrap();
    assert_eq!(tree.pawnio_status, PawnioStatus::Disabled);
    let vrm = &tree.nodes[0].groups[0].rows[0];
    assert_eq!((vrm.value, vrm.min, vrm.max), (None, None, None));
    assert_eq!(tree.nodes[1].groups[0].rows[0].value, Some(45.));
    assert!(matches!(view.lines[1], Line::Group(_, _, false, false)));
    view.accept(
        report(PawnioStatus::BlockedByAntiCheat {
            detected: vec!["vgk".into()],
        }),
        &Panel::default(),
    );
    assert_eq!(view.sample().unwrap().pawnio_status, PawnioStatus::Disabled);
}

#[test]
fn active_rebind_never_keeps_a_previous_connections_readings() {
    let mut view = Monitor::default();
    let mut panel = Panel::default();
    panel.transition(PawnioStatus::ActiveManaged, &mut None);
    let old = report(panel.status.clone());
    view.accept(old.clone(), &panel);
    panel.transition(PawnioStatus::ActiveAttached, &mut None);
    // Even an identical Arc must be revalidated on a changed connection.
    view.accept(old, &panel);
    let tree = view.sample().unwrap();
    let r = &tree.nodes[0].groups[0].rows[0];
    assert_eq!((r.value, r.min, r.max), (None, None, None));
    assert_eq!(tree.nodes[1].groups[0].rows[0].value, Some(45.));
    view.accept(report(panel.status.clone()), &panel);
    assert_eq!(
        view.sample().unwrap().nodes[0].groups[0].rows[0].value,
        Some(45.)
    );
}

#[test]
fn freshness_uses_new_samples_not_repaints_or_extrema_resets() {
    let mut view = Monitor {
        interval_ms: 2000,
        ..Default::default()
    };
    let panel = Panel::default();
    let original = report(panel.status.clone());
    view.accept(original.clone(), &panel);
    let start = view.received_at.unwrap();
    view.accept(original.clone(), &panel);
    let mut reset = (*original).clone();
    reset.nodes[1].groups[0].rows[0].min = Some(45.);
    view.accept(Arc::new(reset), &panel);
    assert_eq!(view.received_at, Some(start));
    assert!(!view.delayed(true, start + Duration::from_millis(5999)));
    assert!(view.delayed(true, start + Duration::from_secs(6)));
    assert!(!view.delayed(false, start + Duration::from_secs(10)));
    view.interval_ms = 500;
    assert!(!view.delayed(true, start + Duration::from_secs(2)));
    assert!(view.delayed(true, start + Duration::from_secs(3)));
}

#[test]
fn find_shortcut_focuses_the_sensor_query_without_a_click() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut s = State::default();
    s.monitor.accept(report(PawnioStatus::Disabled), &s.sensors);
    crate::find::request(&ctx, crate::state::Page::Sensors);
    for events in [vec![], vec![egui::Event::Text("Hot Spot".into())]] {
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| show(ui, &mut s));
            },
        );
    }
    assert_eq!(s.monitor.query, "Hot Spot");
    let matches = &s.monitor.filtered.as_ref().unwrap().nodes;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].id, "gpu");
}

#[test]
fn delayed_and_paused_measurements_are_visibly_marked_in_both_languages() {
    use egui::{Pos2, RawInput, Rect, Shape};
    let ctx = egui::Context::default();
    theme::install(&ctx);
    for lang in [Lang::Zh, Lang::En] {
        let mut s = State {
            lang,
            ..Default::default()
        };
        s.monitor.interval_ms = 1000;
        s.monitor.accept(report(PawnioStatus::Disabled), &s.sensors);
        s.monitor.received_at = Some(Instant::now() - Duration::from_secs(8));
        for live in [true, false] {
            s.sensors.live = live;
            let output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 555.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| show(ui, &mut s));
                },
            );
            let visible = |label: &str| {
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, Shape::Text(t)
                        if t.galley.text().contains(label) && !t.galley.elided)
                })
            };
            assert!(visible(lang.t("上次讀數", "Last value")));
            assert_eq!(visible(lang.t("延遲", "Delayed")), live);
        }
    }
}

#[test]
fn virtual_table_handles_narrow_and_desktop_layouts() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut s = State::default();
    s.monitor.interval_ms = 1000;
    s.sensors
        .transition(PawnioStatus::ActiveAttached, &mut s.snapshot);
    let mut data = (*report(s.sensors.status.clone())).clone();
    data.nodes[0].groups[0]
        .rows
        .resize(4096, SensorRow::default());
    s.monitor.accept(Arc::new(data), &s.sensors);
    for (lang, width) in [(Lang::En, 765.), (Lang::Zh, 1076.)] {
        s.lang = lang;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(width, 520.),
            )),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let end = ui.max_rect().right();
                show(ui, &mut s);
                assert!(
                    ui.min_rect().right() <= end + 1.,
                    "{}",
                    ui.min_rect().right() - end
                );
            });
        });
        assert!(output.shapes.len() < 600);
        assert!(s.monitor.lines.len() > 4096);
    }
}

#[test]
fn narrow_toolbar_clicks_apply_to_the_intended_control_in_both_languages() {
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};
    for lang in [Lang::En, Lang::Zh] {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut s = State {
            lang,
            ..Default::default()
        };
        s.monitor.interval_ms = 1000;
        s.sensors
            .transition(PawnioStatus::ActiveAttached, &mut s.snapshot);
        s.monitor
            .accept(report(s.sensors.status.clone()), &s.sensors);
        let click = |s: &mut State, label: &str| {
            let mut frame = |events| {
                ctx.run(
                    RawInput {
                        events,
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 555.))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| show(ui, s));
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
                        assert!(!t.galley.elided && draw.clip_rect.contains(pos), "{label}");
                        Some(pos)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| panic!("Missing label {label}"));
            let mouse = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            for event in [Event::PointerMoved(pos), mouse(true), mouse(false)] {
                frame(vec![event]);
            }
            frame(vec![]);
        };
        click(&mut s, "500 ms");
        assert!(matches!(
            s.actions.pop(),
            Some(Action::SensorPeriod(Some(500)))
        ));
        click(&mut s, lang.t("缺值 0", "Missing 0"));
        assert!(s.monitor.missing_only && s.monitor.lines.is_empty());
        click(&mut s, lang.t("缺值 0", "Missing 0"));
        assert!(!s.monitor.missing_only);
        click(&mut s, lang.t("暫停", "Pause"));
        assert!(matches!(s.actions.pop(), Some(Action::SensorPeriod(None))));
        click(&mut s, lang.t("重設 Min/Max", "Reset Min/Max"));
        assert!(matches!(s.actions.pop(), Some(Action::ResetExtrema)));
        click(&mut s, lang.t("全部摺疊", "Collapse all"));
        assert_eq!(s.monitor.lines.len(), 3);
        click(&mut s, lang.t("全部展開", "Expand all"));
        assert_eq!(s.monitor.lines.len(), 9);
        click(&mut s, "gpu");
        assert_eq!(s.monitor.lines.len(), 7);
        click(&mut s, lang.t("複製報表", "Copy"));
        assert!(s.monitor.copied.is_some());
    }
}
