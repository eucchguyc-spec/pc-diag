//! A single read-only inspection. The desktop's live watcher, alerts and
//! background update checks are never started from this command.
use super::{Error, output::cell, settings};
use diag_core::{DiagController, PortablePaths};
use diag_model::{WirelessAdapterInfo, WirelessDiagnosticsReport};
use std::{
    io::{self, Write},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum Format {
    Table,
    Json,
}

#[derive(clap::Subcommand)]
pub(super) enum Action {
    /// Correlate gateway, public and optional game-server IPv4 ICMP latency.
    Ping(super::network_ping::Args),
    /// Inspect current and hidden adapters, drivers, power settings and recent events.
    Inspect {
        /// Event history in days (1–365).
        #[arg(long, default_value_t = 14, value_parser = clap::value_parser!(u32).range(1..=365))]
        days: u32,
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
}

fn text(value: &str) -> String {
    if value.trim().is_empty() {
        "-".into()
    } else {
        cell(value, false)
    }
}

fn opt(value: Option<&str>) -> String {
    text(value.unwrap_or_default())
}

fn state(present: bool, code: u32) -> String {
    let status = if present {
        "Present"
    } else {
        "Hidden / disconnected"
    };
    if code == 0 {
        status.into()
    } else {
        format!("{status} · Code {code}")
    }
}

fn adapters(out: &mut dyn Write, kind: &str, rows: &[WirelessAdapterInfo]) -> io::Result<()> {
    let online = rows.iter().filter(|row| row.online()).count();
    writeln!(out, "\n{kind}  Online={online}  Inventory={}", rows.len())?;
    for a in rows {
        writeln!(
            out,
            "{} | {} | {} | {} | link={} | radio={}",
            text(&a.name),
            state(a.is_present, a.cm_prob_code),
            text(&a.chip_vendor),
            text(&a.interface_type),
            text(&a.link_state),
            text(&a.radio_state)
        )?;
        writeln!(
            out,
            "  VID={} PID={} | {} | GUID={}",
            opt(a.vid.as_deref()),
            opt(a.pid.as_deref()),
            text(&a.instance_id),
            opt(a.interface_guid.as_deref())
        )?;
        writeln!(
            out,
            "  Driver  {} | {} | {}",
            opt(a.driver_provider.as_deref()),
            opt(a.driver_version.as_deref()),
            opt(a.driver_date.as_deref())
        )?;
    }
    Ok(())
}

fn table(out: &mut dyn Write, r: &WirelessDiagnosticsReport) -> io::Result<()> {
    writeln!(
        out,
        "Network · LAN / Wi-Fi / Bluetooth  {}  {} days  Inventory={}  Peripherals={}",
        text(&r.collected_at_local),
        r.days,
        r.inventory_available,
        r.peripherals_available
    )?;
    writeln!(
        out,
        "{:?}  {}",
        r.quadrant.quadrant_id,
        text(&r.quadrant.headline)
    )?;
    for warning in &r.warnings {
        writeln!(out, "Warning  {}", text(warning))?;
    }
    for cause in &r.quadrant.likely_causes {
        writeln!(out, "Assessment  {}", text(cause))?;
    }
    for check in &r.quadrant.next_checks {
        writeln!(out, "Check  {}", text(check))?;
    }
    writeln!(out, "\nLAN  Inventory={}", r.lan_adapters.len())?;
    let speed = |n: Option<u64>| n.map_or_else(|| "-".into(), |v| format!("{v} Mbps"));
    for a in &r.lan_adapters {
        writeln!(
            out,
            "{} | {} | {:?} | {} / {} | {} | LUID={} | {}",
            text(&a.name),
            state(a.is_present, a.cm_prob_code),
            a.oper_status,
            speed(a.link_speed_mbps),
            speed(a.max_capability_mbps),
            opt(a.chipset_hint.as_deref()),
            a.interface_luid,
            opt(a.vid_pid.as_deref())
        )?;
        writeln!(
            out,
            "  Driver  {} | {} | {}",
            opt(a.driver_provider.as_deref()),
            opt(a.driver_version.as_deref()),
            opt(a.driver_date.as_deref())
        )?;
        if a.is_speed_degraded {
            writeln!(
                out,
                "  WARN  LAN_SPEED_100_MBPS · Check cable, connectors and router port"
            )?;
        }
        if a.mib_available {
            let m = &a.mib_counters;
            writeln!(
                out,
                "  MIB  Errors In/Out={}/{}  Discards In/Out={}/{}  RX/TX bytes={}/{}",
                m.in_errors, m.out_errors, m.in_discards, m.out_discards, m.rx_bytes, m.tx_bytes
            )?;
        } else {
            writeln!(out, "  MIB  -")?;
        }
    }
    adapters(out, "Wi-Fi", &r.wifi_adapters)?;
    adapters(out, "Bluetooth", &r.bluetooth_adapters)?;
    writeln!(
        out,
        "bthserv  {} | start={}",
        text(&r.bthserv_status),
        text(&r.bthserv_start_type)
    )?;
    for p in &r.peripherals {
        writeln!(
            out,
            "  Peripheral  {} | connected={} | {}",
            text(&p.name),
            p.connected,
            text(&p.instance_id)
        )?;
    }
    writeln!(out, "\nUSB anomalies  {}", r.usb_anomalies.len())?;
    for u in &r.usb_anomalies {
        writeln!(
            out,
            "{} | {} | VID={} PID={} | descriptor_failure={} | suspected_bt_channel={} | {}",
            text(&u.name),
            state(u.is_present, u.cm_prob_code),
            opt(u.vid.as_deref()),
            opt(u.pid.as_deref()),
            u.descriptor_failure,
            u.suspected_bt_channel,
            text(&u.instance_id)
        )?;
    }
    writeln!(out, "\nPower audit  {}", r.power_audit.len())?;
    for p in &r.power_audit {
        writeln!(
            out,
            "{:?} | {} ({}) | {} | {}",
            p.risk_level,
            text(&p.label),
            text(&p.key),
            text(&p.current_value),
            text(&p.explanation)
        )?;
    }
    writeln!(
        out,
        "\nRecent events  {}  (local time)",
        r.recent_events.len()
    )?;
    for e in &r.recent_events {
        let id = e
            .event_record_id
            .map_or_else(|| "-".into(), |n| format!("#{n}"));
        writeln!(
            out,
            "{} | {} {} | {} {} | level={} | {} | {}",
            text(&e.timestamp_local),
            text(&e.provider),
            e.event_id,
            text(&e.channel),
            id,
            e.level,
            text(&e.summary),
            opt(e.rule_id.as_deref())
        )?;
    }
    Ok(())
}

pub(super) fn run(action: Action, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let (days, format) = match action {
        Action::Inspect { days, format } => (days, format),
        Action::Ping(args) => return super::network_ping::run(args, base, out),
    };
    let controller = DiagController::new(settings(base)?, PortablePaths::new(base));
    let report = controller.inspect_wireless(days)?;
    match format {
        Format::Table => table(out, &report)?,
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
    use crate::{Cli, Command};
    use clap::Parser;
    use diag_model::{UsbAnomalyDevice, WirelessEventRecord};

    #[test]
    fn inspect_defaults_and_validation_are_explicit() {
        let args = ["diag-cli", "wireless", "inspect"];
        let parse = |tail: &[&str]| Cli::try_parse_from(args.iter().chain(tail).copied());
        assert!(matches!(
            parse(&[]).unwrap().command,
            Command::Wireless {
                action: Action::Inspect {
                    days: 14,
                    format: Format::Table
                }
            }
        ));
        assert!(matches!(
            parse(&["--days", "365", "--format", "json"])
                .unwrap()
                .command,
            Command::Wireless {
                action: Action::Inspect {
                    days: 365,
                    format: Format::Json
                }
            }
        ));
        assert!(parse(&["--days", "0"]).is_err());
        assert!(parse(&["--days", "366"]).is_err());
        assert!(parse(&["--format", "md"]).is_err());
    }

    #[test]
    fn present_is_printed_once_and_never_implies_a_connection() {
        let mut bytes = Vec::new();
        adapters(
            &mut bytes,
            "Wi-Fi",
            &[WirelessAdapterInfo {
                status: "Present".into(),
                is_present: true,
                link_state: "Disconnected".into(),
                ..Default::default()
            }],
        )
        .unwrap();
        let output = String::from_utf8(bytes).unwrap();
        assert_eq!(output.matches("Present").count(), 1);
        assert!(output.contains("link=Disconnected"));
    }
    #[test]
    fn table_separates_hidden_adapters_usb_symptoms_and_event_ids() {
        let r = WirelessDiagnosticsReport {
            wifi_adapters: vec![WirelessAdapterInfo {
                name: "Wi-Fi\nname|other\u{1b}".into(),
                cm_prob_code: 45,
                driver_version: Some("11.1".into()),
                ..Default::default()
            }],
            usb_anomalies: vec![UsbAnomalyDevice {
                is_present: true,
                cm_prob_code: 43,
                suspected_bt_channel: true,
                ..Default::default()
            }],
            recent_events: vec![WirelessEventRecord {
                provider: "BTHUSB".into(),
                event_id: 17,
                event_record_id: Some(99),
                channel: "System".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut bytes = Vec::new();
        table(&mut bytes, &r).unwrap();
        let rows = String::from_utf8(bytes).unwrap();
        for field in [
            "Wi-Fi name¦other",
            "Hidden / disconnected · Code 45",
            "11.1",
            "Present · Code 43",
            "suspected_bt_channel=true",
            "BTHUSB 17 | System #99",
        ] {
            assert!(rows.contains(field), "{field} missing from {rows}");
        }
        assert!(!rows.contains('\u{1b}'));
    }
}
