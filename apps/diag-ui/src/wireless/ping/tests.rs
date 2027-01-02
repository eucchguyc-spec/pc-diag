//! No sockets, DNS or filesystem writes.
use super::*;
use diag_model::{PingSample, PingTargetKind, SpikeEventRecord};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

fn state(lang: Lang) -> State {
    let mut s = State {
        lang,
        page: crate::state::Page::Wireless,
        ..Default::default()
    };
    s.wireless.open_ping();
    s
}

fn draw(ctx: &Context, s: &mut State, h: f32, events: Vec<Event>) -> egui::FullOutput {
    ctx.run(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(752., h))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let width = ui.available_width();
                crate::wireless::show(ui, s);
                assert!(
                    ui.min_rect().width() <= width + 1.,
                    "{} > {width}",
                    ui.min_rect().width()
                );
            });
        },
    )
}

fn find(out: &egui::FullOutput, label: &str) -> Option<Pos2> {
    out.shapes.iter().find_map(|item| {
        if let Shape::Text(t) = &item.shape
            && t.galley.text() == label
        {
            let pos = t.pos + t.galley.size() * 0.5;
            if !t.galley.elided && item.clip_rect.contains(pos) {
                return Some(pos);
            }
        }
        None
    })
}
fn click(ctx: &Context, s: &mut State, label: &str) {
    let out = draw(ctx, s, 420., vec![]);
    let pos = find(&out, label).unwrap_or_else(|| panic!("clipped or missing {label}"));
    let key = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [Event::PointerMoved(pos), key(true), key(false)] {
        draw(ctx, s, 420., vec![event]);
    }
}

#[test]
fn regular_user_can_request_tests_and_finish_background_without_cancelling() {
    for l in [Lang::En, Lang::Zh] {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut s = state(l);
        assert!(!s.admin);
        draw(&ctx, &mut s, 420., vec![]);
        assert!(s.actions.is_empty());
        click(&ctx, &mut s, "100 ms");
        assert_eq!(s.ping.config.interval_ms, 100);
        click(&ctx, &mut s, l.t("背景長駐側錄", "Background monitor"));
        assert_eq!(s.ping.mode, Mode::BackgroundMonitor);
        click(&ctx, &mut s, l.t("開始測試", "Start test"));
        assert!(matches!(s.actions.as_slice(), [Action::StartPing]));
        s.actions.clear();
        s.job = Some(Job::Ping);
        let flag = Arc::new(AtomicBool::new(false));
        s.ping.begin(flag.clone());
        click(&ctx, &mut s, l.t("停止", "Stop"));
        assert!(matches!(s.actions.pop(), Some(Action::StopPing)));
        assert!(!flag.load(Ordering::Acquire));
        click(&ctx, &mut s, l.t("完成並結算報告", "Finish & report"));
        assert!(matches!(s.actions.pop(), Some(Action::FinishPing)));
        assert!(s.ping.finish() && flag.load(Ordering::Acquire));
        assert!(!s.ping.finish());
        s.ping.progress = Some(Arc::new(Report {
            collecting_events: true,
            ..Default::default()
        }));
        click(&ctx, &mut s, l.t("停止", "Stop"));
        assert!(matches!(s.actions.pop(), Some(Action::StopPing)));
        s.ping.retire();
        assert!(!s.ping.finishing());
    }
}

#[test]
fn entry_only_requests_route_and_unsaved_limits_are_used_in_memory() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        page: crate::state::Page::Wireless,
        ..Default::default()
    };
    s.wireless.report = Some(Arc::default());
    click(&ctx, &mut s, "Ping spikes");
    assert!(matches!(s.actions.as_slice(), [Action::ProbePing]));
    s.actions.clear();
    click(&ctx, &mut s, "500 ms");
    let ctrl = DiagController::new(
        diag_core::AppConfig::default(),
        diag_core::PortablePaths::current().unwrap(),
    );
    assert!(s.ping.pending());
    assert!(!s.ping.poll(&ctrl, false, false, true));
    assert!(s.ping.poll(&ctrl, false, true, true));
    assert!(!s.ping.pending() && s.ping.temporary);
    assert_eq!(s.ping.config.interval_ms, 500);
    assert!(s.actions.is_empty());
}

#[test]
fn invalid_targets_and_other_jobs_do_not_start_traffic() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state(Lang::En);
    s.ping.config.public_target = "invalid host;".into();
    assert!(!s.ping.ready());
    click(&ctx, &mut s, "Start test");
    s.ping.config = Config::default();
    s.job = Some(Job::Snapshot);
    click(&ctx, &mut s, "Start test");
    assert!(s.actions.is_empty());
    s.ping.begin(Arc::default());
    assert!(!s.ping.finish());
}

#[test]
fn split_route_is_not_labeled_as_a_single_card() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state(Lang::En);
    s.ping.preview = Some(Route {
        public_ip: "1.1.1.1".into(),
        gateway: "192.168.0.1".into(),
        split_route: true,
        medium: Medium::WiredLan {
            name: "Ethernet".into(),
            link_speed_mbps: Some(2500),
        },
        ..Default::default()
    });
    let out = draw(&ctx, &mut s, 420., vec![]);
    assert!(find(&out, "LAN 2.5 Gbps · Split route · Gateway 192.168.0.1").is_some());
    s.ping.preview.as_mut().unwrap().medium = Medium::Wifi {
        name: "Wireless".into(),
        ssid: None,
        rssi_dbm: Some(-58),
        link_speed_mbps: Some(866),
    };
    let out = draw(&ctx, &mut s, 420., vec![]);
    assert!(find(&out, "Wi-Fi · -58 dBm · Split route · Gateway 192.168.0.1").is_some());
    assert!(s.actions.is_empty());
}

#[test]
fn failed_icmp_partial_report_can_be_exported_and_never_shows_healthy() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state(Lang::En);
    let error = "IcmpSendEcho2 failed".to_owned();
    let mut report = Report {
        error: Some(error.clone()),
        warnings: vec![error.clone()],
        samples_total: 6,
        ..Default::default()
    };
    report.verdict.category = Category::Healthy;
    report.verdict.headline = "Healthy".into();
    s.ping.accept(Arc::new(report));
    let out = draw(&ctx, &mut s, 900., vec![]);
    assert!(find(&out, "Failed · partial results").is_some());
    assert!(find(&out, &error).is_some());
    assert!(find(&out, "Stable latency").is_none());
    click(&ctx, &mut s, "Export report");
    assert!(matches!(s.actions.pop(), Some(Action::ExportPing)));
}

#[test]
fn large_history_draws_recent_rows_and_keeps_distinct_loss_and_latency() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state(Lang::En);
    let samples = (0_u64..18000)
        .map(|seq| PingSample {
            seq,
            timestamp_ms: 1_700_000_000_000 + (seq as i64) * 200,
            gateway_rtt_ms: (!seq.is_multiple_of(9)).then_some(1.),
            public_rtt_ms: Some(44.),
            public_baseline_ms: Some(4.),
            gateway_baseline_ms: Some(1.),
            ..Default::default()
        })
        .collect();
    let spike = SpikeEventRecord {
        timestamp_local: "2027-01-02 12:00:03.040".into(),
        target_kind: PingTargetKind::Both,
        public_rtt_ms: Some(44.),
        ..Default::default()
    };
    let mut report = Report {
        samples,
        spikes: vec![spike; 18000],
        spike_events: 18000,
        route: Route {
            gateway: "192.168.1.1".into(),
            public_ip: "1.1.1.1".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    report.verdict.headline = "test".into();
    s.ping.accept(Arc::new(report));
    let out = draw(&ctx, &mut s, 960., vec![]);
    assert!(find(&out, "Loss / 44.0 ms").is_some());
    let rows = out
        .shapes
        .iter()
        .filter(|shape| matches!(&shape.shape,Shape::Text(t)if t.galley.text()=="Both"))
        .count();
    assert!((1..20).contains(&rows), "{rows} rows drawn");
    click(&ctx, &mut s, "Export report");
    assert!(matches!(s.actions.as_slice(), [Action::ExportPing]));
}
