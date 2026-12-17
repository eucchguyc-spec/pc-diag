use super::{table, tags, value};
use diag_model::DevicesDriversReport;
use std::io::{self, Write};

pub(super) fn write(out: &mut dyn Write, report: &DevicesDriversReport) -> io::Result<()> {
    table(
        out,
        "Devices & drivers",
        [
            "UTC",
            "Present",
            "Problem",
            "Code 28",
            "USB",
            "USB issues",
            "Listening",
            "Complete",
            "Tags",
        ],
        [[
            report.collected_at_utc.to_rfc3339(),
            report.total_devices.to_string(),
            report.problem_device_count.to_string(),
            report.missing_driver_count.to_string(),
            report.usb_device_count.to_string(),
            report.usb_error_count.to_string(),
            report.auto_refresh_enabled.to_string(),
            report.inventory_complete.to_string(),
            tags(&report.tags),
        ]],
    )?;
    table(
        out,
        "Device problems",
        ["Status", "Device", "Instance", "Spec", "Causes", "Check"],
        report.devices.iter().filter(|d| d.is_abnormal()).map(|d| {
            [
                d.status_label(),
                d.friendly_name.clone(),
                d.instance_id.clone(),
                value(d.spec_note.as_deref()),
                d.causes.join(" / "),
                value(d.check_location.as_deref()),
            ]
        }),
    )?;
    table(
        out,
        "Device inventory",
        [
            "Status",
            "Device",
            "Instance",
            "Class",
            "Subsystem",
            "Manufacturer",
            "Service",
            "Image",
            "INF",
            "Version",
            "Date",
            "Provider",
            "Signed",
        ],
        report.devices.iter().map(|d| {
            [
                d.status_label(),
                d.friendly_name.clone(),
                d.instance_id.clone(),
                d.class_name.clone(),
                format!("{:?}", d.subsystem),
                value(d.manufacturer.as_deref()),
                value(d.driver_service.as_deref()),
                value(d.driver_binary_path.as_deref()),
                value(d.driver_inf.as_deref()),
                value(d.driver_version.as_deref()),
                value(d.driver_date.as_deref()),
                value(d.driver_provider.as_deref()),
                value(d.is_signed),
            ]
        }),
    )?;
    table(
        out,
        "USB devices",
        [
            "Instance",
            "VID",
            "PID",
            "Speed",
            "Descriptor failure",
            "Downgraded",
            "Disconnects / resets",
            "Storm",
        ],
        report.devices.iter().filter_map(|d| {
            d.usb_detail.as_ref().map(|u| {
                [
                    d.instance_id.clone(),
                    value(u.vid.as_deref()),
                    value(u.pid.as_deref()),
                    value(u.reported_speed.as_deref()),
                    u.is_descriptor_failed.to_string(),
                    u.is_superspeed_capable_downgraded.to_string(),
                    u.recent_disconnect_count.to_string(),
                    u.has_disconnect_storm.to_string(),
                ]
            })
        }),
    )?;
    table(
        out,
        "Recent USB and PnP events",
        [
            "UTC", "Channel", "ID", "Record", "Device", "Instance", "Kind", "Summary",
        ],
        report.recent_usb_events.iter().map(|e| {
            [
                e.timestamp_utc.to_rfc3339(),
                e.channel.clone(),
                value((e.event_id != 0).then_some(e.event_id)),
                value(e.event_record_id),
                value(e.device_name.as_deref()),
                value(e.device_instance_id.as_deref()),
                e.kind.clone(),
                e.summary.clone(),
            ]
        }),
    )?;
    if let Some(delta) = &report.live_delta {
        table(
            out,
            "Last device changes",
            ["UTC", "Change", "Instance"],
            [
                ("Connected", &delta.newly_connected_ids),
                ("Disconnected", &delta.disconnected_ids),
                ("New problem", &delta.newly_problem_ids),
            ]
            .into_iter()
            .flat_map(|(label, ids)| {
                ids.iter().map(move |id| {
                    [
                        delta.triggered_at_utc.to_rfc3339(),
                        label.to_owned(),
                        id.clone(),
                    ]
                })
            }),
        )?;
    }
    table(
        out,
        "Device collection warnings",
        ["Source"],
        report.warnings.iter().map(|s| [s.clone()]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::*;
    #[test]
    fn devices_markdown_contains_driver_evidence_and_escaped_guidance() {
        let mut s = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, None);
        s.devices_drivers = Some(DevicesDriversReport {
            devices: vec![DeviceEntry {
                friendly_name: "a|<b>".into(),
                instance_id: r"USB\VID_1234&PID_ABCD\1".into(),
                status: DeviceHealthStatus::Problem {
                    problem_code: 28,
                    code_name: "CM_PROB_FAILED_INSTALL".into(),
                },
                driver_version: Some("1.2.3".into()),
                spec_note: Some("No driver".into()),
                ..Default::default()
            }],
            recent_usb_events: vec![UsbEventAnomaly {
                event_record_id: Some(23456),
                channel: "System".into(),
                event_id: 219,
                device_name: Some("Display | virtual".into()),
                summary: "UMDF 10118 · Current PnP=OK".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let mut output = Vec::new();
        crate::write_snapshot_markdown(&mut output, &s).unwrap();
        let text = String::from_utf8(output).unwrap();
        for part in [
            "Devices & drivers",
            "a\\|&lt;b&gt;",
            "No driver",
            "1.2.3",
            "System | 219 | 23456",
            "Display \\| virtual",
            "UMDF 10118 · Current PnP=OK",
        ] {
            assert!(text.contains(part), "{text}");
        }
    }
}
