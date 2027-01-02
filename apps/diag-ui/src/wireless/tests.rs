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
fn lan_alarms_reuse_alerts_and_completed_evidence_does_not_reopen() {
    let mut p = Panel::default();
    for (i, kind) in [
        Kind::LanLinkFlap,
        Kind::LanSpeedDrop,
        Kind::LanControllerDropout,
    ]
    .into_iter()
    .enumerate()
    {
        let mut item = dropout(i as u64 + 1);
        Arc::make_mut(&mut item).kind = kind;
        p.accept(item.clone(), true);
        Arc::make_mut(&mut item).lan_recovery_ms = Some(2000);
        p.accept(item.clone(), true);
        assert_eq!(p.alert.as_deref().unwrap().lan_recovery_ms, Some(2000));
        assert_eq!(p.alert.take().unwrap().kind, kind);
        let snapshot = Arc::make_mut(&mut item).snapshot.as_mut().unwrap();
        snapshot.window_complete = true;
        snapshot.lan_mib_delta = Some(diag_model::LanMibCounters {
            in_errors: 3,
            ..Default::default()
        });
        p.accept(item, true);
        assert!(p.alert.is_none());
        assert_eq!(
            p.history[0]
                .snapshot
                .as_ref()
                .unwrap()
                .lan_mib_delta
                .as_ref()
                .unwrap()
                .in_errors,
            3
        );
    }
    p.accept(
        Arc::new(Incident {
            id: 4,
            kind: Kind::LanLinkRestored,
            ..Default::default()
        }),
        true,
    );
    assert!(p.alert.is_none());
    assert_eq!(p.history.len(), 4);
}

#[test]
fn inspection_groups_lan_first_and_keeps_absent_counters_unknown() {
    use diag_model::{LanAdapterInfo, LanOperStatus};
    let ctx = Context::default();
    theme::install(&ctx);
    let mut d = LanAdapterInfo {
        name: "Ethernet".into(),
        is_present: true,
        max_capability_mbps: Some(2500),
        chipset_hint: Some("Intel I225-V".into()),
        driver_date: Some("2026-01-02".into()),
        ..Default::default()
    };
    d.set_link(LanOperStatus::Up, Some(100));
    let out = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(752., 880.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                inspection::devices(
                    ui,
                    Lang::En,
                    std::slice::from_ref(&d),
                    &[],
                    &[],
                    &[Default::default()],
                );
            });
        },
    );
    let texts = out
        .shapes
        .iter()
        .filter_map(|item| {
            let Shape::Text(t) = &item.shape else {
                return None;
            };
            Some(t.galley.text())
        })
        .collect::<Vec<_>>();
    let index = |term: &str| {
        texts
            .iter()
            .position(|s| s.starts_with(term))
            .unwrap_or_else(|| panic!("missing {term} in {texts:?}"))
    };
    assert!(index("Ethernet (LAN)") < index("Wi-Fi"));
    assert!(index("Wi-Fi") < index("Bluetooth controllers"));
    assert!(index("Bluetooth controllers") < index("USB issues"));
    assert!(texts.contains(&"Intel I225-V") && texts.contains(&"2026-01-02"));
    assert!(texts.contains(&"100 Mbps") && texts.contains(&"Max 2.5 Gbps"));
    assert!(!texts.contains(&"0 / 0"));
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
    assert!(render(&mut s).contains("開始測試"));
    assert!(s.actions.is_empty());
    s.wireless.tab = Tab::Watch;
    s.wireless.accept(dropout(9), false);
    s.wireless.selected = Some(9);
    let out = render(&mut s);
    assert!(out.contains("匯出現場快照") && out.contains("N/A"), "{out}");
    assert!(s.actions.is_empty());
}
