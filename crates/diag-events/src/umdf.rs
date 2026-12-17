//! Conservative match for the Windows startup sequence in Microsoft KB 974720.
//! 10118 has no device ID. Time alone, or a healthy device today, cannot
//! associate the reflector warning with a particular 219.
use chrono::TimeDelta;
use diag_model::{RawEventRecord, UmdfBootEvidence};
use std::collections::BTreeMap;

pub(crate) const GENERAL: &str = "Microsoft-Windows-Kernel-General";
pub(crate) const FRAMEWORK: &str = "Microsoft-Windows-DriverFrameworks-UserMode";
pub(crate) const PID: &str = "System.Execution.ProcessID";
pub(crate) const TID: &str = "System.Execution.ThreadID";
const PNP: &str = "Microsoft-Windows-Kernel-PnP";
// Local precision-first limits, not Windows guarantees.
const BOOT_WINDOW: TimeDelta = TimeDelta::seconds(60);
const RETRY_WINDOW: TimeDelta = TimeDelta::seconds(1);

fn execution(r: &RawEventRecord) -> Option<(u32, u32)> {
    let numeric = |key: &str| r.fields.get(key)?.parse::<u32>().ok().filter(|v| *v != 0);
    Some((numeric(PID)?, numeric(TID)?))
}

pub(crate) fn failed_entry(r: &RawEventRecord) -> bool {
    ["Status", "ProblemStatus", "NTStatus"]
        .iter()
        .find_map(|k| r.fields.get(*k))
        .and_then(|v| {
            let v = v.trim();
            if let Some(s) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
                u32::from_str_radix(s, 16).ok()
            } else {
                v.parse::<u32>()
                    .ok()
                    .or_else(|| v.parse::<i32>().ok().map(|n| n as u32))
            }
        })
        == Some(0xC0000365)
}

/// Keyed by input index. Record numbers may be reused after log clearing,
/// and a different channel can legitimately have the same record number.
pub(crate) fn identify(rows: &[RawEventRecord]) -> BTreeMap<usize, UmdfBootEvidence> {
    let mut relevant: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            matches!(r.event_id, 12 | 13 | 10118 | 219)
                && r.channel
                    .as_deref()
                    .is_some_and(|c| c.eq_ignore_ascii_case("System"))
        })
        .collect();
    relevant.sort_by_key(|(_, r)| (r.timestamp_utc, r.event_record_id));
    let mut out = BTreeMap::new();
    let mut boot = None;
    let mut pending = BTreeMap::new();
    for (idx, r) in relevant {
        let record = r.event_record_id.filter(|id| *id != 0);
        let at = r.timestamp_utc;
        if matches!(r.event_id, 12 | 13) && r.provider.eq_ignore_ascii_case(GENERAL) {
            pending.clear();
            boot = if r.event_id == 12 {
                record.map(|id| (at, id))
            } else {
                None
            };
            continue;
        }
        let Some((start, boot_record_id)) = boot else {
            continue;
        };
        if at - start > BOOT_WINDOW {
            boot = None;
            pending.clear();
            continue;
        }
        let Some(key) = execution(r) else { continue };
        if r.event_id == 10118 && r.provider.eq_ignore_ascii_case(FRAMEWORK) {
            pending.remove(&key);
            if r.level == 4
                && let Some(id) = record
            {
                pending.insert(key, (at, id));
            }
            continue;
        }
        if r.event_id != 219
            || !(r.provider.eq_ignore_ascii_case(PNP)
                || r.provider.eq_ignore_ascii_case("Kernel-PnP"))
        {
            continue;
        }
        // Consume the hint once, even if the warning has an incompatible
        // status. A later unrelated device cannot inherit that same hint.
        let Some((retry, retry_record_id)) = pending.remove(&key) else {
            continue;
        };
        let Some(warn_id) = record else { continue };
        if r.level != 3
            || at - retry > RETRY_WINDOW
            || [boot_record_id, retry_record_id].contains(&warn_id)
            || boot_record_id == retry_record_id
            || !failed_entry(r)
            || crate::pnp::instance(&r.fields).is_none()
            || !crate::pnp::driver(&r.fields).is_some_and(|d| {
                d.eq_ignore_ascii_case(r"\Driver\WUDFRd") || d.eq_ignore_ascii_case("WUDFRd")
            })
        {
            continue;
        }
        out.insert(
            idx,
            UmdfBootEvidence {
                boot_record_id,
                retry_record_id,
                after_boot_ms: (at - start).num_milliseconds() as u32,
                after_retry_us: (at - retry).num_microseconds().unwrap_or_default() as u32,
                process_id: key.0,
                thread_id: key.1,
                current_status: None,
            },
        );
    }
    out
}

pub(crate) fn explanation(m: &UmdfBootEvidence) -> String {
    format!(
        "Likely UMDF startup timing · OS start #{} +{} ms · 10118 #{} +{} µs (SCM not ready) · PID {}/TID {} · retry outcome unverified",
        m.boot_record_id,
        m.after_boot_ms,
        m.retry_record_id,
        m.after_retry_us,
        m.process_id,
        m.thread_id
    )
}
