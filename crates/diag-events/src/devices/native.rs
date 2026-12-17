use super::*;
use crate::eventlog::{
    decode_channel_xml,
    native::{channel_enabled, visit_recent},
};
use crate::umdf::{FRAMEWORK, GENERAL};

fn query(channels: &[&str]) -> String {
    let mut xml = String::from("<QueryList><Query Id='0'>");
    for &channel in channels {
        let select = if channel == SYSTEM {
            format!(
                "((Provider[@Name='{PNP}'] or Provider[@Name='Kernel-PnP']) and EventID=219) or \
                (Provider[@Name='{GENERAL}'] and (EventID=12 or EventID=13)) or \
                (Provider[@Name='{FRAMEWORK}'] and EventID=10118) or \
                ((Provider[@Name='{HUB}'] or Provider[@Name='USBHUB3']) and (EventID=120 or Level=1 or Level=2 or Level=3))"
            )
        } else {
            format!(
                "Provider[@Name='{PNP}'] and (EventID=400 or EventID=410 or EventID=411 or EventID=420)"
            )
        };
        xml.push_str(&format!("<Select Path='{channel}'>*[System[({select}) and \
            TimeCreated[timediff(@SystemTime) &gt;= 0 and timediff(@SystemTime) &lt;= 604800000]]]</Select>"));
    }
    xml.push_str("</Query></QueryList>");
    xml
}

#[derive(Default)]
struct Input {
    records: Vec<RawEventRecord>,
    warnings: BTreeSet<String>,
    read: usize,
}

impl Input {
    fn read(&mut self, channels: &[&str]) {
        if self.read >= INPUT_LIMIT {
            return;
        }
        let result = visit_recent(
            channels[0],
            &query(channels),
            INPUT_LIMIT - self.read,
            |xml| {
                self.read += 1;
                match xml {
                    Ok(xml) => match decode_channel_xml(&xml) {
                        Ok(record) => self.records.push(record),
                        Err(_) => {
                            self.warnings.insert("UsbPnP:InvalidEventXml".into());
                        }
                    },
                    Err(e) => {
                        self.warnings
                            .insert(format!("UsbPnP:EvtRender:0x{:08X}", e.code().0));
                    }
                }
            },
        );
        if let Err((op, err)) = result {
            // A missing or restricted channel must not hide the readable one.
            // Split only on query-open failure, before a single row was read.
            if channels.len() > 1 && op == "EvtQuery" {
                for ch in channels {
                    self.read(&[ch]);
                }
            } else {
                self.warnings.insert(format!(
                    "UsbPnP:{}:{op}:0x{:08X}",
                    channels.join("+"),
                    err.code().0
                ));
            }
        }
    }
}

pub(super) fn collect() -> UsbPnpEvidence {
    let mut input = Input::default();
    for ch in [SYSTEM, CONFIG] {
        match channel_enabled(ch) {
            Ok(true) => {}
            Ok(false) => {
                input.warnings.insert(format!("UsbPnP:{ch}:Disabled"));
            }
            Err(e) => {
                input
                    .warnings
                    .insert(format!("UsbPnP:{ch}:State:0x{:08X}", e.code().0));
            }
        }
    }
    // One reverse, multi-channel query shares the 500-event budget.
    input.read(&[SYSTEM, CONFIG]);
    let mut evidence = analyze_records(input.records, std::time::SystemTime::now().into());
    evidence.warnings = input.warnings.into_iter().collect();
    if input.read == INPUT_LIMIT {
        evidence.warnings.push("UsbPnP:InputLimit=500".into());
    }
    evidence
}

#[test]
fn structured_query_bounds_both_channels_before_rendering() {
    let xml = query(&[SYSTEM, CONFIG]);
    assert_eq!(xml.matches("604800000").count(), 2);
    for expected in [
        "Path='System'",
        CONFIG,
        PNP,
        HUB,
        "EventID=219",
        GENERAL,
        FRAMEWORK,
        "EventID=10118",
        "EventID=400",
        "EventID=410",
        "EventID=411",
        "EventID=420",
    ] {
        assert!(xml.contains(expected));
    }
}
