//! USB/PnP disruption evidence, grouped by exact device instance over 24 hours.
use std::collections::{BTreeMap, BTreeSet};

use diag_events::{decode_channel_xml, visit_channel_xml};
use diag_model::{
    DiagnosticTag, PlatformReport, RawEventRecord, UsbChurnDevice, UsbPnpChurnSummary,
};
use windows::Win32::{
    Foundation::ERROR_INVALID_DATA,
    System::EventLog::{
        EVT_VARIANT, EvtChannelConfigEnabled, EvtClose, EvtGetChannelConfigProperty,
        EvtOpenChannelConfig, EvtVarTypeBoolean,
    },
};
use windows::core::{HSTRING, Result};

use super::warn;

const CONFIGURATION: &str = "Microsoft-Windows-Kernel-PnP/Configuration";
const PNP: &str = "Microsoft-Windows-Kernel-PnP";
const LOOKBACK_HOURS: u32 = 24;
const THRESHOLD: u32 = 5;

fn selectors() -> [(&'static str, String); 2] {
    let time = format!(
        "TimeCreated[timediff(@SystemTime) >= 0 and timediff(@SystemTime) <= {}]",
        LOOKBACK_HOURS * 3_600_000
    );
    let configuration = format!(
        "*[System[{time} and Provider[@Name='{PNP}'] and (EventID=410 or EventID=411 or EventID=420)]]"
    );
    // A Kernel-PnP 219 records one driver load attempt. Keep it in the
    // device history and timeline, separate from disconnect/restart counts.
    let system = format!(
        "*[System[{time} and (Provider[@Name='Microsoft-Windows-USB-USBHUB3'] or Provider[@Name='USBHUB3']) \
        and (Level=1 or Level=2 or Level=3)]]"
    );
    [(CONFIGURATION, configuration), ("System", system)]
}

fn enabled(channel: &str) -> Result<bool> {
    // SAFETY: valid NUL-terminated local channel path and reserved flags zero.
    let config = unsafe { EvtOpenChannelConfig(None, &HSTRING::from(channel), 0)? };
    let mut value = EVT_VARIANT::default();
    let mut used = 0;
    // SAFETY: the requested property is an inline BOOL, so a single
    // aligned EVT_VARIANT is sufficient. Both outputs are writable.
    let result = unsafe {
        EvtGetChannelConfigProperty(
            config,
            EvtChannelConfigEnabled,
            0,
            size_of::<EVT_VARIANT>() as u32,
            Some(&mut value),
            &mut used,
        )
    };
    // SAFETY: unique handle, close on success and failure before returning.
    let _ = unsafe { EvtClose(config) };
    result?;
    if value.Type != EvtVarTypeBoolean.0 as u32 {
        return Err(ERROR_INVALID_DATA.into());
    }
    // SAFETY: the type discriminant above selects this union member.
    Ok(unsafe { value.Anonymous.BooleanVal }.as_bool())
}

pub(super) fn collect(report: &mut PlatformReport) {
    let mut counts = Counts::default();
    let mut accessible = true;
    for (channel, selector) in selectors() {
        match enabled(channel) {
            Ok(true) => {}
            Ok(false) => {
                report.warnings.push(format!("{channel}:Disabled"));
                accessible = false;
                continue;
            }
            Err(error) => {
                warn(report, channel, error);
                accessible = false;
                continue;
            }
        }
        let mut malformed = 0u32;
        let result = visit_channel_xml(channel, &selector, |render| match render {
            Ok(xml) => match decode_channel_xml(&xml) {
                Ok(record) => counts.record(&record),
                Err(_) => malformed = malformed.saturating_add(1),
            },
            Err(error) => {
                warn(report, &format!("{channel}:EvtRender"), error);
                accessible = false;
            }
        });
        if let Err((stage, error)) = result {
            warn(report, &format!("{channel}:{stage}"), error);
            accessible = false;
        }
        if malformed > 0 {
            report
                .warnings
                .push(format!("{channel}:InvalidEventXml={malformed}"));
        }
    }
    counts.finish(report, accessible);
}

fn instance_id(event: &RawEventRecord) -> Option<String> {
    // Some providers leave only positional insertion strings. Reject paths to a driver,
    // bare hardware IDs and empty fields instead of pooling them together.
    [
        "DeviceInstanceId",
        "DeviceInstancePath",
        "InstanceId",
        "DeviceId",
        "DriverName",
        "param1",
        "param2",
    ]
    .iter()
    .find_map(|key| {
        let (_, value) = event
            .fields
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))?;
        let value = value.trim();
        let mut parts = value.split('\\');
        (parts.by_ref().take(3).filter(|s| !s.is_empty()).count() == 3 && parts.next().is_none())
            .then(|| value.to_ascii_uppercase())
    })
}

#[derive(Default)]
struct Counts {
    devices: BTreeMap<String, u32>,
    starts: BTreeSet<String>,
}

impl Counts {
    fn record(&mut self, event: &RawEventRecord) {
        let Some(id) = instance_id(event) else { return };
        let increment = match (event.provider.as_str(), event.event_id) {
            // Reverse query order. A standalone successful 410 (e.g. boot)
            // is not churn. Pair at most one later restart with each failed
            // start or removal of that same instance.
            (PNP, 410) => {
                self.starts.insert(id);
                return;
            }
            (PNP, 411 | 420) => 1 + u32::from(self.starts.remove(&id)),
            ("Microsoft-Windows-USB-USBHUB3" | "USBHUB3", _) if matches!(event.level, 1..=3) => 1,
            _ => return,
        };
        let count = self.devices.entry(id).or_default();
        *count = count.saturating_add(increment);
    }

    fn finish(self, report: &mut PlatformReport, accessible: bool) {
        let mut summary = UsbPnpChurnSummary {
            lookback_hours: LOOKBACK_HOURS,
            log_accessible: accessible,
            ..Default::default()
        };
        for (instance_id, event_count) in self.devices {
            summary.disconnect_reconnect_events = summary
                .disconnect_reconnect_events
                .saturating_add(event_count);
            summary.top_devices.push(UsbChurnDevice {
                instance_id,
                event_count,
            });
        }
        // Stable sort retains lexicographic instance order for tied counts.
        summary
            .top_devices
            .sort_by_key(|device| std::cmp::Reverse(device.event_count));
        summary.top_devices.truncate(10);
        if summary
            .top_devices
            .first()
            .is_some_and(|device| device.event_count >= THRESHOLD)
        {
            report.tags.push(DiagnosticTag::UsbPnpChurn);
        }
        report.usb_pnp_churn = summary;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(provider: &str, number: u32, field: &str, device: &str) -> RawEventRecord {
        let xml = format!(
            r#"<Event><System><Provider Name="{provider}"/><EventID>{number}</EventID>
            <Level>3</Level><TimeCreated SystemTime="2025-01-01T00:00:00Z"/></System>
            <EventData><Data Name="{field}">{device}</Data></EventData></Event>"#
        );
        decode_channel_xml(&xml).unwrap()
    }

    #[test]
    fn selectors_filter_time_and_provider_on_both_channels() {
        let [(config, query), (system, system_query)] = selectors();
        assert_eq!(config, CONFIGURATION);
        assert_eq!(system, "System");
        for filter in [&query, &system_query] {
            assert!(filter.contains("timediff(@SystemTime) >= 0"));
            assert!(filter.contains("timediff(@SystemTime) <= 86400000"));
            assert!(!filter.contains("EventID=219"));
        }
        assert!(query.contains(PNP));
        assert!(!system_query.contains("Kernel-PnP"));
        assert!(system_query.contains("USBHUB3"));
    }

    #[test]
    fn driver_load_warnings_never_count_as_disconnects_or_push_a_device_over_threshold() {
        let mut counts = Counts::default();
        let display = event(PNP, 219, "DriverName", r"ROOT\DISPLAY\0001");
        for _ in 0..THRESHOLD {
            counts.record(&display);
        }
        let usb = r"USB\VID_0001&amp;PID_0002\A";
        for _ in 0..2 {
            counts.record(&event(PNP, 410, "DeviceInstanceId", usb));
            counts.record(&event(PNP, 420, "DeviceInstanceId", usb));
        }
        counts.record(&event("Kernel-PnP", 219, "DriverName", usb));
        let mut report = PlatformReport::default();
        counts.finish(&mut report, true);
        assert_eq!(report.usb_pnp_churn.disconnect_reconnect_events, 4);
        assert!(report.tags.is_empty());
        assert_eq!(
            report.usb_pnp_churn.top_devices,
            [UsbChurnDevice {
                instance_id: r"USB\VID_0001&PID_0002\A".into(),
                event_count: 4,
            }]
        );
    }

    #[test]
    fn churn_is_per_instance_and_successful_boot_is_not_a_disruption() {
        let mut counts = Counts::default();
        let start = event(PNP, 410, "DeviceInstanceId", r"USB\VID_0001&amp;PID_0002\A");
        let removed = event(PNP, 420, "DeviceInstanceID", r"usb\vid_0001&amp;pid_0002\a");
        let boot = event(PNP, 410, "DeviceInstanceId", r"USB\OTHERS\B");
        for _ in 0..5 {
            counts.record(&boot);
        }
        for _ in 0..2 {
            counts.record(&start);
            counts.record(&removed);
        }
        counts.record(&removed);
        counts.record(&event("unrelated", 411, "DeviceId", r"USB\OTHERS\B"));
        let mut report = PlatformReport::default();
        counts.finish(&mut report, true);
        assert_eq!(report.tags, [DiagnosticTag::UsbPnpChurn]);
        let churn = report.usb_pnp_churn;
        assert!(churn.log_accessible);
        assert_eq!(churn.disconnect_reconnect_events, 5);
        assert_eq!(
            churn.top_devices,
            [UsbChurnDevice {
                instance_id: r"USB\VID_0001&PID_0002\A".into(),
                event_count: 5,
            }]
        );
    }

    #[test]
    fn partial_results_preserve_access_warning_and_do_not_pool_instances() {
        let mut counts = Counts::default();
        for _ in 0..3 {
            counts.record(&event(PNP, 411, "DeviceInstanceId", r"USB\DEV\B"));
            counts.record(&event("USBHUB3", 7, "InstanceId", r"USB\DEV\A"));
        }
        let mut report = PlatformReport::default();
        counts.finish(&mut report, false);
        assert!(report.tags.is_empty());
        assert!(!report.usb_pnp_churn.log_accessible);
        assert_eq!(report.usb_pnp_churn.disconnect_reconnect_events, 6);
        assert_eq!(
            report.usb_pnp_churn.top_devices[0].instance_id,
            r"USB\DEV\A"
        );
    }
}
