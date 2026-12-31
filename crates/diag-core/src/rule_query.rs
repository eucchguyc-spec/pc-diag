//! Map existing UI/CLI aliases into typed criteria. Numeric stop codes use
//! debugger hex notation. Event IDs and Device Manager numbers are decimal.
use diag_model::{
    DeviceEntry, DeviceHealthStatus, KnownErrorMatchCriteria as Criteria, KnownErrorRule,
    KnownErrorsIndex,
    code_catalog::{self, CodeCategory},
};
use std::collections::BTreeMap;

fn hex(text: &str) -> Option<String> {
    let digits = text.trim();
    let digits = digits.strip_prefix("0x").unwrap_or(digits);
    if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16)
        .ok()
        .map(|n| format!("0x{n:08X}"))
}
fn suffix(code: &str) -> Option<u32> {
    let start = code.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    code[start..].parse().ok()
}
fn channel_for(event: &str) -> &'static str {
    match event {
        "AppError 1000" | "AppHang 1002" => "Application",
        "Servicing 2" | "Servicing 4" => "Setup",
        "Kernel-PnP 400" | "Kernel-PnP 410" | "Kernel-PnP 411" | "Kernel-PnP 420" => {
            "Microsoft-Windows-Kernel-PnP/Configuration"
        }
        _ => "System",
    }
}

// Free-text lookups do not have raw event metadata. Only infer channels
// for explicit provider names; a bare number must keep its old meaning.
fn wireless_channel(code: &str) -> Option<&'static str> {
    let (provider, id) = code.rsplit_once(char::is_whitespace)?;
    id.parse::<u32>().ok()?;
    match provider.trim_end() {
        "wlan-autoconfig" | "microsoft-windows-wlan-autoconfig" => {
            Some("Microsoft-Windows-WLAN-AutoConfig/Operational")
        }
        "bthusb" | "ndis" | "microsoft-windows-ndis" => Some("System"),
        name if name.starts_with("netwtw") => Some("System"),
        _ => None,
    }
}

pub fn rule_query(
    code: &str,
    channel: Option<&str>,
    fields: &BTreeMap<String, String>,
) -> Criteria {
    let mut query = Criteria::default();
    let code = code.trim();
    if code.is_empty() || code.len() > 256 {
        return query;
    }
    let lower = code.to_ascii_lowercase();
    let value = |keys: &[&str]| {
        fields
            .iter()
            .find(|(k, _)| keys.iter().any(|name| k.eq_ignore_ascii_case(name)))
            .map(|(_, v)| v.as_str())
    };
    query.vid_pid_prefix = value(&[
        "deviceinstanceid",
        "instance_id",
        "deviceid",
        "device_instance_id",
    ])
    .map(str::to_owned);
    query.driver_name =
        value(&["drivername", "driver_name", "service", "driver"]).map(str::to_owned);
    let provider = value(&["provider", "providername", "source"]).unwrap_or("");
    let mut keywords = format!("{code} {provider}");
    let matched = code_catalog::lookup(code);
    if let Some(ch) = channel
        && let Ok(id) = code.parse::<u32>()
    {
        // A raw decimal ID in an event record is not a Device Manager code.
        query.event_channel = Some(ch.into());
        query.event_id = Some(id);
    } else if let Some(default) = wireless_channel(&lower) {
        query.event_channel = Some(channel.unwrap_or(default).into());
        query.event_id = suffix(code);
    } else if let Some((kind, number)) = lower.split_once(" code ")
        && matches!(kind, "usb" | "wi-fi" | "wifi" | "bluetooth")
    {
        query.cm_prob_code = number.trim().parse().ok();
        if kind == "usb" {
            query.vid_pid_prefix.get_or_insert_with(|| "USB\\".into());
        } else if kind == "wifi" {
            keywords.push_str(" Wi-Fi");
        }
    } else if let [d] = matched.as_slice() {
        keywords.push_str(&format!(" {} {}", d.code, d.symbol));
        match d.category {
            CodeCategory::DeviceProblem => query.cm_prob_code = suffix(d.code),
            CodeCategory::LiveKernelEvent => {
                query.live_dump_code = hex(&d.code.to_ascii_lowercase().replace("lke", ""))
            }
            CodeCategory::BugCheck => query.bugcheck_code = hex(&d.code.to_ascii_lowercase()),
            CodeCategory::EventLog => {
                query.event_channel = Some(channel.unwrap_or_else(|| channel_for(d.code)).into());
                query.event_id = suffix(d.code);
            }
            _ => {}
        }
    } else if let Some(digits) = lower
        .strip_prefix("lke")
        .or_else(|| lower.strip_prefix("livekernelevent"))
        .or_else(|| lower.strip_prefix("livedump"))
    {
        query.live_dump_code = hex(digits);
    } else if let Some(digits) = lower
        .strip_prefix("bugcheck")
        .or_else(|| lower.strip_prefix("bsod"))
    {
        query.bugcheck_code = hex(digits);
    } else if let Some(digits) = lower
        .strip_prefix("cm_prob")
        .or_else(|| lower.strip_prefix("code "))
    {
        query.cm_prob_code = digits.trim().parse().ok();
    } else if lower.starts_with("0x") {
        query.bugcheck_code = hex(&lower);
    } else if channel.is_some() || !provider.is_empty() {
        query.event_channel = channel.map(str::to_owned);
        query.event_id = suffix(code);
    }
    query.keyword_contains = Some(keywords);
    query
}

pub fn device_rule<'a>(
    index: &'a KnownErrorsIndex,
    device: &DeviceEntry,
) -> Option<&'a KnownErrorRule> {
    let code = device.problem_code().or_else(|| {
        if device
            .usb_detail
            .as_ref()
            .is_some_and(|u| u.is_descriptor_failed)
        {
            Some(43)
        } else if device.status == DeviceHealthStatus::NotStarted {
            Some(0)
        } else {
            None
        }
    });
    let id = if device.is_usb() && !device.instance_id.to_ascii_uppercase().starts_with("USB\\") {
        format!("USB\\{}", device.instance_id)
    } else {
        device.instance_id.clone()
    };
    let mut query = Criteria {
        cm_prob_code: code,
        vid_pid_prefix: Some(id),
        keyword_contains: Some(device.friendly_name.clone()),
        ..Default::default()
    };
    let mut fallback = None;
    for driver in [
        device.driver_file(),
        device.driver_service.as_deref(),
        device.driver_inf.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        query.driver_name = Some(driver.to_owned());
        if let Some(rule) = index.find(&query) {
            if rule.match_criteria.driver_name.is_some() {
                return Some(rule);
            }
            fallback = Some(rule);
        }
    }
    fallback.or_else(|| index.find(&query))
}

pub fn apply_device_rules(index: &KnownErrorsIndex, device: &mut DeviceEntry) {
    if let Some(rule) = device_rule(index, device) {
        device.spec_note = Some(rule.spec.clone());
        device.causes.clone_from(&rule.causes);
        device.check_location = Some(rule.check.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wireless_rules_match_full_sources_without_colliding_on_event_id() {
        let db = diag_model::builtin_known_errors_index();
        let find = |name, channel| {
            db.find(&rule_query(name, channel, &BTreeMap::new()))
                .map(|r| r.id.as_str())
        };
        for (query, id) in [
            ("WHEA 17", "whea-17"),
            ("Netwtw 5002", "netwtw-5002"),
            ("Netwtw14 5007", "netwtw-5007"),
            ("BTHUSB 17", "bthusb-17"),
            ("BTHUSB 18", "bthusb-18"),
            ("WLAN-AutoConfig 4003", "wlan-autoconfig-4003"),
            ("USB Code 43", "win-pnp-code-43-usb"),
            ("Wi-Fi Code 43", "wifi-code-43"),
            ("Bluetooth Code 45", "bluetooth-code-45"),
        ] {
            assert_eq!(find(query, None), Some(id), "{query}");
        }
        assert_eq!(find("BTHUSB 17", Some("Application")), None);
        assert_eq!(find("WLAN-AutoConfig 4003", Some("System")), None);
    }
    #[test]
    fn aliases_keep_event_providers_and_hex_spaces_separate() {
        let index = diag_model::builtin_known_errors_index();
        let find = |name| {
            index
                .find(&rule_query(name, None, &BTreeMap::new()))
                .map(|r| r.id.as_str())
        };
        assert_eq!(find("WHEA 19"), Some("whea-19-corrected"));
        assert_ne!(find("WindowsUpdateClient 19"), find("WHEA 19"));
        let mut fields =
            BTreeMap::from([("Provider".into(), "Microsoft-Windows-WHEA-Logger".into())]);
        let q = rule_query("19", Some("System"), &fields);
        assert_eq!(index.find(&q).unwrap().id, "whea-19-corrected");
        fields.insert("Provider".into(), "WindowsUpdateClient".into());
        assert!(
            index
                .find(&rule_query("19", Some("System"), &fields))
                .is_none()
        );
        assert_eq!(find("BugCheck 0x124"), Some("bugcheck-0x00000124"));
        assert_eq!(find("LKE 141"), Some("livedump-0x00000141"));
        assert_ne!(find("BugCheck 0x141"), find("LKE 141"));
        assert!(find("CM_PROB 43").is_some());
        assert!(
            index
                .find(&rule_query(
                    "WHEA 19",
                    Some("Application"),
                    &BTreeMap::new()
                ))
                .is_none()
        );
    }
    #[test]
    fn driver_filename_is_matched_even_when_service_name_is_different() {
        let mut db = diag_model::builtin_known_errors();
        let mut specific = db
            .entries
            .iter()
            .find(|r| r.id == "win-pnp-code-43-usb")
            .unwrap()
            .clone();
        specific.id = "driver-43".into();
        specific.match_criteria.driver_name = Some("Example.sys".into());
        db.entries.push(specific);
        let index = KnownErrorsIndex::new(db);
        let d = DeviceEntry {
            status: DeviceHealthStatus::Problem {
                problem_code: 43,
                code_name: String::new(),
            },
            subsystem: diag_model::DeviceSubsystem::Usb,
            driver_binary_path: Some(r"C:\Windows\System32\drivers\example.sys".into()),
            driver_service: Some("Example".into()),
            ..Default::default()
        };
        assert_eq!(device_rule(&index, &d).unwrap().id, "driver-43");
    }
    #[test]
    fn device_lookup_keeps_usb_specific_advice() {
        let mut d = DeviceEntry {
            status: DeviceHealthStatus::Problem {
                problem_code: 43,
                code_name: String::new(),
            },
            subsystem: diag_model::DeviceSubsystem::Usb,
            ..Default::default()
        };
        apply_device_rules(diag_model::builtin_known_errors_index(), &mut d);
        assert!(d.spec_note.unwrap().contains("USB"));
    }
}
