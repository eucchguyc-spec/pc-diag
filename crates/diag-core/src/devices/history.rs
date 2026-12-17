//! Join live USB edges with timestamped log evidence. All clock values are
//! injected by the caller, so importing a snapshot never manufactures an edge.
use chrono::{DateTime, TimeDelta, Utc};
use diag_events::UsbPnpEvidence;
use diag_model::{
    DeviceEntry, DeviceHealthStatus, DeviceLiveDelta, DevicesDriversReport, UsbEventAnomaly,
    usb_vid_pid,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

type Report = DevicesDriversReport;
type Stamp = DateTime<Utc>;
type Pair = (String, String);
const LIVE_MS: i64 = 60_000;
const MERGE_SLOP: TimeDelta = TimeDelta::seconds(5);
const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
const LIMIT: usize = 4096;

// A composite interface can manually stop or restart without the physical
// device disconnecting. Only follow the USB parent for live cycles.
fn physical(id: &str) -> Option<Pair> {
    let hardware = id.strip_prefix(r"USB\")?.split('\\').next()?;
    if hardware.split('&').any(|part| part.starts_with("MI_")) {
        return None;
    }
    usb_vid_pid(id)
}
fn within(now: Stamp, earlier: Stamp, ms: i64) -> bool {
    now >= earlier && now - earlier <= TimeDelta::milliseconds(ms)
}
fn entry_map(devices: &[DeviceEntry]) -> BTreeMap<String, &DeviceEntry> {
    devices
        .iter()
        .map(|d| (d.instance_id.to_ascii_uppercase(), d))
        .collect()
}
fn delta(before: &Report, after: &Report) -> DeviceLiveDelta {
    let old = entry_map(&before.devices);
    let current = entry_map(&after.devices);
    let mut change = DeviceLiveDelta {
        triggered_at_utc: after.collected_at_utc,
        ..Default::default()
    };
    for (id, d) in &current {
        let prev = old.get(id);
        if prev.is_none() {
            change.newly_connected_ids.push(d.instance_id.clone());
        }
        if d.is_problem() && !prev.is_some_and(|old| old.is_problem()) {
            change.newly_problem_ids.push(d.instance_id.clone());
        }
    }
    for (id, d) in old {
        if !current.contains_key(&id) {
            change.disconnected_ids.push(d.instance_id.clone());
        }
    }
    change
}

struct Removal {
    id: String,
    pair: Pair,
    at: Stamp,
}
struct Cycle {
    removed: Stamp,
    connected: Stamp,
    id: String,
}

#[derive(Default)]
pub(super) struct History {
    complete: Option<Arc<Report>>,
    armed: bool,
    pending: VecDeque<Removal>,
    cycles: VecDeque<Cycle>,
    storms: VecDeque<UsbEventAnomaly>,
}

impl History {
    pub fn clear_pending(&mut self) {
        self.pending.clear();
        self.armed = false;
    }

    fn observe(&mut self, change: &DeviceLiveDelta, report: &Report) {
        let now = change.triggered_at_utc;
        self.pending.retain(|r| within(now, r.at, LIVE_MS));
        let current = entry_map(&report.devices);
        let mut available = BTreeMap::<Pair, usize>::new();
        for id in current.keys() {
            if let Some(pair) = physical(id) {
                *available.entry(pair).or_default() += 1;
            }
        }
        for raw in &change.newly_connected_ids {
            let id = raw.to_ascii_uppercase();
            let Some(pair) = physical(&id) else {
                continue;
            };
            // An exact path wins. Changing ports can change the instance path.
            // Fall back to VID/PID only for an unambiguous one-for-one return.
            let index = self.pending.iter().position(|d| d.id == id).or_else(|| {
                if available.get(&pair) != Some(&1) {
                    return None;
                }
                let mut candidates = self
                    .pending
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.pair == pair);
                let (i, _) = candidates.next()?;
                candidates.next().is_none().then_some(i)
            });
            let Some(removed) = index.and_then(|i| self.pending.remove(i)) else {
                continue;
            };
            if removed.id != id {
                for c in self.cycles.iter_mut().filter(|c| c.id == removed.id) {
                    c.id.clone_from(&id);
                }
                for e in &mut self.storms {
                    if e.device_instance_id
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&removed.id))
                    {
                        e.device_instance_id = Some(raw.clone());
                    }
                }
            }
            self.cycles.push_back(Cycle {
                removed: removed.at,
                connected: now,
                id: id.clone(),
            });
            if self.cycles.len() > LIMIT {
                self.cycles.pop_front();
            }
            let count = self
                .cycles
                .iter()
                .filter(|c| c.id == id && within(now, c.removed, LIVE_MS))
                .count();
            if count < 3 {
                continue;
            }
            self.storms.retain(|s| {
                !s.device_instance_id
                    .as_deref()
                    .is_some_and(|v| v.eq_ignore_ascii_case(&id))
            });
            self.storms.push_back(UsbEventAnomaly {
                timestamp_utc: now,
                channel: "Live".into(),
                device_instance_id: Some(raw.clone()),
                device_name: current.get(&id).map(|d| d.friendly_name.clone()),
                kind: "UsbDisconnectStorm".into(),
                vid: Some(pair.0),
                pid: Some(pair.1),
                occurrences: count as u32,
                summary: format!("USB removal / reconnect ×{count} in 60 s"),
                ..Default::default()
            });
            if self.storms.len() > 200 {
                self.storms.pop_front();
            }
        }
        for raw in &change.disconnected_ids {
            let id = raw.to_ascii_uppercase();
            if let Some(pair) = physical(&id) {
                self.pending.push_back(Removal { id, pair, at: now });
                if self.pending.len() > LIMIT {
                    self.pending.pop_front();
                }
            }
        }
    }

    pub(super) fn merge(
        &mut self,
        mut report: Report,
        logs: UsbPnpEvidence,
        live: bool,
    ) -> Arc<Report> {
        let now = report.collected_at_utc;
        self.cycles
            .retain(|c| within(now, c.connected, RETENTION_MS));
        self.storms
            .retain(|s| within(now, s.timestamp_utc, RETENTION_MS));
        if let Some(previous) = &self.complete {
            if report.inventory_complete {
                let changes = delta(previous, &report);
                if live && self.armed {
                    self.observe(&changes, &report);
                }
                report.live_delta = Some(changes);
            } else {
                // A vanishing devnode or access error is not an unplug.
                // Retain the last complete baseline and label stale entries.
                let seen: BTreeSet<_> = report
                    .devices
                    .iter()
                    .map(|d| d.instance_id.to_ascii_uppercase())
                    .collect();
                for d in &previous.devices {
                    if !seen.contains(&d.instance_id.to_ascii_uppercase()) {
                        let mut row = d.clone();
                        row.status = DeviceHealthStatus::Unknown;
                        row.spec_note = None;
                        row.causes.clear();
                        row.check_location = None;
                        report.devices.push(row);
                    }
                }
                report
                    .warnings
                    .push("Devices:PartialInventory:PreviousIdentitiesRetained".into());
            }
        }
        report.warnings.extend(logs.warnings);
        let mut matches = BTreeMap::<String, (bool, bool)>::new();
        report.recent_usb_events = logs.events;
        // A recorded storm takes precedence over its in-memory counterpart.
        // Prefer native jump coordinates, never synthesize a record ID.
        for event in &self.storms {
            if !report.recent_usb_events.iter().any(|e| {
                e.kind == "UsbDisconnectStorm"
                    && e.device_instance_id
                        .as_deref()
                        .zip(event.device_instance_id.as_deref())
                        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                    && (e.timestamp_utc - event.timestamp_utc).abs() <= MERGE_SLOP
            }) {
                report.recent_usb_events.push(event.clone());
            }
        }
        let inventory = entry_map(&report.devices);
        for event in &mut report.recent_usb_events {
            let Some(instance) = &event.device_instance_id else {
                continue;
            };
            let id = instance.to_ascii_uppercase();
            let device = inventory.get(&id).copied();
            if event.device_name.is_none() {
                event.device_name = device.map(|d| d.friendly_name.clone());
            }
            // Only use the *same* instance. The VID/PID fallback for physical
            // moves cannot tell us if the driver of this instance is running.
            if let Some(boot) = &mut event.umdf_boot
                && event.event_id == 219
                && event.kind == "DriverLoadFailed219"
                && event.channel.eq_ignore_ascii_case("System")
            {
                // We enumerate first, then read the log. A newer warning has
                // no subsequent observation of the device in this snapshot.
                let current = device.filter(|_| !id.is_empty() && now >= event.timestamp_utc);
                boot.current_status = current.map(|d| d.status.clone());
                event.summary.push_str(" · Current PnP=");
                event.summary.push_str(
                    &current.map_or_else(|| "unavailable".into(), DeviceEntry::status_label),
                );
                // Retain the historical warning, without promoting this one
                // row to a current fault or clearing a separate 411 / 219.
                if boot.current_status == Some(DeviceHealthStatus::Healthy) {
                    continue;
                }
            }
            let issue = matches.entry(id).or_default();
            match event.kind.as_str() {
                "UsbDisconnectStorm" => issue.0 = true,
                // USBHUB3 120 marks a reset starting. A single attempt has
                // no failure outcome; a failed completion (122) is distinct.
                "UsbPortReset" if event.event_id == 120 => {}
                "DriverLoadFailed219"
                | "DeviceStartFailed411"
                | "UsbDescriptorFailed"
                | "UsbPortReset"
                | "UsbHubError" => issue.1 = true,
                _ => {}
            }
        }

        let times = logs.disconnect_times;
        let mut counts = logs.disconnect_counts;
        // The presentation list is capped at 200 entries. Keep a confirmed
        // burst on an attached device even when newer rows displaced its card.
        for (id, stamps) in &times {
            if stamps.windows(3).any(|w| within(w[2], w[0], 600_000)) {
                matches.entry(id.clone()).or_default().0 = true;
            }
        }
        // The native collector emits each device's timestamps in order. Adjacent
        // cycles can have overlapping tolerance windows. Always consume the
        // earliest compatible record so an older pair cannot steal the only
        // timestamp that matches the next one. Each record is consumed once.
        let mut pending: BTreeMap<_, _> = times
            .into_iter()
            .map(|(id, stamps)| (id, stamps.into_iter().peekable()))
            .collect();
        for c in &self.cycles {
            let paired = pending.get_mut(&c.id).is_some_and(|stamps| {
                while stamps.peek().is_some_and(|&t| c.removed - t > MERGE_SLOP) {
                    stamps.next();
                }
                stamps.next_if(|&t| t - c.connected <= MERGE_SLOP).is_some()
            });
            if !paired {
                let count = counts.entry(c.id.clone()).or_default();
                *count = count.saturating_add(1);
            }
        }
        for device in &mut report.devices {
            if let Some(detail) = device.usb_detail.as_mut() {
                let id = device.instance_id.to_ascii_uppercase();
                detail.recent_disconnect_count = counts.get(&id).copied().unwrap_or_default();
                (detail.has_disconnect_storm, detail.has_recent_error) =
                    matches.get(&id).copied().unwrap_or_default();
            }
        }
        report.summarize();
        let report = Arc::new(report);
        if report.inventory_complete {
            self.complete = Some(report.clone());
            self.armed = live;
        }
        report
    }
}
