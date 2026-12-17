//! Bounded, read-only System and Kernel-PnP/Configuration evidence.
#[cfg(windows)]
mod native;
#[cfg(test)]
mod tests;

use chrono::{DateTime, TimeDelta, Utc};
use diag_model::{RawEventRecord, UsbEventAnomaly, usb_vid_pid};
use std::collections::{BTreeMap, BTreeSet};

const SYSTEM: &str = "System";
const CONFIG: &str = "Microsoft-Windows-Kernel-PnP/Configuration";
const PNP: &str = "Microsoft-Windows-Kernel-PnP";
const HUB: &str = "Microsoft-Windows-USB-USBHUB3";
const INPUT_LIMIT: usize = 500;
const DISPLAY_LIMIT: usize = 200;
const WINDOW: TimeDelta = TimeDelta::minutes(10);
const THRESHOLD: usize = 3;

/// Counts cover the whole input window, including rows beyond the display cap.
/// Do not sum a storm summary and the underlying records again.
#[derive(Default, Debug, Clone)]
pub struct UsbPnpEvidence {
    pub events: Vec<UsbEventAnomaly>,
    pub disconnect_counts: BTreeMap<String, u32>,
    pub disconnect_times: BTreeMap<String, Vec<DateTime<Utc>>>,
    pub warnings: Vec<String>,
}

pub fn collect_recent_usb_pnp_anomalies() -> UsbPnpEvidence {
    #[cfg(windows)]
    {
        native::collect()
    }
    #[cfg(not(windows))]
    {
        UsbPnpEvidence {
            warnings: vec!["UsbPnP:UnsupportedPlatform".into()],
            ..Default::default()
        }
    }
}

fn get<'a>(e: &'a RawEventRecord, key: &str) -> Option<&'a str> {
    e.fields
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim())
        .filter(|s| !s.is_empty())
}

fn field<'a>(e: &'a RawEventRecord, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| get(e, name))
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(256).collect()
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Signal {
    Removal,
    Reset,
    Configure,
    Start,
}
struct Cycle {
    row: UsbEventAnomaly,
    explicit: bool,
    last: Signal,
}

fn describe(e: &RawEventRecord) -> Option<(UsbEventAnomaly, Option<Signal>)> {
    let channel = e.channel.as_deref()?;
    let hub = [HUB, "USBHUB3"]
        .iter()
        .any(|p| e.provider.eq_ignore_ascii_case(p));
    let pnp = [PNP, "Kernel-PnP"]
        .iter()
        .any(|p| e.provider.eq_ignore_ascii_case(p));
    let id = crate::pnp::instance(&e.fields).map(str::to_ascii_uppercase);
    let ids = id.as_deref().and_then(usb_vid_pid).or_else(|| {
        field(
            e,
            &[
                "HardwareId",
                "DeviceHardwareId",
                "DeviceInstanceId",
                "DriverName",
            ],
        )
        .and_then(usb_vid_pid)
    });
    let (vid, pid) = ids.unzip();
    // HID can ride Bluetooth, I²C or USB. A VID/PID on a HID child alone
    // must not create a duplicate or fictitious physical USB disconnect.
    let usb = id.as_deref().is_some_and(|id| {
        [r"USB\", r"USBSTOR\", r"USBPRINT\"]
            .iter()
            .any(|prefix| id.starts_with(prefix))
    });
    // MI_nn identifies one interface of a composite device. Several
    // interfaces can be reconfigured together or restarted separately.
    // Keep explicit failures/removals visible without inferring multiple
    // physical drops from their individual 400/410/420 records.
    let function = id
        .as_deref()
        .and_then(|id| id.split('\\').nth(1))
        .is_some_and(|s| s.split('&').any(|field| field.starts_with("MI_")));
    let name = field(
        e,
        &[
            "DeviceName",
            "FriendlyName",
            "DeviceDescription",
            "DeviceDesc",
        ],
    )
    .map(clean);
    let descriptor = vid.as_deref() == Some("0000") && pid.as_deref() == Some("0002")
        || name.as_deref().is_some_and(|s| {
            s.to_ascii_lowercase()
                .contains("device descriptor request failed")
        });
    let mut signal = None;
    let (kind, summary) = if hub
        && channel.eq_ignore_ascii_case(SYSTEM)
        && (matches!(e.level, 1..=3) || e.event_id == 120)
    {
        let operation = field(
            e,
            &["Operation", "Action", "EventName", "Reason", "ResetReason"],
        )
        .map(str::to_ascii_lowercase);
        // Microsoft-Windows-USB-USBHUB3: 120 starts a hub reset, 121/122
        // finish it. 70–85 and 191–192 are descriptor validation failures.
        if matches!(e.event_id, 120 | 122)
            || operation.as_ref().is_some_and(|s| s.contains("reset"))
            || get(e, "ResetReason").is_some()
        {
            signal = Some(Signal::Reset);
            (
                "UsbPortReset",
                if e.event_id == 122 {
                    "USB hub reset failed"
                } else {
                    "USB port / hub reset"
                },
            )
        } else if descriptor || matches!(e.event_id, 70..=85 | 191 | 192) {
            ("UsbDescriptorFailed", "USB descriptor validation failed")
        } else {
            ("UsbHubError", "USB hub warning / error")
        }
    } else if pnp && channel.eq_ignore_ascii_case(SYSTEM) && e.event_id == 219 {
        ("DriverLoadFailed219", "Driver load failed")
    } else if pnp && channel.eq_ignore_ascii_case(CONFIG) {
        match e.event_id {
            411 if descriptor => ("UsbDescriptorFailed", "USB descriptor request failed"),
            411 => ("DeviceStartFailed411", "Device start failed"),
            420 if usb => {
                signal = (!function).then_some(Signal::Removal);
                ("UsbRemoved", "USB device instance removed")
            }
            400 | 410 if usb && !function && vid.is_some() => {
                signal = Some(if e.event_id == 400 {
                    Signal::Configure
                } else {
                    Signal::Start
                });
                ("", "")
            }
            _ => return None,
        }
    } else {
        return None;
    };
    let mut text = summary.to_owned();
    let driver = crate::pnp::driver(&e.fields);
    for (label, data) in [
        ("Driver", driver),
        ("Problem", field(e, &["Problem", "ProblemCode"])),
        ("Status", field(e, &["ProblemStatus", "Status", "NTStatus"])),
        ("Port", field(e, &["PortNumber", "Port", "PortPath"])),
    ] {
        if let Some(value) = data {
            text.push_str(&format!(" · {label}={}", clean(value)));
        }
    }
    if e.event_id == 219 && crate::umdf::failed_entry(e) {
        text.push_str(" (0xC0000365 STATUS_FAILED_DRIVER_ENTRY)");
    }
    Some((
        UsbEventAnomaly {
            timestamp_utc: e.timestamp_utc,
            channel: channel.into(),
            event_id: e.event_id,
            event_record_id: e.event_record_id,
            device_instance_id: id,
            device_name: name,
            vid,
            pid,
            occurrences: 1,
            kind: kind.into(),
            summary: text,
            umdf_boot: None,
        },
        signal,
    ))
}

// Process in timestamp order. Configuration + start is one re-enumeration,
// and neither half is a second disconnect after an explicit removal/reset.
fn cycle(rows: &mut Vec<Cycle>, row: UsbEventAnomaly, signal: Signal) {
    use Signal::*;
    if let Some(prev) = rows.last_mut()
        && row.timestamp_utc - prev.row.timestamp_utc <= WINDOW
        && (matches!(
            (prev.last, signal),
            (Removal | Reset, Configure | Start) | (Configure, Start)
        ) || (prev.row.event_id == 120
            && row.event_id == 122
            && prev.last == Reset
            && signal == Reset))
    {
        prev.last = signal;
        if signal == Reset {
            // Preserve the more specific failed reset result and its native
            // anchor. Further 122s cannot reuse this 120 as their start.
            prev.row = row;
        }
        return;
    }
    rows.push(Cycle {
        row,
        explicit: matches!(signal, Reset | Removal),
        last: signal,
    });
}

fn summarize(id: String, cycles: Vec<Cycle>, result: &mut UsbPnpEvidence) {
    // A single successful startup is normal. Only retain implicit starts
    // when a rolling window actually crosses the burst threshold.
    let mut include: Vec<_> = cycles.iter().map(|v| v.explicit).collect();
    let mut left = 0;
    let mut peak = None;
    for (right, c) in cycles.iter().enumerate() {
        while c.row.timestamp_utc - cycles[left].row.timestamp_utc > WINDOW {
            left += 1;
        }
        let count = right + 1 - left;
        if count >= THRESHOLD {
            include[left..=right].fill(true);
            if peak.is_none_or(|(max, _)| count >= max) {
                peak = Some((count, right));
            }
        }
    }
    if let Some((count, end)) = peak {
        let mut last = cycles[end].row.clone();
        last.kind = "UsbDisconnectStorm".into();
        last.occurrences = count as u32;
        last.summary = format!("{count} USB removals, resets or re-enumerations in 10 min");
        result.events.push(last);
    }
    let times: Vec<_> = cycles
        .into_iter()
        .zip(include)
        .filter_map(|(c, keep)| keep.then_some(c.row.timestamp_utc))
        .collect();
    if !times.is_empty() {
        result
            .disconnect_counts
            .insert(id.clone(), times.len() as u32);
        result.disconnect_times.insert(id, times);
    }
}

fn analyze_records(mut rows: Vec<RawEventRecord>, now: DateTime<Utc>) -> UsbPnpEvidence {
    let since = now
        .checked_sub_signed(TimeDelta::days(7))
        .unwrap_or(DateTime::<Utc>::MIN_UTC);
    rows.retain(|e| (since..=now).contains(&e.timestamp_utc));
    rows.sort_by_key(|e| (e.timestamp_utc, e.event_record_id));
    let rows = &rows[rows.len().saturating_sub(INPUT_LIMIT)..];
    let mut hints = crate::umdf::identify(rows);
    let mut result = UsbPnpEvidence::default();
    let mut seen = BTreeSet::new();
    let mut paths = BTreeMap::<String, Vec<Cycle>>::new();
    for (index, record) in rows.iter().enumerate() {
        let Some((mut item, signal)) = describe(record) else {
            continue;
        };
        if let Some(record) = item.event_record_id
            && !seen.insert((item.channel.to_ascii_uppercase(), record))
        {
            continue;
        }
        if let Some(hint) = hints.remove(&index) {
            item.summary = format!("{} · {}", crate::umdf::explanation(&hint), item.summary);
            item.umdf_boot = Some(hint);
        }
        if let Some(signal) = signal
            && let Some(id) = &item.device_instance_id
        {
            cycle(paths.entry(id.clone()).or_default(), item.clone(), signal);
        }
        if !item.kind.is_empty() {
            result.events.push(item);
        }
    }
    for (id, items) in paths {
        summarize(id, items, &mut result);
    }
    result.events.sort_by_key(|e| {
        std::cmp::Reverse((
            e.timestamp_utc,
            e.kind == "UsbDisconnectStorm",
            e.event_record_id,
        ))
    });
    result.events.truncate(DISPLAY_LIMIT);
    result
}
