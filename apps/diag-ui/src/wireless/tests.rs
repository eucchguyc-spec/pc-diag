use super::*;
use egui::{Pos2, RawInput, Rect, Shape, vec2};

fn dropout(id: u64) -> Arc<Incident> {
    Arc::new(Incident {
        id,
        kind: Kind::ControllerDropout,
        trigger: "Wi-Fi 控制器失聯".into(),
        snapshot: Some(Default::default()),
        ..Default::default()
    })
}

#[test]
fn one_alert_per_dropout_and_none_for_peers_or_manual_stop() {
    let mut p = Panel::default();
    p.accept(
        Arc::new(Incident {
            id: 1,
            kind: Kind::PeripheralDisconnect,
            ..Default::default()
        }),
        true,
    );
    assert!(p.alert.is_none());
    p.accept(dropout(2), true);
    assert_eq!(p.alert.take().unwrap().id, 2);
    let mut event = dropout(2);
    Arc::make_mut(&mut event)
        .snapshot
        .as_mut()
        .unwrap()
        .window_complete = true;
    p.accept(event, true);
    assert!(p.alert.is_none() && p.history[0].snapshot.as_ref().unwrap().window_complete);
    p.accept(dropout(3), false);
    p.accept(dropout(3), true);
    assert!(p.alert.is_none());
    p.stopping = true;
    p.accept(dropout(4), true);
    assert!(p.alert.is_none());
    assert_eq!(p.history.len(), 4);
}

#[test]
fn desktop_inspection_and_ping_are_read_only_and_incident_details_offer_export() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        page: Page::Wireless,
        ..Default::default()
    };
    let render = |s: &mut State| {
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(770., 480.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| show(ui, s));
            },
        );
        out.shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    render(&mut s);
    assert!(matches!(
        s.actions.as_slice(),
        [Action::Wireless(Command::Inspect)]
    ));
    s.actions.clear();
    s.wireless.tab = Tab::Ping;
    assert!(render(&mut s).contains("Batch 3"));
    assert!(s.actions.is_empty());
    s.wireless.tab = Tab::Watch;
    s.wireless.accept(dropout(9), false);
    s.wireless.selected = Some(9);
    let out = render(&mut s);
    assert!(out.contains("匯出現場快照") && out.contains("N/A"), "{out}");
    assert!(s.actions.is_empty());
}
