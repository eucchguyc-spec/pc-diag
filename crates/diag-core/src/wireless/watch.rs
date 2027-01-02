use super::*;
use crossbeam_channel::{Receiver, Sender, bounded};
use diag_model::{
    HardwareNodeKind as Node, SensorCategory, UnifiedSensorTreeReport, WirelessChange as Kind,
    WirelessTemperatures,
};
use diag_platform::wireless::{
    collect_live,
    watcher::{Change, Notice, Registration, poll_lan},
};
use std::{
    collections::VecDeque,
    sync::Mutex,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_secs(10);
const LAN_PERIOD: Duration = Duration::from_millis(350);
const WINDOW: Duration = Duration::from_secs(30);
const MAX_PENDING: usize = 32;

// A minimized window may not paint for hours. Retain one status plus the
// latest revision of each capture, without blocking the producer on the UI.
#[derive(Default)]
struct Inbox {
    status: Option<Arc<Report>>,
    rows: VecDeque<Arc<WirelessIncident>>,
}
impl Inbox {
    fn push(&mut self, incident: WirelessIncident) {
        if let Some(old) = self.rows.iter_mut().find(|x| x.id == incident.id) {
            *old = Arc::new(incident);
            return;
        }
        if self.rows.len() >= 128 {
            // Keep dropouts preferentially over an extended sequence of
            // link changes or peripheral noise.
            if let Some(i) = self.rows.iter().position(|x| x.snapshot.is_none()) {
                self.rows.remove(i);
            } else if incident.snapshot.is_none() {
                return;
            } else {
                self.rows.pop_front();
            }
        }
        self.rows.push_back(Arc::new(incident));
    }
    fn drain(&mut self) -> Vec<DiagEvent> {
        self.status
            .take()
            .map(DiagEvent::WirelessStatus)
            .into_iter()
            .chain(self.rows.drain(..).map(DiagEvent::WirelessIncident))
            .collect()
    }
}

/// One owner per desktop. A channel wakes a blocked wait on Stop or Drop.
/// The TaskHandle joins after the worker drops its Windows registrations.
pub struct WirelessWatch {
    task: TaskHandle,
    inbox: Arc<Mutex<Inbox>>,
    stop: Sender<()>,
}
impl WirelessWatch {
    pub fn drain(&self) -> Vec<DiagEvent> {
        let mut messages = self.inbox.lock().unwrap_or_else(|e| e.into_inner()).drain();
        messages.extend(self.task.events.try_iter());
        messages
    }
    pub fn stop(&self) {
        self.task.cancel();
        let _ = self.stop.try_send(());
    }
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }
}
impl Drop for WirelessWatch {
    fn drop(&mut self) {
        self.stop();
    }
}

impl DiagController {
    pub fn start_wireless_watch(
        &self,
        attention: impl Fn() + Send + 'static,
    ) -> io::Result<WirelessWatch> {
        let controller = self.clone();
        let (stop, rx) = bounded(1);
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let out = inbox.clone();
        let task = TaskHandle::start("wireless-watch", move |cancel, _| {
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            let (tx, changes) = bounded(128);
            let guard = Registration::start(tx)?;
            let warnings = guard.warnings.clone();
            let mut state = Monitor {
                controller: &controller,
                out: &out,
                pending: VecDeque::new(),
                attention: &attention,
            };
            state.run(rx, changes, cancel, &warnings);
            drop(guard);
            Ok(DiagEvent::Done)
        })?;
        Ok(WirelessWatch { task, stop, inbox })
    }
}

fn temperatures(tree: Option<&UnifiedSensorTreeReport>, at: DateTime<Utc>) -> WirelessTemperatures {
    let mut result = WirelessTemperatures::default();
    let Some(tree) =
        tree.filter(|t| (at - t.sampled_at_utc).num_milliseconds().unsigned_abs() <= 10_000)
    else {
        return result;
    };
    for node in &tree.nodes {
        for row in node
            .groups
            .iter()
            .filter(|g| g.category == SensorCategory::Temperatures)
            .flat_map(|g| &g.rows)
        {
            let Some(v) = row.value.filter(|v| v.is_finite()) else {
                continue;
            };
            let slot = match (node.kind, row.label.as_str()) {
                (Node::Cpu, "Package") => &mut result.cpu_c,
                (Node::Motherboard, "Motherboard" | "Motherboard (SYSTIN)") => &mut result.board_c,
                (Node::Motherboard, "System") | (Node::System, _) => &mut result.system_c,
                (Node::Gpu, "GPU Core") => &mut result.gpu_c,
                _ => continue,
            };
            *slot = Some(slot.map_or(v as f32, |x| x.max(v as f32)));
        }
    }
    result
}

fn refresh_window(incident: &mut WirelessIncident, index: &KnownErrorsIndex, complete: bool) {
    let Some(s) = incident.snapshot.as_mut() else {
        return;
    };
    let radius = TimeDelta::seconds(30);
    let (found, warnings) = events(
        incident.timestamp_utc - radius,
        (incident.timestamp_utc + radius).min(now()),
        &s.wifi,
        &s.bluetooth,
        &s.lan,
        index,
    );
    merge_window(s, incident.timestamp_utc, found, warnings, complete);
}

fn merge_window(
    s: &mut diag_model::WirelessDropoutSnapshot,
    at: DateTime<Utc>,
    found: Vec<WirelessEventRecord>,
    warnings: Vec<String>,
    complete: bool,
) {
    let radius = TimeDelta::seconds(30);
    // Preserve pre-trigger records if the channel rolled over or became inaccessible.
    for e in found {
        if e.timestamp_utc < at - radius || e.timestamp_utc > at + radius {
            continue;
        }
        if !s.events.iter().any(|old| {
            old.channel == e.channel
                && old.event_record_id == e.event_record_id
                && old.timestamp_utc == e.timestamp_utc
                && old.provider == e.provider
                && old.event_id == e.event_id
        }) {
            s.events.push(e);
        }
    }
    s.events.sort_by_key(|e| std::cmp::Reverse(e.timestamp_utc));
    s.warnings.extend(warnings);
    s.warnings.sort();
    s.warnings.dedup();
    s.window_complete = complete;
}

struct Monitor<'a> {
    controller: &'a DiagController,
    out: &'a Mutex<Inbox>,
    pending: VecDeque<(Instant, WirelessIncident)>,
    attention: &'a dyn Fn(),
}

impl Monitor<'_> {
    fn publish(&self, incident: WirelessIncident) {
        self.out
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(incident);
    }
    fn publish_status(&self, current: &Report) {
        self.out.lock().unwrap_or_else(|e| e.into_inner()).status = Some(Arc::new(current.clone()));
    }
    fn record(&mut self, mut incident: WirelessIncident, at: DateTime<Utc>) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        incident.id = NEXT.fetch_add(1, Ordering::Relaxed);
        incident.timestamp_local = local(at);
        incident.timestamp_utc = at;
        // Enrich the original capture too. Updating an existing ID never
        // triggers another attention callback or a second popup.
        if incident.kind == Kind::LanLinkRestored
            && let (Some(id), Some(ms)) = (&incident.lan_instance_id, incident.lan_recovery_ms)
            && let Some((_, flap)) = self.pending.iter_mut().rev().find(|(_, item)| {
                item.kind == Kind::LanLinkFlap
                    && item.lan_recovery_ms.is_none()
                    && item
                        .lan_instance_id
                        .as_ref()
                        .is_some_and(|prior| prior.eq_ignore_ascii_case(id))
            })
        {
            flap.lan_recovery_ms = Some(ms);
            flap.detail
                .push_str(&format!(" · {:.2} s 後恢復", ms as f64 / 1000.));
            let updated = flap.clone();
            self.publish(updated);
        }
        let Some(s) = incident.snapshot.as_mut() else {
            self.publish(incident);
            return;
        };
        // The monitor publishes the last coherent sample. No hardware query
        // or event log read is allowed to delay the first alert.
        s.temperatures = temperatures(self.controller.latest_sensor_tree().as_deref(), at);
        let due = Instant::now() + WINDOW.saturating_sub((now() - at).to_std().unwrap_or_default());
        self.publish(incident.clone());
        (self.attention)();
        if self.pending.len() >= MAX_PENDING {
            self.finish_one(false);
        }
        refresh_window(
            &mut incident,
            &self.controller.known_errors_snapshot(),
            false,
        );
        self.publish(incident.clone());
        self.pending.push_back((due, incident));
    }
    fn finish_one(&mut self, complete: bool) {
        if let Some((_, mut incident)) = self.pending.pop_front() {
            if complete {
                refresh_window(
                    &mut incident,
                    &self.controller.known_errors_snapshot(),
                    true,
                );
            } else if let Some(s) = incident.snapshot.as_mut() {
                s.warnings
                    .push("監聽已停止或事件過密，後續 30 秒未完整收集。".into());
            }
            self.publish(incident);
        }
    }
    fn run(
        &mut self,
        stop: Receiver<()>,
        changes: Receiver<Notice>,
        cancel: &AtomicBool,
        warnings: &[String],
    ) {
        let stopped = || cancel.load(Ordering::Acquire);
        if stopped() {
            return;
        }
        let collect = || {
            let mut r = collect_live();
            r.collected_at_local = local(now());
            r.warnings.extend_from_slice(warnings);
            r
        };
        let mut last = collect();
        let mut lan = changes::LanEdges::default();
        let _ = lan.observe(&last, now());
        let mut next_lan = Instant::now() + LAN_PERIOD;
        self.publish_status(&last);
        let mut next = Instant::now() + PERIOD;
        while !stopped() {
            while self
                .pending
                .front()
                .is_some_and(|(deadline, _)| *deadline <= Instant::now())
                && !stopped()
            {
                self.finish_one(true);
            }
            let mut deadline = self.pending.front().map_or(next, |(due, _)| next.min(*due));
            if last
                .lan_adapters
                .iter()
                .any(|a| a.online() && a.interface_luid != 0)
            {
                deadline = deadline.min(next_lan);
            }
            let timeout = deadline.saturating_duration_since(Instant::now());
            let mut burst = Vec::new();
            crossbeam_channel::select_biased! {
                recv(stop)->_=>break,
                recv(changes)->notice=> {
                    let Ok(notice)=notice else{break};
                    burst.push(notice);
                    // Inspect removals immediately. Allow related arrivals a
                    // short settling period. Stop always interrupts the wait.
                    if !matches!(notice.change,Change::PnpRemoval|Change::InterfaceRemoved(_))
                        && stop.recv_timeout(Duration::from_millis(100)).is_ok(){break}
                    burst.extend(changes.try_iter().take(127));
                },
                default(timeout)=>{
                    if Instant::now()<next{
                        if Instant::now()>=next_lan && !stopped(){
                            poll_lan(&mut last.lan_adapters);
                            let at=now();
                            last.collected_at_local=local(at);
                            self.publish_status(&last);
                            for edge in lan.observe(&last,at){self.record(edge,at);}
                            next_lan=Instant::now()+LAN_PERIOD;
                        }
                        continue;
                    }
                }
            }
            if stopped() {
                break;
            }
            let at = burst.first().map_or_else(now, |n| n.at);
            let mut current = collect();
            if stopped() {
                break;
            }
            // A removal notification can precede the devnode transition.
            // Recheck once after the burst, then return to the idle cadence.
            let recheck = burst
                .iter()
                .any(|n| matches!(n.change, Change::InterfaceRemoved(_) | Change::PnpRemoval));
            next = Instant::now()
                + if recheck {
                    Duration::from_millis(600)
                } else {
                    PERIOD
                };
            self.publish_status(&current);
            for edge in lan.observe(&current, at) {
                self.record(edge, at);
            }
            next_lan = Instant::now() + LAN_PERIOD;
            if current.inventory_available {
                for edge in changes::detect(&last, &current) {
                    self.record(edge, at);
                }
                // A transient failure enumerating connected endpoints must
                // not manufacture a peripheral disconnect at the next tick.
                if !current.peripherals_available && last.peripherals_available {
                    current.peripherals = last.peripherals;
                    current.peripherals_available = true;
                }
                last = current;
            } else if current.lan_inventory_available {
                last.lan_adapters = current.lan_adapters;
                last.lan_inventory_available = true;
            }
            for n in burst {
                let (kind, label, guid) = match n.change {
                    Change::WifiDisconnected(g) => (Kind::WifiDisconnected, "Wi-Fi 連線中斷", g),
                    Change::WifiConnected(g) => (Kind::WifiConnected, "Wi-Fi 已連線", g),
                    Change::InterfaceRemoved(g) => (Kind::Status, "WLAN 介面移除", g),
                    Change::Pnp
                    | Change::PnpRemoval
                    | Change::InterfaceArrived
                    | Change::Radio(..) => continue,
                };
                self.record(
                    WirelessIncident {
                        kind,
                        trigger: label.into(),
                        detail: format!("WLAN · {guid:032X}"),
                        ..Default::default()
                    },
                    n.at,
                );
            }
        }
        while !self.pending.is_empty() {
            self.finish_one(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnection_enriches_the_matching_capture_without_a_second_alarm() {
        let ctrl = DiagController::new(Default::default(), crate::PortablePaths::new("unused"));
        let out = Mutex::new(Inbox::default());
        let mut state = Monitor {
            controller: &ctrl,
            out: &out,
            attention: &|| panic!("unexpected repeat alert"),
            pending: ["A", "B"]
                .into_iter()
                .map(|id| {
                    (
                        Instant::now(),
                        WirelessIncident {
                            kind: Kind::LanLinkFlap,
                            lan_instance_id: Some(id.into()),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
        };
        state.record(
            WirelessIncident {
                kind: Kind::LanLinkRestored,
                lan_instance_id: Some("a".into()),
                lan_recovery_ms: Some(2000),
                ..Default::default()
            },
            now(),
        );
        assert_eq!(state.pending[0].1.lan_recovery_ms, Some(2000));
        assert!(state.pending[0].1.detail.contains("2.00 s"));
        assert_eq!(state.pending[1].1.lan_recovery_ms, None);
    }
    #[test]
    fn same_id_gets_pre_and_post_trigger_events_inclusive_without_duplicates() {
        let at = DateTime::<Utc>::UNIX_EPOCH;
        let e = |offset: i64| WirelessEventRecord {
            timestamp_utc: at + TimeDelta::seconds(offset),
            provider: "Netwtw14".into(),
            event_id: 5005,
            event_record_id: Some((offset + 100) as u64),
            ..Default::default()
        };
        let mut s = diag_model::WirelessDropoutSnapshot::default();
        merge_window(&mut s, at, vec![e(-31), e(-30), e(-5)], vec![], false);
        assert!(!s.window_complete);
        assert_eq!(s.events, [e(-5), e(-30)]);
        merge_window(&mut s, at, vec![e(-5), e(0), e(30), e(31)], vec![], true);
        assert!(s.window_complete);
        assert_eq!(s.events, [e(30), e(0), e(-5), e(-30)]);
    }

    #[test]
    fn paused_painting_coalesces_snapshots_and_bounds_delivery() {
        let mut queue = Inbox::default();
        for id in 1..=500 {
            queue.push(WirelessIncident {
                id,
                ..Default::default()
            });
        }
        assert_eq!(queue.rows.len(), 128);
        queue.push(WirelessIncident {
            id: 500,
            detail: "updated".into(),
            ..Default::default()
        });
        assert_eq!(queue.rows.back().unwrap().detail, "updated");
        assert_eq!(queue.drain().len(), 128);
        assert!(queue.drain().is_empty());
    }
    #[test]
    fn initialized_idle_watch_stops_without_waiting_for_reconciliation() {
        let ctrl = DiagController::new(Default::default(), crate::PortablePaths::new("unused"));
        let w = ctrl.start_wireless_watch(|| {}).unwrap();
        let start = Instant::now();
        loop {
            if let Some(s) = w.drain().into_iter().find_map(|m| match m {
                DiagEvent::WirelessStatus(s) => Some(s),
                DiagEvent::Failed(e) => panic!("{e}"),
                _ => None,
            }) {
                println!(
                    "watch baseline · wifi={} bt={} diagnostics={:?}",
                    s.wifi_adapters.len(),
                    s.bluetooth_adapters.len(),
                    s.warnings
                );
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(20));
        }
        let before = Instant::now();
        w.stop();
        drop(w);
        assert!(before.elapsed() < PERIOD);
    }

    #[test]
    fn repeated_stop_interrupts_idle_native_watch() {
        let ctrl = DiagController::new(Default::default(), crate::PortablePaths::new("unused"));
        for _ in 0..4 {
            let watch = ctrl.start_wireless_watch(|| {}).unwrap();
            let events = watch.task.events.clone();
            watch.stop();
            watch.stop();
            drop(watch);
            assert!(events.try_iter().any(|e| matches!(e, DiagEvent::Done)));
            assert!(events.is_empty());
        }
    }
    #[test]
    fn stale_temperature_is_not_an_instant_sample() {
        use diag_model::{HardwareSensorNode, SensorGroup, SensorRow};
        let at = now();
        let tree = UnifiedSensorTreeReport {
            sampled_at_utc: at,
            nodes: vec![HardwareSensorNode {
                kind: Node::Gpu,
                groups: vec![SensorGroup {
                    category: SensorCategory::Temperatures,
                    rows: vec![SensorRow {
                        label: "GPU Core".into(),
                        value: Some(54.),
                        ..Default::default()
                    }],
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(temperatures(Some(&tree), at).gpu_c, Some(54.));
        assert_eq!(
            temperatures(Some(&tree), at + TimeDelta::seconds(11)).gpu_c,
            None
        );
    }
}
