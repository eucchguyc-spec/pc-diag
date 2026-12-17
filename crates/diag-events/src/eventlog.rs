//! System log selectors and decoding, independent of the Win32 transport.
use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use diag_model::RawEventRecord;
use serde::Deserialize;
use thiserror::Error;

#[cfg(windows)]
pub(crate) mod native;
#[cfg(windows)]
pub(crate) use native::collect;
#[cfg(windows)]
pub use native::{channel_enabled, visit_channel_xml};

enum Filter {
    Ids(&'static [u32]),
    ErrorsAndWarnings,
}

use Filter::{ErrorsAndWarnings, Ids};

const SOURCES: &[(&str, Filter)] = &[
    ("Microsoft-Windows-Kernel-Power", Ids(&[41])),
    ("EventLog", Ids(&[6008])),
    ("User32", Ids(&[1074])),
    ("Microsoft-Windows-WER-SystemErrorReporting", Ids(&[1001])),
    ("BugCheck", Ids(&[1001])),
    ("Display", Ids(&[4101])),
    ("nvlddmkm", Ids(&[0, 13, 14, 153])),
    ("amdwddmg", ErrorsAndWarnings),
    ("Microsoft-Windows-WHEA-Logger", Ids(&[17, 18, 19])),
    ("stornvme", Ids(&[129])),
    ("disk", Ids(&[7, 11, 51, 153])),
    ("Ntfs", Ids(&[55, 137])),
    ("Microsoft-Windows-Ntfs", Ids(&[55, 137])),
];

// Microsoft limits a simple XPath query to 20 expressions. One structured
// query with separate selectors stays below this limit per XPath.
#[cfg(any(windows, test))]
fn system_query(days: u32) -> String {
    let milliseconds = u64::from(days) * 86_400_000;
    let mut query = String::from("<QueryList><Query Id='0' Path='System'>");
    for (provider, filter) in SOURCES {
        let condition = match filter {
            Ids(ids) => ids
                .iter()
                .map(|id| format!("EventID={id}"))
                .collect::<Vec<_>>()
                .join(" or "),
            ErrorsAndWarnings => String::from("Level=2 or Level=3"),
        };
        // Both spellings occur in classic disk events.
        let provider = match *provider {
            "disk" => "(Provider[@Name='disk'] or Provider[@Name='Disk'])".into(),
            name => format!("Provider[@Name='{name}']"),
        };
        query.push_str(&format!(
            "<Select Path='System'>*[System[{provider} and ({condition}) \
             and TimeCreated[timediff(@SystemTime) &gt;= 0 and timediff(@SystemTime) &lt;= {milliseconds}]]]</Select>"
        ));
    }
    query.push_str("</Query></QueryList>");
    query
}

/// Errors returned when decoding one rendered System event.
#[derive(Debug, Error)]
pub enum EventXmlError {
    /// Malformed XML, missing metadata, or an invalid timestamp or number.
    #[error("InvalidEventXml")]
    InvalidXml(#[from] quick_xml::DeError),
    /// The provider, ID or level does not match a System log selector.
    #[error("NotWhitelisted")]
    NotWhitelisted,
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "System")]
    system: System,
    #[serde(rename = "EventData", default)]
    event_data: EventData,
    #[serde(rename = "UserData", default)]
    user_data: UserData,
}

#[derive(Deserialize)]
struct System {
    #[serde(rename = "Provider")]
    provider: Provider,
    #[serde(rename = "TimeCreated")]
    time: TimeCreated,
    #[serde(rename = "EventID")]
    id: u32,
    #[serde(rename = "Level", default)]
    level: u8,
    #[serde(rename = "EventRecordID")]
    record_id: Option<String>,
    #[serde(rename = "Channel")]
    channel: Option<String>,
    #[serde(rename = "Execution")]
    execution: Option<Execution>,
}

#[derive(Deserialize)]
struct Execution {
    #[serde(rename = "@ProcessID")]
    process_id: Option<String>,
    #[serde(rename = "@ThreadID")]
    thread_id: Option<String>,
}

#[derive(Deserialize)]
struct Provider {
    #[serde(rename = "@Name")]
    name: String,
}

#[derive(Deserialize)]
struct TimeCreated {
    #[serde(rename = "@SystemTime")]
    timestamp: DateTime<Utc>,
}

#[derive(Deserialize, Default)]
struct EventData {
    #[serde(rename = "Data", default)]
    values: Vec<Data>,
}

// A provider template may render UserData/<template>/<field> instead
// of a sequence of EventData/Data insertion strings.
#[derive(Deserialize, Default)]
struct UserData {
    #[serde(rename = "$value", default)]
    templates: Vec<Fields>,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "@Name")]
    name: Option<String>,
    #[serde(rename = "$text", default)]
    value: String,
}

/// Decode one whitelisted event. Positional data keeps its one-based param
/// number alongside the stable field names used for incident classification.
pub fn parse_event_xml(xml: &str, include_raw_xml: bool) -> Result<RawEventRecord, EventXmlError> {
    let mut record = decode_channel_xml(xml)?;
    let Some((source, _)) = SOURCES.iter().find(|(name, filter)| {
        record.provider.eq_ignore_ascii_case(name)
            && match filter {
                Ids(ids) => ids.contains(&record.event_id),
                ErrorsAndWarnings => matches!(record.level, 2 | 3),
            }
    }) else {
        return Err(EventXmlError::NotWhitelisted);
    };
    normalize(source, record.event_id, &mut record.fields);
    record.raw_xml = include_raw_xml.then(|| xml.to_owned());
    Ok(record)
}

/// Extract the original fields from a channel-specific query. Callers apply
/// their own selectors. Incident classification uses parse_event_xml instead.
pub fn decode_channel_xml(xml: &str) -> Result<RawEventRecord, EventXmlError> {
    let Event {
        system,
        event_data,
        user_data,
    } = quick_xml::de::from_str(xml)?;
    let mut fields: Fields = user_data
        .templates
        .into_iter()
        .flatten()
        .filter(|(key, _)| !key.starts_with(['@', '$']))
        .collect();
    for (index, data) in event_data.values.into_iter().enumerate() {
        let name = data
            .name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("param{}", index + 1));
        fields.insert(name, data.value);
    }
    // Only the System header can identify a record. Keep the original text
    // in fields for legacy incident keys and raw field exports.
    let event_record_id = system
        .record_id
        .as_deref()
        .and_then(|value| value.trim().parse::<u64>().ok());
    if let Some(record_id) = system.record_id {
        fields.insert("EventRecordID".into(), record_id);
    }
    // Only trust execution attributes from System. Provider insertion
    // strings may use the same names. Keep other event schemas unchanged.
    if matches!(system.id, 219 | 10118) {
        use crate::umdf::{PID, TID};
        fields.remove(PID);
        fields.remove(TID);
        if let Some(exec) = system.execution {
            for (name, value) in [(PID, exec.process_id), (TID, exec.thread_id)] {
                if let Some(id) = value.and_then(|s| s.parse::<u32>().ok()) {
                    fields.insert(name.into(), id.to_string());
                }
            }
        }
    }
    Ok(RawEventRecord {
        timestamp_utc: system.time.timestamp,
        provider: system.provider.name,
        event_id: system.id,
        channel: system.channel.filter(|s| !s.trim().is_empty()),
        event_record_id,
        level: system.level,
        fields,
        raw_xml: None,
    })
}

type Fields = BTreeMap<String, String>;

fn alias(fields: &mut Fields, key: &str, alternatives: &[&str]) {
    if fields.get(key).is_some_and(|s| !s.trim().is_empty()) {
        return;
    }
    if let Some(value) = alternatives
        .iter()
        .find_map(|&k| fields.get(k).filter(|s| !s.trim().is_empty()))
    {
        fields.insert(key.into(), value.clone());
    }
}

fn has_device_path(fields: &Fields, key: &str) -> bool {
    const PREFIX: &str = r"\Device\";
    fields
        .get(key)
        .and_then(|s| s.trim_start().get(..PREFIX.len()))
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PREFIX))
}

fn normalize(source: &str, id: u32, fields: &mut Fields) {
    match source {
        "Microsoft-Windows-Kernel-Power" => {
            alias(fields, "BugcheckCode", &["BugCheckCode", "param1"]);
            alias(fields, "SleepInProgress", &["param6"]);
            alias(fields, "PowerButtonTimestamp", &["param7"]);
        }
        "EventLog" => {
            // These are locale-specific strings. Keep them verbatim.
            alias(fields, "UnexpectedShutdownTime", &["param1"]);
            alias(fields, "UnexpectedShutdownDate", &["param2"]);
        }
        "User32" => {
            alias(fields, "ProcessName", &["param1"]);
            alias(fields, "ReasonCode", &["param4"]);
            alias(fields, "ShutdownType", &["param5"]);
        }
        "Microsoft-Windows-WER-SystemErrorReporting" | "BugCheck" => normalize_bugcheck(fields),
        "Display" => alias(fields, "DriverName", &["Driver", "param1"]),
        "nvlddmkm" | "amdwddmg" => {
            alias(fields, "DriverName", &["Driver"]);
            if has_device_path(fields, "param1") {
                alias(fields, "DeviceName", &["param1"]);
            }
        }
        "Microsoft-Windows-WHEA-Logger" => {
            alias(fields, "ApicId", &["ApicID", "APICID"]);
            alias(fields, "MCABank", &["McaBank"]);
            alias(fields, "VendorId", &["VendorID"]);
            alias(fields, "DeviceId", &["DeviceID"]);
        }
        "stornvme" | "disk" | "Ntfs" | "Microsoft-Windows-Ntfs" => normalize_storage(id, fields),
        _ => {}
    }
}

fn normalize_storage(id: u32, fields: &mut Fields) {
    alias(
        fields,
        "DeviceName",
        &["Device", "DriveName", "VolumeId", "param1"],
    );
    match id {
        // Ntfs 137 can have a blank first insertion before the volume name.
        137 => alias(fields, "DeviceName", &["param2"]),
        153 => {
            // Classic disk insertions are path, LBA, disk number, PDO.
            // Older records can use the second slot for the PDO instead.
            if has_device_path(fields, "param2") {
                alias(fields, "PdoName", &["param2"]);
            } else {
                alias(fields, "LogicalBlockAddress", &["param2"]);
                alias(fields, "DiskNumber", &["param3"]);
                alias(fields, "PdoName", &["param4"]);
            }
            alias(fields, "DeviceName", &["PdoName"]);
        }
        _ => {}
    }
}

fn normalize_bugcheck(fields: &mut Fields) {
    alias(fields, "BugcheckCode", &["BugCheckCode"]);
    for i in 1..=4 {
        alias(
            fields,
            &format!("Parameter{i}"),
            &[
                &format!("BugcheckParameter{i}"),
                &format!("BugCheckParameter{i}"),
            ],
        );
    }
    // WER 1001 packs "0xCODE (P1, P2, P3, P4)" into param1. Some
    // older records instead supply separate insertion strings.
    let expanded =
        fields.contains_key("param6") && !fields.get("param1").is_some_and(|s| s.contains('('));
    alias(
        fields,
        "DumpFile",
        &[if expanded { "param6" } else { "param2" }],
    );
    if let Some(message) = fields.get("param1").cloned() {
        let mut parts = message
            .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ','))
            .filter(|s| !s.is_empty());
        if let Some(code) = parts.next() {
            fields
                .entry("BugcheckCode".into())
                .or_insert_with(|| code.to_owned());
        }
        for (i, value) in parts.take(4).enumerate() {
            fields
                .entry(format!("Parameter{}", i + 1))
                .or_insert_with(|| value.to_owned());
        }
        if expanded {
            for i in 1..=4 {
                alias(
                    fields,
                    &format!("Parameter{i}"),
                    &[&format!("param{}", i + 1)],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
