use super::*;
use chrono::{DateTime, Utc};
use diag_events::UsbPnpEvidence;
use diag_model::{
    DeviceEntry, DeviceHealthStatus, DeviceSubsystem, DiagnosticTag, UsbDeviceDetail,
    UsbEventAnomaly,
};
use std::{sync::atomic::AtomicUsize, time::Duration};

const MOUSE: &str = r"USB\VID_046D&PID_C52B\A";
const MOVED: &str = r"USB\VID_046D&PID_C52B\B";
const FUNCTION: &str = r"USB\VID_046D&PID_C52B&MI_00\F";

fn at(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap()
}
fn report(ms: i64, ids: &[&str]) -> Report {
    Report {
        collected_at_utc: at(ms),
        devices: ids
            .iter()
            .map(|&id| DeviceEntry {
                instance_id: id.into(),
                friendly_name: "Input device".into(),
                subsystem: DeviceSubsystem::Usb,
                status: DeviceHealthStatus::Healthy,
                usb_detail: Some(UsbDeviceDetail {
                    vid: Some("046D".into()),
                    pid: Some("C52B".into()),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}
fn observe(history: &mut History, ms: i64, ids: &[&str]) -> Shared {
    history.merge(report(ms, ids), UsbPnpEvidence::default(), true)
}
fn count(report: &Report) -> u32 {
    report.devices[0]
        .usb_detail
        .as_ref()
        .unwrap()
        .recent_disconnect_count
}

#[test]
fn three_complete_reconnections_in_sixty_seconds_create_one_live_storm_before_log_delivery() {
    let mut history = History::default();
    let first = observe(&mut history, 0, &[MOUSE, FUNCTION]);
    assert!(first.live_delta.is_none());
    for i in 0..3 {
        let off = observe(&mut history, i * 10_000 + 100, &[]);
        assert_eq!(off.live_delta.as_ref().unwrap().disconnected_ids.len(), 2);
        let on = observe(&mut history, i * 10_000 + 200, &[MOUSE, FUNCTION]);
        assert_eq!(on.live_delta.as_ref().unwrap().newly_connected_ids.len(), 2);
        let parent = on.devices.iter().find(|d| d.instance_id == MOUSE).unwrap();
        let child = on
            .devices
            .iter()
            .find(|d| d.instance_id == FUNCTION)
            .unwrap();
        assert_eq!(
            parent.usb_detail.as_ref().unwrap().recent_disconnect_count,
            i as u32 + 1
        );
        assert_eq!(
            child.usb_detail.as_ref().unwrap().recent_disconnect_count,
            0
        );
        assert_eq!(
            on.tags.contains(&DiagnosticTag::UsbErrorOrDisconnect),
            i >= 2
        );
    }
    let on = observe(&mut history, 25_000, &[MOUSE]);
    assert_eq!(count(&on), 3);
    assert_eq!(on.usb_error_count, 1);
    assert_eq!(on.recent_usb_events.len(), 1);
    let event = &on.recent_usb_events[0];
    assert_eq!(event.kind, "UsbDisconnectStorm");
    assert_eq!(event.occurrences, 3);
    assert!(event.event_record_id.is_none());

    // Once the same three cycles land in the log, preserve native coordinates
    // and avoid counting the same observed cycles a second time.
    let native = UsbEventAnomaly {
        channel: "System".into(),
        event_id: 410,
        event_record_id: Some(817),
        ..event.clone()
    };
    let logs = UsbPnpEvidence {
        events: vec![native],
        disconnect_counts: BTreeMap::from([(MOUSE.into(), 3)]),
        disconnect_times: BTreeMap::from([(MOUSE.into(), vec![at(151), at(10_151), at(20_151)])]),
        ..Default::default()
    };
    let combined = history.merge(report(30_000, &[MOUSE]), logs, true);
    assert_eq!(count(&combined), 3);
    assert_eq!(combined.recent_usb_events.len(), 1);
    assert_eq!(combined.recent_usb_events[0].event_record_id, Some(817));
}

use std::collections::BTreeMap;

#[test]
fn overlapping_native_windows_do_not_double_count_the_last_reconnection() {
    let mut history = History::default();
    observe(&mut history, 0, &[MOUSE]);
    for t in [1_000, 4_000, 7_000] {
        observe(&mut history, t, &[]);
        observe(&mut history, t + 100, &[MOUSE]);
    }
    // The 7s timestamp lies inside both the second and third live windows.
    // Consuming it ahead of the 1.5s record strands the third observation.
    let native = UsbPnpEvidence {
        disconnect_counts: BTreeMap::from([(MOUSE.into(), 3)]),
        disconnect_times: BTreeMap::from([(MOUSE.into(), vec![at(1_000), at(1_500), at(7_000)])]),
        ..Default::default()
    };
    let merged = history.merge(report(8_000, &[MOUSE]), native.clone(), true);
    assert_eq!(count(&merged), 3);
    assert_eq!(
        count(&history.merge(report(9_000, &[MOUSE]), native, true)),
        3
    );
}

#[test]
fn storm_window_is_inclusive_without_rounding_in_the_next_tick() {
    let mut history = History::default();
    observe(&mut history, 0, &[MOUSE]);
    for t in [100, 30_000] {
        observe(&mut history, t, &[]);
        observe(&mut history, t + 50, &[MOUSE]);
    }
    observe(&mut history, 60_000, &[]);
    let mut current = report(60_100, &[MOUSE]);
    current.collected_at_utc += chrono::TimeDelta::nanoseconds(100);
    let result = history.merge(current, Default::default(), true);
    assert_eq!(count(&result), 3);
    assert!(!result.tags.contains(&DiagnosticTag::UsbErrorOrDisconnect));
}

#[test]
fn migrated_ports_keep_unique_vid_pid_but_spaced_edges_do_not_trigger() {
    let mut h = History::default();
    observe(&mut h, 0, &[MOUSE]);
    observe(&mut h, 100, &[]);
    assert_eq!(count(&observe(&mut h, 200, &[MOVED])), 1);
    observe(&mut h, 31_000, &[]);
    observe(&mut h, 31_900, &[MOUSE]);
    observe(&mut h, 64_000, &[]);
    let slow = observe(&mut h, 65_000, &[MOVED]);
    assert_eq!(count(&slow), 3);
    assert_eq!(slow.usb_error_count, 0);
    assert!(!slow.tags.contains(&DiagnosticTag::UsbErrorOrDisconnect));
    observe(&mut h, 66_000, &[]);
    let fast = observe(&mut h, 66_900, &[MOVED]);
    assert_eq!(count(&fast), 4);
    assert!(fast.tags.contains(&DiagnosticTag::UsbErrorOrDisconnect));
}

#[test]
fn no_false_unplug_for_missing_partial_inventory_or_case_change() {
    let mut h = History::default();
    observe(&mut h, 0, &[MOUSE]);
    let mut transient = report(200, &[]);
    transient.inventory_complete = false;
    let incomplete = h.merge(transient, Default::default(), true);
    assert!(!incomplete.inventory_complete);
    assert!(incomplete.live_delta.is_none());
    assert_eq!(incomplete.total_devices, 1);
    let id = MOUSE.to_ascii_lowercase();
    let mut issue = report(300, &[&id]);
    issue.devices[0].status = DeviceHealthStatus::Problem {
        problem_code: 28,
        code_name: "CM_PROB_FAILED_INSTALL".into(),
    };
    let r = h.merge(issue.clone(), Default::default(), true);
    let delta = r.live_delta.as_ref().unwrap();
    assert!(delta.disconnected_ids.is_empty() && delta.newly_connected_ids.is_empty());
    assert_eq!(delta.newly_problem_ids, [id]);
    assert_eq!(r.missing_driver_count, 1);
    assert!(r.tags.contains(&DiagnosticTag::MissingDeviceDriver));
    assert_eq!(count(&r), 0);
    let same = h.merge(issue, Default::default(), true);
    assert!(
        same.live_delta
            .as_ref()
            .unwrap()
            .newly_problem_ids
            .is_empty()
    );
}

#[test]
fn umdf_boot_timing_uses_the_exact_present_instance_and_preserves_the_original_warning() {
    let display = r"ROOT\DISPLAY\0000";
    let mut inventory = report(10_000, &[MOUSE, display]);
    let device = &mut inventory.devices[1];
    device.subsystem = DeviceSubsystem::Display;
    device.friendly_name = "Example Virtual Display".into();
    device.usb_detail = None;
    let logs = UsbPnpEvidence {
        events: vec![boot_219(&display.to_ascii_lowercase())],
        ..Default::default()
    };
    let result = History::default().merge(inventory, logs, false);
    assert_eq!(result.usb_device_count, 1);
    assert_eq!(result.usb_error_count, 0);
    assert!(!result.tags.contains(&DiagnosticTag::UsbErrorOrDisconnect));
    assert_eq!(result.recent_usb_events.len(), 1);
    let warning = &result.recent_usb_events[0];
    assert_eq!(warning.event_record_id, Some(7250));
    assert_eq!(warning.kind, "DriverLoadFailed219");
    assert_eq!(
        warning.device_name.as_deref(),
        Some("Example Virtual Display")
    );
    assert!(warning.summary.contains("10118"));
    assert!(warning.summary.contains("Current PnP=OK"));
    assert_eq!(
        warning.umdf_boot.as_ref().unwrap().current_status,
        Some(DeviceHealthStatus::Healthy)
    );
}

#[test]
fn only_the_exact_healthy_usb_instance_can_explain_a_boot_warning() {
    let logs = UsbPnpEvidence {
        events: vec![boot_219(MOUSE)],
        ..Default::default()
    };
    let result = History::default().merge(report(10_000, &[MOUSE]), logs.clone(), false);
    assert_eq!(result.usb_error_count, 0);
    assert_eq!(count(&result), 0);
    assert_eq!(result.recent_usb_events.len(), 1);
    // Another device with the same VID/PID cannot confirm the target's status.
    let moved = History::default().merge(report(10_000, &[MOVED]), logs.clone(), false);
    let absent = &moved.recent_usb_events[0];
    assert_eq!(absent.umdf_boot.as_ref().unwrap().current_status, None);
    assert!(absent.summary.contains("Current PnP=unavailable"));
    // The event log can already contain newer data when read after enumeration.
    let earlier = History::default().merge(report(1_999, &[MOUSE]), logs, false);
    assert_eq!(earlier.usb_error_count, 1);
    let event = &earlier.recent_usb_events[0];
    assert_eq!(event.umdf_boot.as_ref().unwrap().current_status, None);
}

fn boot_219(id: &str) -> UsbEventAnomaly {
    UsbEventAnomaly {
        timestamp_utc: at(2_000),
        channel: "System".into(),
        event_id: 219,
        event_record_id: Some(7250),
        device_instance_id: Some(id.into()),
        kind: "DriverLoadFailed219".into(),
        summary: "Possible UMDF boot timing · 10118 #7249".into(),
        umdf_boot: Some(diag_model::UmdfBootEvidence {
            boot_record_id: 7216,
            retry_record_id: 7249,
            after_boot_ms: 1569,
            after_retry_us: 2419,
            process_id: 4,
            thread_id: 520,
            current_status: None,
        }),
        ..Default::default()
    }
}

#[test]
fn umdf_boot_timing_cannot_erase_other_failures_or_assume_recovery() {
    for status in [
        DeviceHealthStatus::Unknown,
        DeviceHealthStatus::Disabled,
        DeviceHealthStatus::NotStarted,
        DeviceHealthStatus::Problem {
            problem_code: 10,
            code_name: "CM_PROB_FAILED_START".into(),
        },
    ] {
        let mut inventory = report(10_000, &[MOUSE]);
        inventory.devices[0].status = status.clone();
        let logs = UsbPnpEvidence {
            events: vec![boot_219(MOUSE)],
            ..Default::default()
        };
        let result = History::default().merge(inventory, logs, false);
        assert_eq!(result.usb_error_count, 1);
        assert!(
            result.devices[0]
                .usb_detail
                .as_ref()
                .unwrap()
                .has_recent_error
        );
        assert_eq!(
            result.recent_usb_events[0]
                .umdf_boot
                .as_ref()
                .unwrap()
                .current_status,
            Some(status)
        );
    }
    for (kind, id) in [("DriverLoadFailed219", 219), ("DeviceStartFailed411", 411)] {
        let other = UsbEventAnomaly {
            kind: kind.into(),
            event_id: id,
            event_record_id: Some(6952),
            umdf_boot: None,
            ..boot_219(MOUSE)
        };
        for events in [
            vec![other.clone(), boot_219(MOUSE)],
            vec![boot_219(MOUSE), other],
        ] {
            let logs = UsbPnpEvidence {
                events,
                ..Default::default()
            };
            let result = History::default().merge(report(10_000, &[MOUSE]), logs, false);
            assert_eq!(result.usb_error_count, 1);
            assert_eq!(count(&result), 0);
            assert!(result.tags.contains(&DiagnosticTag::UsbErrorOrDisconnect));
        }
    }
}

#[test]
fn isolated_hub_reset_stays_visible_but_requires_failure_or_repetition_to_alert() {
    let mut history = History::default();
    let mut logs = UsbPnpEvidence {
        events: vec![UsbEventAnomaly {
            kind: "UsbPortReset".into(),
            channel: "System".into(),
            device_instance_id: Some(MOUSE.into()),
            event_id: 120,
            timestamp_utc: at(100),
            ..Default::default()
        }],
        disconnect_counts: BTreeMap::from([(MOUSE.into(), 1)]),
        disconnect_times: BTreeMap::from([(MOUSE.into(), vec![at(100)])]),
        ..Default::default()
    };
    let attempt = history.merge(report(200, &[MOUSE]), logs.clone(), false);
    assert_eq!(count(&attempt), 1);
    assert_eq!(attempt.recent_usb_events.len(), 1);
    assert_eq!(attempt.usb_error_count, 0);
    logs.events[0].event_id = 122;
    let failed = history.merge(report(300, &[MOUSE]), logs, false);
    assert_eq!(failed.usb_error_count, 1);
    assert!(failed.tags.contains(&DiagnosticTag::UsbErrorOrDisconnect));
}

#[test]
fn historical_storm_marks_matching_instance_only_and_keeps_exact_event() {
    let logs = UsbPnpEvidence {
        events: vec![UsbEventAnomaly {
            kind: "UsbDisconnectStorm".into(),
            timestamp_utc: at(599_900),
            event_record_id: Some(55),
            device_instance_id: Some(MOUSE.to_lowercase()),
            occurrences: 4,
            ..Default::default()
        }],
        disconnect_counts: BTreeMap::from([(MOUSE.into(), 4)]),
        disconnect_times: BTreeMap::from([(
            MOUSE.into(),
            vec![at(10), at(230_000), at(420_000), at(599_900)],
        )]),
        ..Default::default()
    };
    let result = History::default().merge(report(600_000, &[MOVED, MOUSE]), logs, false);
    assert_eq!(result.usb_error_count, 1);
    assert_eq!(count(&result), 4);
    assert_eq!(result.devices[0].instance_id, MOUSE);
    assert!(result.tags.contains(&DiagnosticTag::UsbErrorOrDisconnect));
    assert_eq!(
        result.recent_usb_events[0].device_name.as_deref(),
        Some("Input device")
    );
}

#[test]
fn toggling_cannot_create_an_edge_during_the_unobserved_interval() {
    let mut h = History::default();
    observe(&mut h, 0, &[MOUSE]);
    observe(&mut h, 100, &[]);
    h.clear_pending();
    assert_eq!(count(&observe(&mut h, 200, &[MOUSE])), 0);
    h.clear_pending();
    observe(&mut h, 300, &[]);
    assert_eq!(count(&observe(&mut h, 400, &[MOUSE])), 0);
}

#[test]
fn actor_reuses_initial_snapshot_and_drops_watcher_before_off_acknowledgement() {
    let (tx, rx) = unbounded();
    let (events, listener) = unbounded();
    let (changes, callback) = unbounded::<Box<dyn Fn() + Send>>();
    let scans = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicBool::new(false));
    struct Mock(Arc<AtomicBool>);
    impl Subscription for Mock {
        fn unregister(self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Drop for Mock {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let worker = {
        let mut actor = Actor::new(
            tx.clone(),
            Latest::default(),
            Arc::new(AtomicBool::new(false)),
        );
        let scans = scans.clone();
        let dropped = dropped.clone();
        thread::spawn(move || {
            actor.run(
                rx,
                |on_change| {
                    changes.send(on_change).unwrap();
                    Ok(Mock(dropped.clone()))
                },
                |_, live| {
                    let tick = scans.fetch_add(1, Ordering::Relaxed);
                    Ok(Arc::new(Report {
                        auto_refresh_enabled: live,
                        total_devices: tick,
                        ..Default::default()
                    }))
                },
            )
        })
    };
    let wait = Duration::from_secs(5);
    let read = || match listener.recv_timeout(wait).unwrap() {
        DiagEvent::DevicesDriversUpdated(v) => v,
        _ => panic!("unexpected monitor response"),
    };
    tx.send(Command::Subscribe(Subscriber {
        events,
        wake: Box::new(|| {}),
    }))
    .unwrap();
    let ping = callback.recv_timeout(wait).unwrap();
    let first = read();
    let (reply, received) = bounded(1);
    tx.send(Command::Snapshot(reply)).unwrap();
    let startup = received.recv_timeout(wait).unwrap().unwrap();
    assert!(Arc::ptr_eq(&first, &startup));
    assert_eq!(scans.load(Ordering::Relaxed), 1);
    ping();
    assert_eq!(read().total_devices, 1);
    tx.send(Command::Enable(false)).unwrap();
    assert!(!read().auto_refresh_enabled);
    assert!(dropped.load(Ordering::Acquire));
    ping(); // obsolete callback generation
    tx.send(Command::Refresh).unwrap();
    assert!(!read().auto_refresh_enabled);
    tx.send(Command::Stop).unwrap();
    worker.join().unwrap();
    assert_eq!(scans.load(Ordering::Relaxed), 3);
}
