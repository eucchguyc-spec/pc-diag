use super::*;
use diag_model::{
    KnownErrorMatchCriteria, LanMibCounters, WirelessDiagnosticsReport, builtin_known_errors_index,
};

fn lan(rate: u64) -> Medium {
    Medium::WiredLan {
        name: "Ethernet".into(),
        link_speed_mbps: Some(rate),
    }
}
fn wifi(rssi: i32) -> Medium {
    Medium::Wifi {
        name: "Wi-Fi".into(),
        ssid: None,
        rssi_dbm: Some(rssi),
        link_speed_mbps: Some(866),
    }
}
fn local(medium: Medium, errors: u64, cpu: f64) -> PingLocalSnapshot {
    PingLocalSnapshot {
        medium,
        mib: Some(LanMibCounters {
            in_errors: errors,
            ..Default::default()
        }),
        cpu_total_pct: Some(20.),
        cpu_max_core_pct: Some(cpu),
    }
}
fn new(medium: Medium, n: usize) -> PingWindow {
    PingWindow::new(
        PingTestConfig {
            max_ring_samples: n,
            ..Default::default()
        },
        PingRoute {
            medium,
            ..Default::default()
        },
        PingTestMode::Quick1Min,
        60,
    )
}
fn push(w: &mut PingWindow, ms: i64, g: Option<f64>, p: Option<f64>, l: PingLocalSnapshot) {
    w.push(
        PingSample {
            seq: w.total + 1,
            timestamp_ms: ms,
            gateway_rtt_ms: g,
            public_rtt_ms: p,
            ..Default::default()
        },
        l,
        |v| v.to_string(),
    );
}

#[test]
fn percentiles_ignore_loss_and_jitter_uses_time_order() {
    let s = target_stats([Some(4.), None, Some(0.), Some(7.), Some(1.)], 1);
    assert_eq!((s.sent, s.received, s.loss_pct), (5, 4, 20.));
    assert_eq!(
        (s.min_ms, s.avg_ms, s.p50_ms, s.p95_ms, s.p99_ms, s.max_ms),
        (Some(0.), Some(3.), Some(2.5), Some(7.), Some(7.), Some(7.))
    );
    assert_eq!(s.jitter_ms, Some(17. / 3.));
    let s = target_stats((1..=100).rev().map(|n| Some(f64::from(n))), 0);
    assert_eq!(
        (s.p50_ms, s.p95_ms, s.p99_ms),
        (Some(50.5), Some(95.), Some(99.))
    );
    let none = target_stats([None, None], 2);
    assert_eq!(none.loss_pct, 100.);
    assert!(none.p95_ms.is_none() && none.jitter_ms.is_none());
    assert_eq!(target_stats([], 0), Stats::default());
}

#[test]
fn rolling_baseline_excludes_current_and_timeouts() {
    let mut b = Baseline::default();
    assert_eq!(b.advance(Some(1.)), None);
    assert_eq!(b.advance(None), Some(1.));
    for _ in 0..30 {
        b.advance(Some(3.));
    }
    assert_eq!(b.advance(Some(43.)), Some(3.));
    assert!(is_spike(Some(43.), Some(3.), 40.));
    assert!(!is_spike(Some(42.), Some(3.), 40.));
    assert!(!is_spike(Some(5.), Some(0.5), 1.));
    assert!(is_spike(None, None, 40.));
    assert!(!is_spike(Some(85.), None, 40.));
    assert_eq!(b.0.len(), 30);
}

#[test]
fn ring_evicts_spikes_and_counters_together() {
    let mut w = new(lan(2500), 3);
    w.route.custom_ip = Some("127.0.0.1".into());
    for i in 1..=7 {
        w.push(
            PingSample {
                seq: i,
                timestamp_ms: i as i64 * 200,
                gateway_rtt_ms: (i != 1).then_some(1.),
                public_rtt_ms: (i != 6).then_some(11.),
                custom_rtt_ms: (i != 7).then_some(30.),
                ..Default::default()
            },
            local(lan(2500), 0, 50.),
            |v| v.to_string(),
        );
    }
    let r = w.report(1.4, false);
    assert_eq!(r.samples_total, 7);
    assert_eq!(r.samples[0].seq, 5);
    assert_eq!(r.gateway.sent, 3);
    assert_eq!(r.gateway.spike_count, 0);
    assert_eq!(r.public.spike_count, 1);
    assert_eq!(r.custom.unwrap().spike_count, 1);
    assert_eq!(r.spikes.len(), 2);
    assert_eq!(r.spikes[1].target_kind, Target::Custom);
    assert_eq!(r.spikes[1].rtt_ms, None);
}

#[test]
fn five_outcomes_use_synchronous_evidence_and_not_an_unrelated_cpu_reading() {
    let mut w = new(lan(2500), 100);
    for i in 0..31 {
        push(
            &mut w,
            i * 200,
            Some(1.),
            Some(10.),
            local(lan(2500), 2, 99.),
        );
    }
    assert_eq!(w.report(6., false).verdict.category, Category::Healthy);
    push(&mut w, 6500, Some(1.), Some(55.), local(lan(2500), 2, 99.));
    assert_eq!(
        w.report(7., false).verdict.category,
        Category::IspOrExternalRoute
    );
    push(&mut w, 6700, Some(50.), None, local(lan(100), 3, 50.));
    let r = w.report(7., false);
    assert_eq!(r.verdict.category, Category::LocalLanOrCable);
    let both = &r.spikes[1];
    assert_eq!(both.target_kind, Target::Both);
    assert!(
        both.speed_dropped
            && both.mib_delta.unwrap().in_errors == 1
            && both.public_rtt_ms.is_none()
    );
    assert!(r.verdict.evidence.iter().any(|s| s.contains("MIB")));
    push(&mut w, 6900, None, Some(60.), local(lan(100), 3, 98.));
    assert_eq!(
        w.report(7., false).verdict.category,
        Category::LocalSystemCpuLoad
    );
    let mut w = new(wifi(-50), 100);
    push(&mut w, 0, Some(1.), Some(8.), local(wifi(-50), 0, 50.));
    push(&mut w, 1000, Some(50.), Some(60.), local(wifi(-68), 0, 50.));
    let (min, max, seq) = w.pending_range(0, 1000).unwrap();
    assert_eq!((min, max, seq), (-4000, 6000, 2));
    let events =
        [(4000, true), (4001, true), (6000, false), (6001, false)].map(|(ms, scan)| NearbyEvent {
            timestamp_ms: ms,
            wifi_scan_or_roam: scan,
            label: ms.to_string(),
        });
    w.attach(0, seq, &events);
    let r = w.report(2., false);
    assert_eq!(r.verdict.category, Category::LocalWifiOrScan);
    assert_eq!(r.spikes[0].correlated_events, ["4000", "6000"]);
    assert!(r.spikes[0].wifi_scan_detected);
    assert_eq!(r.spikes[0].rssi_drop_dbm, Some(18));
    assert!(w.pending_range(seq, 10000).is_none());
}

#[test]
fn consecutive_gateway_anomalies_have_to_share_a_period_and_be_wifi() {
    assert!(periodic_scan_detected([0, 55000, 120000, 180000]));
    assert!(periodic_scan_detected([0, 115000, 240000]));
    assert!(!periodic_scan_detected([0, 60000, 180000]));
    assert!(!periodic_scan_detected([0, 54000, 114000]));
    assert!(!periodic_scan_detected([0, 60000]));
    for medium in [wifi(-55), lan(1000)] {
        let mut w = new(medium.clone(), 10);
        for ms in [0, 60000, 120000, 180000] {
            push(&mut w, ms, None, Some(12.), local(medium.clone(), 0, 4.));
        }
        let v = w.report(180., false).verdict;
        assert_eq!(
            v.periodic_scan_detected,
            matches!(medium, Medium::Wifi { .. })
        );
        if v.periodic_scan_detected {
            assert!(v.headline.contains("WLAN-AutoConfig"));
        }
    }
}

#[test]
fn legacy_reports_and_targets() {
    let old: WirelessDiagnosticsReport = serde_json::from_str(r#"{"days":14}"#).unwrap();
    assert!(old.lan_adapters.is_empty());
    for target in ["1.1.1.1", "router.home", "game.example.com.", "localhost"] {
        assert!(
            PingTestConfig {
                public_target: target.into(),
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
    }
    for bad in [
        "bad name",
        "1.2.3.4:80",
        "999.2.1.1",
        "https://host",
        "224.0.0.1",
        "0.0.0.0",
        "a|b",
    ] {
        assert!(
            PingTestConfig {
                public_target: bad.into(),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }
}

#[test]
fn curated_lan_rules_match_exact_channels_and_providers() {
    for (source, event, id) in [
        ("e2fexpress", 27, "lan-e2fexpress-27"),
        ("e2fnexpress", 27, "lan-e2fnexpress-27"),
        ("Microsoft-Windows-NDIS", 10400, "ndis-10400"),
        ("rt640x64", 1, "lan-rt640x64-link"),
        ("rt25cx21", 27, "lan-rt25cx21-link"),
        ("LAN_SPEED_100_MBPS", 0, "lan-speed-100-mbps"),
    ] {
        let q = KnownErrorMatchCriteria {
            event_channel: Some("System".into()),
            event_id: Some(event),
            keyword_contains: Some(source.into()),
            ..Default::default()
        };
        let hit = builtin_known_errors_index().find(&q).unwrap();
        assert_eq!(hit.id, id);
        assert_eq!(hit.source, "curated");
    }
}

#[test]
fn split_route_and_repetitive_echo_loss_do_not_implicate_the_wire() {
    let mut w = new(lan(1000), 50);
    w.route.split_route = true;
    for i in 0..30 {
        push(
            &mut w,
            i * 200,
            Some(0.),
            (i % 5 != 4).then_some(55.),
            local(lan(1000), 0, 100.),
        );
    }
    let r = w.report(6., false);
    assert_eq!(r.verdict.category, Category::IspOrExternalRoute);
    assert!(r.verdict.headline.contains("VPN"));
    assert!(r.verdict.evidence.iter().any(|s| s.contains("每 5 輪")));
    assert_eq!(r.public.loss_pct, 20.);
    assert!(!r.verdict.periodic_scan_detected);
}

#[test]
fn hour_window_stays_bounded_during_complete_outage_and_live_view_is_small() {
    let mut w = new(lan(1000), 18000);
    w.route.custom_ip = Some("192.0.2.2".into());
    for i in 0..18050 {
        let missing = i >= 17900;
        w.push(
            PingSample {
                seq: i + 1,
                timestamp_ms: (i * 200) as i64,
                gateway_rtt_ms: (!missing).then_some(0.),
                public_rtt_ms: (!missing).then_some(22.),
                custom_rtt_ms: (!missing).then_some(15.),
                ..Default::default()
            },
            local(lan(1000), 1, 55.),
            |v| v.to_string(),
        );
    }
    let live = w.report(3610., true);
    let final_report = w.report(3610., false);
    assert_eq!(final_report.samples.len(), 18000);
    assert_eq!(final_report.samples[0].seq, 51);
    assert_eq!(final_report.spikes.len(), 300);
    assert_eq!(final_report.gateway.spike_count, 150);
    assert_eq!(live.gateway, final_report.gateway);
    assert_eq!(live.spike_events, 300);
    assert_eq!(live.samples.len(), 600);
    assert_eq!(live.spikes.len(), 256);
    assert_eq!(live.samples.last().unwrap().seq, 18050);
    assert_eq!(live.spikes.last().unwrap().seq, 18050);
}

#[test]
fn unknown_or_disappearing_interface_and_isolated_game_loss_need_more_evidence() {
    let mut w = new(lan(1000), 100);
    w.route.custom_ip = Some("192.0.2.1".into());
    for i in 1..=3 {
        w.push(
            PingSample {
                seq: i,
                timestamp_ms: i as i64 * 200,
                gateway_rtt_ms: Some(1.),
                public_rtt_ms: Some(11.),
                custom_rtt_ms: None,
                ..Default::default()
            },
            local(lan(1000), 0, 4.),
            |v| v.to_string(),
        );
    }
    assert_eq!(
        w.report(1., false).verdict.category,
        Category::MixedOrInconclusive
    );
    push(&mut w, 800, None, None, local(Medium::Unknown, 0, 5.));
    assert_eq!(
        w.report(1., false).verdict.category,
        Category::MixedOrInconclusive
    );
    let mut w = new(lan(1000), 4);
    push(&mut w, 0, None, None, local(lan(1000), 0, 5.));
    let r = w.report(0.2, false);
    assert_eq!(r.verdict.category, Category::MixedOrInconclusive);
    assert_eq!(r.spike_events, 1);
    assert_eq!(r.gateway.loss_pct, 100.);
}
