//! One read-only capture. No watcher, privileged helper or configuration writes.
use super::{Error, output::cell};
use clap::ValueEnum;
use diag_model::{DeviceEntry, DevicesDriversReport, UsbEventAnomaly};
use std::{
    collections::BTreeSet,
    io::{self, Write},
};

#[derive(Clone, Copy, Default, ValueEnum)]
enum Format {
    #[default]
    Table,
    Json,
}
#[derive(Default, clap::Args)]
pub(super) struct Args {
    /// Limit inventory rows to problems and abnormal USB devices. Counts stay system-wide.
    #[arg(long)]
    problems_only: bool,
    /// Limit inventory and event rows to USB.
    #[arg(long)]
    usb_only: bool,
    /// Show associated driver details for each matching device.
    #[arg(long)]
    drivers: bool,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

impl Args {
    fn filter(&self, report: &mut DevicesDriversReport) {
        report.devices.retain(|d| {
            (!self.problems_only || d.is_abnormal())
                && (!self.usb_only || d.is_usb())
                && (!self.drivers || d.has_driver())
        });
        if self.usb_only || self.problems_only || self.drivers {
            let ids: BTreeSet<_> = report
                .devices
                .iter()
                .map(|d| d.instance_id.to_ascii_uppercase())
                .collect();
            report.recent_usb_events.retain(|e| {
                let linked = e
                    .device_instance_id
                    .as_ref()
                    .is_some_and(|id| ids.contains(&id.to_ascii_uppercase()));
                if self.problems_only || self.drivers {
                    return linked;
                }
                linked
                    || e.kind.starts_with("Usb")
                    || e.device_instance_id
                        .as_ref()
                        .is_some_and(|id| id.to_ascii_uppercase().starts_with(r"USB\"))
            });
        }
    }
}
fn text(v: &str) -> String {
    cell(v, false)
}
fn field(v: Option<&str>) -> String {
    text(v.filter(|s| !s.is_empty()).unwrap_or("-"))
}
fn usb(d: &DeviceEntry) -> String {
    let Some(info) = d.usb_detail.as_ref() else {
        return "-".into();
    };
    let mut s = vec![];
    if let (Some(vid), Some(pid)) = (&info.vid, &info.pid) {
        s.push(format!("VID_{}&PID_{}", text(vid), text(pid)));
    }
    if let Some(speed) = &info.reported_speed {
        s.push(text(speed));
    }
    if info.is_descriptor_failed {
        s.push("Descriptor failed".into());
    }
    if info.is_superspeed_capable_downgraded {
        s.push("Speed downgrade".into());
    }
    if info.has_disconnect_storm {
        s.push("Disconnect storm".into());
    }
    if info.has_recent_error {
        s.push("Recent USB error".into());
    }
    s.push(format!("Disconnect/reset {}", info.recent_disconnect_count));
    s.join(" / ")
}

fn event(out: &mut dyn Write, e: &UsbEventAnomaly) -> io::Result<()> {
    let record = e.event_record_id.map_or("-".into(), |v| format!("#{v}"));
    writeln!(
        out,
        "{} | {} {} {} | {} | {} | {} | {}",
        e.timestamp_utc
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        text(&e.channel),
        e.event_id,
        record,
        text(&e.kind),
        field(e.device_name.as_deref()),
        field(e.device_instance_id.as_deref()),
        text(&e.summary)
    )
}

fn table(out: &mut dyn Write, report: &DevicesDriversReport, args: &Args) -> io::Result<()> {
    writeln!(
        out,
        "PnP  {}  Present={}  Problems={}  USB={}  USB issues={}  Code 28={}  Shown={}",
        report
            .collected_at_utc
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        report.total_devices,
        report.problem_device_count,
        report.usb_device_count,
        report.usb_error_count,
        report.missing_driver_count,
        report.devices.len()
    )?;
    if !report.inventory_complete {
        writeln!(out, "Inventory incomplete")?;
    }
    for warning in &report.warnings {
        writeln!(out, "Warning  {}", text(warning))?;
    }
    let problems = report
        .devices
        .iter()
        .filter(|d| d.is_abnormal())
        .collect::<Vec<_>>();
    if !problems.is_empty() {
        writeln!(out, "\nProblems and USB anomalies ({})", problems.len())?;
        for d in problems {
            writeln!(
                out,
                "{} | {} | {}",
                d.status_label(),
                text(&d.friendly_name),
                text(&d.instance_id)
            )?;
            if let Some(note) = &d.spec_note {
                writeln!(out, "  Spec    {}", text(note))?;
            }
            if !d.causes.is_empty() {
                writeln!(out, "  Causes  {}", text(&d.causes.join(" / ")))?;
            }
            if let Some(check) = &d.check_location {
                writeln!(out, "  Check   {}", text(check))?;
            }
        }
    }
    if args.drivers {
        writeln!(
            out,
            "\nDriver file / service | Version | Date | Provider | INF | Package signed | Device | Instance"
        )?;
        for d in &report.devices {
            writeln!(
                out,
                "{} / {} | {} | {} | {} | {} | {} | {} | {}",
                field(d.driver_file()),
                field(d.driver_service.as_deref()),
                field(d.driver_version.as_deref()),
                field(d.driver_date.as_deref()),
                field(d.driver_provider.as_deref()),
                field(d.driver_inf.as_deref()),
                match d.is_signed {
                    Some(true) => "Yes",
                    Some(false) => "No",
                    None => "Unknown",
                },
                text(&d.friendly_name),
                text(&d.instance_id)
            )?;
            if let Some(path) = &d.driver_binary_path {
                writeln!(out, "  ImagePath  {}", text(path))?;
            }
        }
    } else {
        writeln!(
            out,
            "\nStatus | Class | Device | Instance | USB | Driver | Version | Date | Provider"
        )?;
        for d in &report.devices {
            writeln!(
                out,
                "{} | {} | {} | {} | {} | {} | {} | {} | {}",
                d.status_label(),
                text(&d.class_name),
                text(&d.friendly_name),
                text(&d.instance_id),
                usb(d),
                field(d.driver_file().or(d.driver_service.as_deref())),
                field(d.driver_version.as_deref()),
                field(d.driver_date.as_deref()),
                field(d.driver_provider.as_deref())
            )?;
        }
    }
    if !args.drivers || !report.recent_usb_events.is_empty() {
        writeln!(
            out,
            "\nUSB / PnP events (7 days, {})",
            report.recent_usb_events.len()
        )?;
        for e in &report.recent_usb_events {
            event(out, e)?;
        }
    }
    Ok(())
}

pub(super) fn run(args: Args, base: &std::path::Path, out: &mut dyn Write) -> Result<(), Error> {
    let mut report = diag_core::collect_devices_drivers()?;
    let index = crate::rules::index(base);
    for device in &mut report.devices {
        diag_core::apply_device_rules(&index, device);
    }
    args.filter(&mut report);
    match args.format {
        Format::Table => table(out, &report, &args)?,
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, &report)?;
            writeln!(out)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::{DeviceHealthStatus as Status, UsbDeviceDetail};
    fn sample() -> DevicesDriversReport {
        let mut report = DevicesDriversReport {
            devices: vec![
                DeviceEntry {
                    instance_id: r"USB\VID_0000&PID_0002\1".into(),
                    friendly_name: "Bad\nname".into(),
                    status: Status::Problem {
                        problem_code: 43,
                        code_name: "CM_PROB_FAILED_POST_START".into(),
                    },
                    spec_note: Some("Descriptor".into()),
                    usb_detail: Some(UsbDeviceDetail {
                        is_descriptor_failed: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                DeviceEntry {
                    instance_id: r"PCI\GPU\1".into(),
                    driver_binary_path: Some(r"System32\drivers\gpu.sys".into()),
                    driver_version: Some("1.2".into()),
                    ..Default::default()
                },
                DeviceEntry {
                    instance_id: r"USB\VID_1234&PID_9876\2".into(),
                    status: Status::Healthy,
                    usb_detail: Some(Default::default()),
                    ..Default::default()
                },
            ],
            recent_usb_events: vec![
                UsbEventAnomaly {
                    event_id: 411,
                    device_instance_id: Some(r"PCI\GPU\1".into()),
                    ..Default::default()
                },
                UsbEventAnomaly {
                    kind: "UsbDisconnectStorm".into(),
                    device_instance_id: Some(r"USB\VID_046D&PID_C52B\3".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        report.summarize();
        report
    }
    #[test]
    fn boot_warnings_identify_the_virtual_display_without_making_it_a_usb_device() {
        let id = r"ROOT\DISPLAY\0000";
        let name = "Example Virtual Display";
        let mut capture = DevicesDriversReport {
            devices: vec![DeviceEntry {
                friendly_name: name.into(),
                instance_id: id.into(),
                driver_inf: Some("oem52.inf".into()),
                status: Status::Healthy,
                subsystem: diag_model::DeviceSubsystem::Display,
                ..Default::default()
            }],
            recent_usb_events: vec![UsbEventAnomaly {
                channel: "System".into(),
                event_id: 219,
                event_record_id: Some(7250),
                kind: "DriverLoadFailed219".into(),
                device_name: Some(name.into()),
                device_instance_id: Some(id.into()),
                summary: "UMDF 10118 #7249 · Current PnP=OK".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        capture.summarize();
        for args in [
            Args::default(),
            Args {
                drivers: true,
                ..Default::default()
            },
        ] {
            let mut shown = capture.clone();
            args.filter(&mut shown);
            let mut out = vec![];
            table(&mut out, &shown, &args).unwrap();
            let text = String::from_utf8(out).unwrap();
            let row = text
                .lines()
                .find(|s| s.contains("System 219 #7250"))
                .unwrap();
            for value in [name, id, "10118 #7249", "Current PnP=OK"] {
                assert!(row.contains(value), "{row}");
            }
        }
        for args in [
            Args {
                usb_only: true,
                ..Default::default()
            },
            Args {
                problems_only: true,
                ..Default::default()
            },
        ] {
            let mut shown = capture.clone();
            args.filter(&mut shown);
            assert!(shown.devices.is_empty());
            assert!(shown.recent_usb_events.is_empty());
        }
    }

    #[test]
    fn filtered_rows_keep_host_counts_and_disconnected_usb_history() {
        for (args, n, events) in [
            (
                Args {
                    problems_only: true,
                    ..Default::default()
                },
                1,
                0,
            ),
            (
                Args {
                    usb_only: true,
                    ..Default::default()
                },
                2,
                1,
            ),
            (
                Args {
                    drivers: true,
                    ..Default::default()
                },
                1,
                1,
            ),
            (
                Args {
                    drivers: true,
                    usb_only: true,
                    ..Default::default()
                },
                0,
                0,
            ),
        ] {
            let mut r = sample();
            args.filter(&mut r);
            assert_eq!(
                (r.total_devices, r.devices.len(), r.recent_usb_events.len()),
                (3, n, events)
            );
            let mut out = vec![];
            table(&mut out, &r, &args).unwrap();
            let table = String::from_utf8(out).unwrap();
            assert!(!table.contains("Bad\nname"));
            if args.problems_only {
                assert!(table.contains("Code 43") && table.contains("Descriptor"));
            }
            if args.drivers && !args.usb_only {
                assert!(table.contains("gpu.sys") && table.contains("1.2"));
            }
        }
    }
}
