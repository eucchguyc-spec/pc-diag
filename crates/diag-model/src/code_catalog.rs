//! Offline Windows diagnostic reference. Only the query and result vectors
//! are owned; all bilingual record text lives in read-only program data.
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum CodeCategory {
    BugCheck,
    NtStatus,
    LiveKernelEvent,
    EventLog,
    ShutdownReason,
    BootType,
    DeviceProblem,
    NvmeCriticalWarning,
    NvmlThrottle,
    Vanguard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CodeDefinition {
    pub category: CodeCategory,
    pub code: &'static str,
    pub symbol: &'static str,
    pub subsystem: &'static str,
    pub is_normal_activity: bool,
    pub spec: &'static str,
    pub param_spec: Option<&'static str>,
    pub causes: &'static [&'static str],
    pub check_locations: &'static [&'static str],
}

type Fields = BTreeMap<String, String>;

struct Guidance {
    causes: [&'static [&'static str]; 2],
    locations: [&'static [&'static str]; 2],
}

struct Entry {
    category: CodeCategory,
    code: &'static str,
    symbol: &'static str,
    subsystem: &'static str,
    normal: bool,
    params: Option<&'static str>,
    spec: [&'static str; 2],
    guidance: &'static Guidance,
}

impl Entry {
    fn localize(&self, english: bool) -> CodeDefinition {
        let lang = usize::from(english);
        CodeDefinition {
            category: self.category,
            code: self.code,
            symbol: self.symbol,
            subsystem: self.subsystem,
            is_normal_activity: self.normal,
            spec: self.spec[lang],
            param_spec: self.params,
            causes: self.guidance.causes[lang],
            check_locations: self.guidance.locations[lang],
        }
    }
}

// Paired literals keep each translation on the same row, with shared
// checkpoints for errors involving the same hardware path.
macro_rules! notes {
    ($name:ident, $zh:expr, $en:expr, $here:expr, $there:expr) => {
        const $name: Guidance = Guidance {
            causes: [&$zh, &$en],
            locations: [&$here, &$there],
        };
    };
}

macro_rules! row {
    ($cat:ident,$code:literal,$symbol:literal,$system:literal,$normal:literal,
        $param:expr,$zh:literal,$en:literal,$where:ident) => {
        Entry {
            category: CodeCategory::$cat,
            code: $code,
            symbol: $symbol,
            subsystem: $system,
            normal: $normal,
            params: $param,
            spec: [$zh, $en],
            guidance: &$where,
        }
    };
}

const ACTIVITY: Guidance = Guidance {
    causes: [&[], &[]],
    locations: [&[], &[]],
};

mod decode;
mod devices;
mod events;
mod kernel;
mod state;
#[cfg(test)]
mod tests;

pub use decode::{
    ShutdownReason, decode_dynamic, decode_kp41, decode_nvme_critical_warning,
    decode_nvml_throttle, decode_shutdown_reason, decode_whea_124_p1,
};

pub fn definitions(english: bool) -> impl Iterator<Item = CodeDefinition> {
    [
        kernel::STOP,
        kernel::STATUS,
        kernel::LIVE,
        devices::PROBLEMS,
        events::LOG,
        devices::VAN,
        devices::VAN_RESTRICTION,
        devices::VAN_COMPATIBILITY,
        state::FLAGS,
        state::NVML_FLAGS,
        state::NVME,
        state::NVML,
        state::BOOT,
        state::POWER,
        state::WHEA,
        state::PLANNED,
        state::MAJOR,
        state::MINOR,
    ]
    .into_iter()
    .flatten()
    .map(move |r| r.localize(english))
}

fn compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}
fn provider(s: &str) -> &str {
    match s.strip_prefix("microsoftwindows").unwrap_or(s) {
        "kernelpower" => "kp",
        "whealogger" => "whea",
        "servicecontrolmanager" => "scm",
        "driverframeworksusermode" => "umdf",
        "applicationerror" => "apperror",
        "applicationhang" => "apphang",
        "livekernelevent" => "lke",
        "nvml" | "throttlereasons" | "nvmlclockseventreasons" | "nvmlthrottlereasons" => {
            "nvmlthrottlereasons"
        }
        "nvme" | "criticalwarning" | "nvmecriticalwarning" => "nvmecriticalwarning",
        "reasoncode" | "shutdownreason" => "user321074",
        "boottype" => "kernelboot27",
        v => v,
    }
}
fn split_number(k: &str) -> (&str, &str) {
    if let Some(id) = k.strip_prefix("user32") {
        return ("user32", id);
    }
    let head = k.trim_end_matches(|c: char| c.is_ascii_digit());
    (head, &k[head.len()..])
}
fn parse_hex(text: &str) -> Option<u32> {
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u32::from_str_radix(digits, 16).ok()
}
fn numbered(list: &[Entry], n: u32, english: bool) -> Option<CodeDefinition> {
    list.iter()
        .find(|d| split_number(d.code).1.parse::<u32>() == Ok(n))
        .map(|r| r.localize(english))
}

pub fn lookup(query: &str) -> Vec<CodeDefinition> {
    lookup_localized(query, false)
}

/// A plain stop or live-dump number uses debugger hex notation. Device problem
/// numbers and event IDs are decimal. Provider-qualified IDs never cross-match.
pub fn lookup_localized(query: &str, english: bool) -> Vec<CodeDefinition> {
    if query.len() > 256 {
        return Vec::new();
    }
    let query = query.trim();
    if let Some(d) = definitions(english).find(|r| r.code.eq_ignore_ascii_case(query)) {
        return vec![d];
    }
    if query == "-81" {
        return lookup_localized("VAN -81", english);
    }
    let k = compact(query);
    if k.is_empty() {
        return Vec::new();
    }
    let (head, tail) = split_number(&k);
    let alone = head.is_empty();
    let mut matches = Vec::new();
    if let Some(n) = parse_hex(&k) {
        for list in [kernel::STOP, kernel::STATUS, kernel::LIVE] {
            if let Some(d) = list
                .iter()
                .find(|r| parse_hex(r.code.trim_start_matches("LKE ")) == Some(n))
            {
                matches.push(d.localize(english));
            }
        }
    }
    if alone && let Ok(n) = k.parse::<u32>() {
        // Kernel-PnP writes unsigned decimal NTSTATUS values to EventData.
        // Accept the unmodified decimal value without guessing about symbols.
        if query == k
            && n >= 0x8000_0000
            && let Some(d) = kernel::STATUS.iter().find(|d| parse_hex(d.code) == Some(n))
        {
            return vec![d.localize(english)];
        }
        // Prefer Device Manager for bare decimals, a debugger code for
        // zero-padded numbers. Keep both on genuine ambiguity.
        if let Some(d) = numbered(devices::PROBLEMS, n, english) {
            if k.starts_with('0') {
                matches.push(d);
            } else {
                matches.insert(0, d);
            }
        }
        if matches.is_empty() {
            matches.extend(
                events::LOG
                    .iter()
                    .filter(|r| split_number(r.code).1.parse::<u32>() == Ok(n))
                    .map(|r| r.localize(english)),
            );
        }
    }
    if !matches.is_empty() {
        return matches;
    }
    if let Some(raw) = k
        .strip_prefix("lke")
        .or_else(|| k.strip_prefix("livekernelevent"))
        && let Some(n) = parse_hex(raw)
    {
        return kernel::LIVE
            .iter()
            .filter(|d| parse_hex(d.code.trim_start_matches("LKE ")) == Some(n))
            .map(|d| d.localize(english))
            .collect();
    }
    if let Some(raw) = k
        .strip_prefix("bugcheck")
        .or_else(|| k.strip_prefix("bsod"))
        && let Some(n) = parse_hex(raw)
    {
        return kernel::STOP
            .iter()
            .filter(|d| parse_hex(d.code) == Some(n))
            .map(|d| d.localize(english))
            .collect();
    }
    if let Some(raw) = k.strip_prefix("cmprob0x").and_then(parse_hex) {
        return numbered(devices::PROBLEMS, raw, english)
            .into_iter()
            .collect();
    }
    if let Some(raw) = k.strip_prefix("boottype").and_then(parse_hex) {
        return vec![state::BOOT[(raw.min(3)) as usize].localize(english)];
    }
    if let Ok(id) = tail.parse::<u32>() {
        if head == "cmprob" {
            return numbered(devices::PROBLEMS, id, english)
                .into_iter()
                .collect();
        }
        if head == "van" {
            return numbered(devices::VAN, id, english).into_iter().collect();
        }
        // Restriction numbers belong to a separate namespace, e.g. VAN 5
        // must never resolve to VAN: RESTRICTION: 5.
        if head == "vanrestriction" {
            return numbered(devices::VAN_RESTRICTION, id, english)
                .into_iter()
                .collect();
        }
        for row in events::LOG {
            let (p, n) = split_number(row.code);
            if n.parse::<u32>() == Ok(id) && provider(&compact(p)) == provider(head) {
                return vec![row.localize(english)];
            }
        }
    }
    let needle = provider(&k);
    if needle.is_empty() {
        return matches;
    }
    for r in definitions(english) {
        if compact(r.code) == needle || compact(r.symbol) == needle {
            return vec![r];
        }
    }
    // Symbol and vendor search only. An unknown numeric ID is never expanded
    // as a substring of unrelated numbers.
    if k.len() >= 3 && !k.chars().any(|c| c.is_ascii_digit()) {
        matches
            .extend(definitions(english).filter(|r| {
                compact(r.code).contains(needle) || compact(r.symbol).contains(needle)
            }));
    }
    matches
}
