//! Time-bounded evidence only. Never persist SSIDs, MACs or event payloads.
use diag_model::RawEventRecord;

const WLAN: &str = "Microsoft-Windows-WLAN-AutoConfig/Operational";
const CONFIG: &str = "Microsoft-Windows-Kernel-PnP/Configuration";
const WLAN_DIAGNOSTIC: &str = "Microsoft-Windows-WLAN-Autoconfig/Diagnostic";

fn wired(provider: &str, id: u32, level: u8) -> bool {
    match provider {
        "e2fexpress" | "e2fnexpress" | "e1dexpress" | "e1rexpress" => {
            matches!(id, 4 | 9 | 27 | 32) || matches!(level, 1..=3)
        }
        "rt640x64" | "rt25cx21" | "rtcx21x64" | "rt68cx21x64" => true,
        _ => false,
    }
}

/// Only scan / roam operations from the WLAN provider manifest. Generic
/// association events and "scan ignored" notifications are not evidence.
pub fn scan_or_roam(r: &RawEventRecord) -> bool {
    r.channel
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case(WLAN_DIAGNOSTIC))
        && r.provider
            .eq_ignore_ascii_case("Microsoft-Windows-WLAN-AutoConfig")
        && matches!(
            r.event_id,
            14040 | 14071 | 20022 | 20023 | 30000 | 30003 | 30005
        )
}

/// Require provider and ID together. A System 17 or 219 alone is ambiguous.
pub fn wireless_event(record: &RawEventRecord, ids: &[&str]) -> bool {
    let source = record.provider.to_ascii_lowercase();
    let short = source.strip_prefix("microsoft-windows-").unwrap_or(&source);
    let id = record.event_id;
    let channel = record.channel.as_deref().unwrap_or_default();
    if channel.eq_ignore_ascii_case(WLAN) {
        return short == "wlan-autoconfig" && matches!(id, 4001 | 4003 | 8002 | 8003 | 10002);
    }
    if short == "kernel-pnp"
        && matches!(id, 219 | 411)
        && (channel.eq_ignore_ascii_case(CONFIG) || channel.eq_ignore_ascii_case("System"))
    {
        return record.fields.values().any(|v| {
            let text = v.to_ascii_lowercase();
            [
                r"usb\",
                r"bth\",
                r"bthenum\",
                "bthusb",
                "bthport",
                "usb\\vid_",
                "usbhub",
                "usbxhci",
                "bluetooth",
                "wi-fi",
                "wireless",
                "wlan",
                "netwtw",
                "mtkwl",
                "rtwlane",
            ]
            .iter()
            .any(|k| text.contains(k))
                || ids
                    .iter()
                    .any(|s| !s.is_empty() && v.eq_ignore_ascii_case(s))
        });
    }
    if !channel.eq_ignore_ascii_case("System") {
        return false;
    }
    match short {
        p if wired(p, id, record.level) => true,
        "whea-logger" => id == 17,
        "ndis" => id == 10400,
        "bthusb" => matches!(id, 3 | 17 | 18 | 34),
        p if p.starts_with("netwtw") => matches!(id, 5002 | 5005 | 5007),
        p if p.starts_with("rtwlane")
            || p.starts_with("mtkwl")
            || matches!(
                p,
                "bthport" | "usbxhci" | "usb-usbxhci" | "usbhub3" | "usb-usbhub3"
            ) =>
        {
            matches!(record.level, 1..=3)
        }
        _ => false,
    }
}

#[cfg(windows)]
pub fn collect(
    from: chrono::DateTime<chrono::Utc>,
    through: chrono::DateTime<chrono::Utc>,
    ids: &[&str],
) -> (Vec<RawEventRecord>, Vec<String>) {
    collect_window(from, through, ids, false)
}

#[cfg(windows)]
pub fn ping_window(
    from: chrono::DateTime<chrono::Utc>,
    through: chrono::DateTime<chrono::Utc>,
) -> (Vec<RawEventRecord>, Vec<String>) {
    collect_window(from, through, &[], true)
}

#[cfg(windows)]
fn collect_window(
    from: chrono::DateTime<chrono::Utc>,
    through: chrono::DateTime<chrono::Utc>,
    ids: &[&str],
    ping: bool,
) -> (Vec<RawEventRecord>, Vec<String>) {
    use crate::eventlog::{decode_channel_xml, native::visit_recent};
    use std::collections::BTreeSet;
    const LIMIT: usize = 4096;
    let mut records = vec![];
    let mut warnings = BTreeSet::new();
    let stamp =
        |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    // A structured query keeps each XPath short. Match provider prefixes in
    // Rust: Windows Event Log XPath does not implement starts-with().
    let mut system = vec![
        "EventID=5002 or EventID=5005 or EventID=5007 or EventID=10400",
        "((Provider[@Name='Microsoft-Windows-WHEA-Logger'] or Provider[@Name='WHEA-Logger']) and EventID=17)",
        "Provider[@Name='e2fexpress'] or Provider[@Name='e2fnexpress'] or Provider[@Name='e1dexpress'] or Provider[@Name='e1rexpress']",
        "Provider[@Name='rt640x64'] or Provider[@Name='rt25cx21'] or Provider[@Name='rtcx21x64'] or Provider[@Name='rt68cx21x64']",
    ];
    if !ping {
        system.extend(["(Provider[@Name='BTHUSB'] or Provider[@Name='BthUSB'] or Provider[@Name='Microsoft-Windows-BTHUSB'])","EventID=219 or EventID=411"]);
    }
    system.push("Level=1 or Level=2 or Level=3");
    let mut channels = vec![("System", system.as_slice())];
    if ping {
        if matches!(crate::channel_enabled(WLAN_DIAGNOSTIC), Ok(true)) {
            channels.push((WLAN_DIAGNOSTIC,&["EventID=14040 or EventID=14071 or EventID=20022 or EventID=20023 or EventID=30000 or EventID=30003 or EventID=30005"]));
        } else {
            warnings.insert("WLAN Diagnostic 未啟用或無法讀取，不推定背景掃描。".into());
        }
    } else {
        channels.extend([
            (
                WLAN,
                &["EventID=4001 or EventID=4003 or EventID=8002 or EventID=8003 or EventID=10002"]
                    [..],
            ),
            (CONFIG, &["EventID=219 or EventID=411"][..]),
        ]);
    }
    for (channel, filters) in channels {
        // Query broad warning/error sources separately so a flood from an
        // unrelated driver cannot crowd out the explicitly requested IDs.
        let (main, extra) = filters.split_at(if channel == "System" {
            filters.len() - 1
        } else {
            filters.len()
        });
        for part in [main, extra].into_iter().filter(|p| !p.is_empty()) {
            let mut query = format!("<QueryList><Query Id='0' Path='{channel}'>");
            for expression in part {
                query.push_str(&format!("<Select Path='{channel}'>*[System[({expression}) and TimeCreated[@SystemTime &gt;= '{}' and @SystemTime &lt;= '{}']]]</Select>",stamp(from),stamp(through+chrono::TimeDelta::milliseconds(1))));
            }
            query.push_str("</Query></QueryList>");
            let mut read = 0;
            let mut invalid = 0;
            let outcome = visit_recent(channel, &query, LIMIT, |raw| {
                read += 1;
                let Some(mut r) = raw.ok().and_then(|xml| decode_channel_xml(&xml).ok()) else {
                    invalid += 1;
                    return;
                };
                let keep = if ping {
                    let p = r.provider.to_ascii_lowercase();
                    let p = p.strip_prefix("microsoft-windows-").unwrap_or(&p);
                    scan_or_roam(&r)
                        || (channel == "System"
                            && (p.starts_with("netwtw")
                                || (p == "ndis" && r.event_id == 10400)
                                || (p == "whea-logger" && r.event_id == 17)
                                || wired(p, r.event_id, r.level)))
                } else {
                    wireless_event(&r, ids)
                };
                if r.timestamp_utc < from || r.timestamp_utc > through || !keep {
                    return;
                }
                r.fields.clear();
                records.push(r);
            });
            if let Err((op, e)) = outcome {
                warnings.insert(format!("{channel} · {op} 0x{:08X}", e.code().0));
            }
            if read == LIMIT {
                warnings.insert(format!("{channel} · query limit {LIMIT}"));
            }
            if invalid != 0 {
                warnings.insert(format!("{channel} · undecodable {invalid}"));
            }
        }
    }
    records.sort_unstable_by(|a, b| {
        (
            &b.timestamp_utc,
            &b.channel,
            b.event_record_id,
            &b.provider,
            b.event_id,
        )
            .cmp(&(
                &a.timestamp_utc,
                &a.channel,
                a.event_record_id,
                &a.provider,
                a.event_id,
            ))
    });
    records.dedup_by(|a, b| {
        a.event_record_id.is_some()
            && a.channel == b.channel
            && a.event_record_id == b.event_record_id
    });
    if records.len() > 1024 {
        warnings.insert("Wireless · most recent 1024 matches".into());
        records.truncate(1024)
    }
    (records, warnings.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_event_number_is_not_enough_and_pnp_needs_device_evidence() {
        let mut r = RawEventRecord {
            provider: "SomeDriver".into(),
            event_id: 17,
            channel: Some("System".into()),
            level: 3,
            event_record_id: Some(92),
            raw_xml: None,
            timestamp_utc: Default::default(),
            fields: Default::default(),
        };
        assert!(!wireless_event(&r, &[]));
        for (source, id) in [
            ("BTHUSB", 17),
            ("Microsoft-Windows-WHEA-Logger", 17),
            ("Netwtw14", 5002),
            ("Microsoft-Windows-NDIS", 10400),
            ("rtwlane01", 4),
            ("e2fexpress", 27),
            ("e2fnexpress", 32),
            ("rt25cx21", 4),
            ("rt640x64", 27),
            ("USBHUB3", 35),
        ] {
            r.provider = source.into();
            r.event_id = id;
            assert!(wireless_event(&r, &[]));
        }
        r.provider = "Microsoft-Windows-Kernel-PnP".into();
        r.event_id = 219;
        r.fields
            .insert("DeviceInstanceId".into(), r"PCI\OTHER".into());
        assert!(!wireless_event(&r, &[]));
        assert!(wireless_event(&r, &[r"pci\other"]));
        r.fields
            .insert("DeviceInstanceId".into(), r"USB\VID_0E8D&PID_1000".into());
        assert!(wireless_event(&r, &[]));
        r.channel = Some(WLAN.into());
        r.provider = "Microsoft-Windows-WLAN-AutoConfig".into();
        r.event_id = 8003;
        assert!(wireless_event(&r, &[]));
        assert!(!scan_or_roam(&r));
        r.channel = Some(WLAN_DIAGNOSTIC.into());
        for id in [14041, 14055, 11000, 8001] {
            r.event_id = id;
            assert!(!scan_or_roam(&r));
        }
        r.event_id = 20022;
        assert!(scan_or_roam(&r));
    }
}
