use super::*;
use state::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ShutdownReason {
    pub planned: bool,
    pub major: u8,
    pub minor: u16,
    pub major_symbol: &'static str,
    pub minor_symbol: &'static str,
}

fn shutdown_parts(code: u32) -> (ShutdownReason, [&'static Entry; 3]) {
    let planned = code & 0x8000_0000 != 0;
    let major = (code >> 16) as u8;
    let minor = code as u16;
    let main = &MAJOR[usize::from(major).min(MAJOR.len() - 1)];
    // reason.h leaves the minor range 0x1B..=0x1F unassigned.
    let detail = &MINOR[match minor {
        0..=0x1a => usize::from(minor),
        0x20..=0x22 => 0x1b + usize::from(minor - 0x20),
        0xff => MINOR.len() - 2,
        _ => MINOR.len() - 1,
    }];
    let reason = ShutdownReason {
        planned,
        major,
        minor,
        major_symbol: main.symbol,
        minor_symbol: detail.symbol,
    };
    (reason, [&PLANNED[usize::from(planned)], main, detail])
}

pub fn decode_shutdown_reason(code: u32) -> ShutdownReason {
    shutdown_parts(code).0
}

fn kp41(bugcheck: u32, button: u64, sleep: bool, english: bool) -> Vec<CodeDefinition> {
    let variant = if bugcheck != 0 {
        2
    } else if button != 0 {
        1
    } else {
        0
    };
    let mut rows = vec![POWER[variant].localize(english)];
    if sleep {
        rows.push(POWER[3].localize(english));
    }
    if bugcheck != 0 {
        rows.extend(lookup_localized(
            &format!("BugCheck 0x{bugcheck:x}"),
            english,
        ));
    }
    rows
}

pub fn decode_kp41(
    bugcheck: u32,
    power_button_ts: u64,
    sleep_in_progress: bool,
) -> Vec<CodeDefinition> {
    kp41(bugcheck, power_button_ts, sleep_in_progress, false)
}

fn whea(p1: u64) -> &'static Entry {
    &WHEA[match p1 {
        0 => 0,
        4 => 1,
        5 => 2,
        7 => 3,
        _ => 4,
    }]
}

pub fn decode_whea_124_p1(p1: u64) -> CodeDefinition {
    whea(p1).localize(false)
}

fn bits(mask: u64, flags: &[Entry], table: &[Entry], english: bool) -> Vec<CodeDefinition> {
    if mask == 0 {
        return vec![flags[1].localize(english)];
    }
    let mut rows: Vec<_> = table
        .iter()
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .map(|(_, r)| r.localize(english))
        .collect();
    if (mask >> table.len()) != 0 {
        rows.push(flags[2].localize(english));
    }
    rows
}

pub fn decode_nvme_critical_warning(mask: u8) -> Vec<CodeDefinition> {
    bits(u64::from(mask), FLAGS, NVME, false)
}

pub fn decode_nvml_throttle(mask: u64) -> Vec<CodeDefinition> {
    bits(mask, NVML_FLAGS, NVML, false)
}

fn field<'a>(fields: &'a Fields, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)))
        .map(|(_, v)| v.trim())
}
fn number(v: &str, hex: bool) -> Option<u64> {
    if let Some(v) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        return u64::from_str_radix(v, 16).ok();
    }
    u64::from_str_radix(v, if hex { 16 } else { 10 }).ok()
}

fn param(fields: &Fields, keys: &[&str], arg: &str) -> Option<u64> {
    if let Some(v) = field(fields, keys) {
        number(v, false)
    } else {
        number(field(fields, &[arg])?, true)
    }
}

fn status(value: u64, english: bool) -> Option<CodeDefinition> {
    // NTSTATUS may be sign-extended into a 64-bit dump word.
    if value >> 32 != 0 && value >> 32 != u64::from(u32::MAX) {
        return None;
    }
    kernel::STATUS
        .iter()
        .find(|r| parse_hex(r.code) == Some(value as u32))
        .map(|r| r.localize(english))
}

fn stop_detail(code: u32, fields: &Fields, nested: bool, english: bool) -> Option<CodeDefinition> {
    let names = match code {
        0x116 => ["BugcheckParameter3", "Parameter3", "P3", "Param3"],
        0x7a => ["BugcheckParameter2", "Parameter2", "P2", "Param2"],
        0x124 | 0x1e | 0x3b | 0x7e => ["BugcheckParameter1", "Parameter1", "P1", "Param1"],
        _ => return None,
    };
    // In KP41 the positional arguments describe the restart. Only explicitly
    // named bug check parameters carry the nested dump words.
    let raw = field(fields, if nested { &names[..2] } else { &names })?;
    let value = number(raw, true)?;
    if code == 0x124 {
        Some(whea(value).localize(english))
    } else {
        status(value, english)
    }
}

/// Only dispatch when a record is identified unambiguously. In particular,
/// absent event fields are not observations of zero.
pub fn decode_dynamic(code: &str, fields: &Fields, english: bool) -> Vec<CodeDefinition> {
    if fields.is_empty() {
        return Vec::new();
    }
    let defs = lookup_localized(code, english);
    let [def] = defs.as_slice() else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    match def.code {
        "KP41" => {
            let Some(bug) =
                param(fields, &["BugcheckCode"], "p1").and_then(|v| u32::try_from(v).ok())
            else {
                return rows;
            };
            let button = param(fields, &["PowerButtonTimestamp"], "p2");
            if bug == 0 && button.is_none() {
                return rows;
            }
            let sleep = field(fields, &["SleepInProgress", "p3"]).is_some_and(|v| {
                v.eq_ignore_ascii_case("true") || number(v, false).is_some_and(|n| n != 0)
            });
            rows = kp41(bug, button.unwrap_or_default(), sleep, english);
            rows.extend(stop_detail(bug, fields, true, english));
        }
        key if def.category == CodeCategory::BugCheck => {
            rows.extend(parse_hex(key).and_then(|n| stop_detail(n, fields, false, english)));
        }
        "User32 1074" => {
            if let Some(n) =
                param(fields, &["ReasonCode", "Param4"], "p1").and_then(|v| u32::try_from(v).ok())
            {
                rows.extend(shutdown_parts(n).1.map(|r| r.localize(english)));
            }
        }
        "Kernel-Boot 27" => {
            if let Some(n) = param(fields, &["BootType"], "p1") {
                rows.push(BOOT[n.min(3) as usize].localize(english));
            }
        }
        "NVMe CriticalWarning" => {
            if let Some(mask) = param(
                fields,
                &["CriticalWarning", "critical_warning", "mask"],
                "p1",
            )
            .filter(|n| *n <= 255)
            {
                rows = bits(mask, FLAGS, NVME, english);
            }
        }
        "NVML ThrottleReasons" => {
            if let Some(mask) = param(
                fields,
                &["ThrottleReasons", "throttle_reasons", "mask"],
                "p1",
            ) {
                rows = bits(mask, NVML_FLAGS, NVML, english);
            }
        }
        "AppError 1000" => {
            if let Some(n) = field(fields, &["ExceptionCode"]).and_then(parse_hex) {
                rows.extend(status(u64::from(n), english));
            }
        }
        _ => {}
    }
    rows
}
