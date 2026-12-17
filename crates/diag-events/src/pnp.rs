//! The timeline and device inventory must agree on which insertion string
//! names the device. In event 219 DriverName can be the PnP path itself.
use std::collections::BTreeMap;

type Fields = BTreeMap<String, String>;

fn get<'a>(fields: &'a Fields, name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, v)| k.eq_ignore_ascii_case(name) && !v.trim().is_empty())
        .map(|(_, v)| v.trim())
}

fn instance_path(value: &str) -> bool {
    let mut pieces = value.split('\\');
    value.len() <= 1024
        && !value.chars().any(char::is_control)
        && pieces.next().is_some_and(|v| {
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
        && pieces.next().is_some_and(|v| !v.is_empty())
        && pieces.next().is_some_and(|v| !v.is_empty())
        && pieces.next().is_none()
}

/// This validates the shape for grouping evidence, not for launching programs.
pub(crate) fn instance(fields: &Fields) -> Option<&str> {
    [
        "DeviceInstanceId",
        "DeviceInstance",
        "DeviceInstancePath",
        "InstanceId",
        "DeviceId",
        "DeviceInstanceName",
        "DriverName",
        "param1",
        "param2",
    ]
    .iter()
    .filter_map(|name| get(fields, name))
    .find(|s| instance_path(s))
}

pub(crate) fn driver(fields: &Fields) -> Option<&str> {
    ["FailureName", "ServiceName", "DriverName", "Driver"]
        .iter()
        .filter_map(|name| get(fields, name))
        .find(|s| !instance_path(s))
        .or_else(|| {
            ["param1", "param2"]
                .iter()
                .filter_map(|name| get(fields, name))
                .find(|s| {
                    s.get(..8)
                        .is_some_and(|v| v.eq_ignore_ascii_case(r"\Driver\"))
                })
        })
}
