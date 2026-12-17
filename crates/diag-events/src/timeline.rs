//! Unified chronological view. Activity records never participate in the
//! incident classifier, nor does presentation grouping change its evidence.
mod activity;
mod evidence;
mod records;
#[cfg(test)]
mod tests;

pub use activity::{ActivityLog, collect_activity};
use chrono::{DateTime, Utc};
use diag_model::{
    EventsReport, TimelineCluster, TimelineConfig, TimelineEntry, TimelineKind, TimelineLane,
    UnifiedTimelineReport,
};
pub use records::classify_shutdown_origin;
use std::collections::{BTreeMap, HashSet};

/// Both ends are inclusive. A gap of exactly gap_secs stays in its cluster.
/// Callers supply entries ordered by UTC. Indexes are zero-based.
pub fn compute_clusters(entries: &[TimelineEntry], gap_secs: u64) -> Vec<TimelineCluster> {
    let threshold = std::time::Duration::from_secs(gap_secs);
    let mut groups = Vec::<TimelineCluster>::new();
    for e in entries {
        let at = e.timestamp_utc;
        let error = usize::from(e.kind == TimelineKind::Error);
        if let Some(last) = groups.last_mut()
            && (at - last.end_utc).to_std().is_ok_and(|d| d <= threshold)
        {
            last.end_utc = at;
            last.entry_count += 1;
            last.error_count += error;
        } else {
            groups.push(TimelineCluster {
                index: groups.len(),
                start_utc: at,
                end_utc: at,
                entry_count: 1,
                error_count: error,
            });
        }
    }
    groups
}

/// Compact relative time without floating-point rounding or negative zero.
pub fn format_delta_ms(delta: i64) -> String {
    if delta == 0 {
        return "T0".into();
    }
    let sign = if delta < 0 { '-' } else { '+' };
    let ms = delta.unsigned_abs();
    if ms < 1000 {
        return format!("T{sign}{ms}ms");
    }
    let seconds = ms / 1000;
    let fraction = ms % 1000;
    if fraction == 0 {
        return format!("T{sign}{seconds}s");
    }
    let digits = format!("{fraction:03}");
    format!("T{sign}{seconds}.{}s", digits.trim_end_matches('0'))
}

/// In input order, or empty for an unknown anchor.
pub fn compute_anchor_deltas(entries: &[TimelineEntry], anchor_id: &str) -> Vec<String> {
    let Some(anchor) = entries.iter().find(|e| e.id == anchor_id) else {
        return vec![];
    };
    entries
        .iter()
        .map(|e| format_delta_ms((e.timestamp_utc - anchor.timestamp_utc).num_milliseconds()))
        .collect()
}

// Stable local IDs do not include literal paths or device instance IDs.
// The timestamp keeps recycled channel record numbers distinct. Hash UTF-8
// fields with a non-UTF-8 delimiter, independent of random map seeds.
fn identity<'a>(
    prefix: char,
    at: DateTime<Utc>,
    parts: impl IntoIterator<Item = &'a str>,
) -> String {
    let hash = at
        .timestamp()
        .to_le_bytes()
        .into_iter()
        .chain(at.timestamp_subsec_nanos().to_le_bytes())
        .chain(parts.into_iter().flat_map(|s| s.bytes().chain([0xff])))
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{prefix}{hash:016x}")
}

/// Build from previously captured evidence. No wall-clock filtering here:
/// fixtures and imported snapshots retain their original report window.
pub fn build_unified_timeline(
    days: u32,
    config: &TimelineConfig,
    activity: ActivityLog,
    events: Option<&EventsReport>,
) -> UnifiedTimelineReport {
    let mut entries = Vec::new();
    let mut warnings = activity.channel_warnings;
    if let Some(report) = events {
        evidence::append(report, &mut entries, config);
        warnings.extend(report.collection_errors.iter().cloned());
        warnings.extend(
            report
                .summary
                .permission_warnings
                .iter()
                .map(|s| format!("{s}:AccessDenied")),
        );
    }
    let mut hints = crate::umdf::identify(&activity.records);
    for (idx, event) in activity.records.into_iter().enumerate() {
        let Some(mut entry) = records::entry(event, config, None) else {
            continue;
        };
        if let Some(hint) = hints.remove(&idx) {
            entry.summary = format!("{} · {}", crate::umdf::explanation(&hint), entry.summary);
            for (key, value) in [
                ("UMDF.BootRecordID", hint.boot_record_id),
                ("UMDF.RetryRecordID", hint.retry_record_id),
                ("UMDF.AfterBootMs", u64::from(hint.after_boot_ms)),
                ("UMDF.AfterRetryUs", u64::from(hint.after_retry_us)),
            ] {
                entry.details.insert(key.into(), value.to_string());
            }
        }
        entries.push(entry);
    }
    // System 1074 is collected both as Phase 1 shutdown context and as an
    // activity event. Prefer the linked copy and preserve simultaneous IDs.
    let mut seen = HashSet::with_capacity(entries.len());
    entries.retain(|e| seen.insert(e.id.clone()));
    entries.sort_by_key(|e| e.timestamp_utc);
    collapse_retries(&mut entries);
    if config.include_usb_churn {
        pair_restarts(&mut entries);
    }
    let clusters = compute_clusters(&entries, config.cluster_gap_secs);
    let mut lane_counts = BTreeMap::<_, u32>::new();
    for entry in &entries {
        let count = lane_counts.entry(entry.lane).or_default();
        *count = count.saturating_add(1);
    }
    warnings.sort_unstable();
    warnings.dedup();
    UnifiedTimelineReport {
        lookback_days: days,
        entries,
        clusters,
        lane_counts,
        channel_warnings: warnings,
    }
}

// As in diag-platform, walk newest first. A 410 by itself means device
// start, not a disconnection. Reclassify only a paired start, without
// duplicating the native record in two lanes.
fn pair_restarts(entries: &mut [TimelineEntry]) {
    let mut starts = BTreeMap::new();
    for i in (0..entries.len()).rev() {
        let e = &entries[i];
        // A successful start on the next boot is normal. Keep both native
        // records but do not imply the earlier fault caused a reconnect.
        if matches!(
            e.source.as_str(),
            "Kernel-General 12" | "Kernel-General 13" | "Kernel-Boot 27"
        ) {
            starts.clear();
            continue;
        }
        if !matches!(
            e.source.as_str(),
            "Kernel-PnP 410" | "Kernel-PnP 411" | "Kernel-PnP 420"
        ) {
            continue;
        }
        let Some(id) = e.details.get("DeviceInstanceId").filter(|s| {
            let mut parts = s.split('\\');
            parts.by_ref().take(3).filter(|x| !x.is_empty()).count() == 3 && parts.next().is_none()
        }) else {
            continue;
        };
        let key = id.trim().to_ascii_uppercase();
        if e.source == "Kernel-PnP 410" {
            if e.kind != TimelineKind::Error {
                starts.insert(key, i);
            }
        } else if let Some(j) = starts.remove(&key) {
            let trigger = entries[i].id.clone();
            let restart = entries[j].id.clone();
            entries[j].lane = TimelineLane::UsbPnp;
            entries[j].details.insert("PreviousEventId".into(), trigger);
            entries[i].details.insert("RestartEventId".into(), restart);
        }
    }
}

/// Mark both ends of overlapping five-second windows with >10 retries
/// on one known device. Never merge hard errors or unidentified disks.
/// The original EventsReport remains available for all intermediate LBAs.
fn collapse_retries(entries: &mut Vec<TimelineEntry>) {
    let mut disks: BTreeMap<[String; 3], Vec<usize>> = BTreeMap::new();
    for (index, e) in entries.iter().enumerate() {
        if e.source != "disk 153" || e.kind != TimelineKind::Warning {
            continue;
        }
        let key = ["DeviceName", "DiskNumber", "PdoName"].map(|name| {
            e.details
                .get(name)
                .map(|s| s.trim().to_ascii_uppercase())
                .unwrap_or_default()
        });
        if key.iter().any(|s| !s.is_empty()) {
            disks.entry(key).or_default().push(index);
        }
    }
    let mut remove = vec![false; entries.len()];
    for indices in disks.values().filter(|v| v.len() > 10) {
        let mut group = None;
        for i in 0..indices.len() - 10 {
            let dense = entries[indices[i + 10]].timestamp_utc - entries[indices[i]].timestamp_utc
                <= chrono::TimeDelta::seconds(5);
            if dense {
                if let Some((_, end)) = &mut group {
                    *end = i + 10;
                } else {
                    group = Some((i, i + 10));
                }
            }
            if let Some((first, last)) = group
                && (i == indices.len() - 11 || i >= last)
            {
                let count = last - first + 1;
                for &idx in &indices[first + 1..last] {
                    remove[idx] = true;
                }
                let a = indices[first];
                let b = indices[last];
                let (start, end) = (entries[a].timestamp_utc, entries[b].timestamp_utc);
                for (idx, position) in [(a, "First"), (b, "Last")] {
                    let e = &mut entries[idx];
                    e.summary = format!("{position} / {count} | {}", e.summary);
                    e.details.insert("BurstCount".into(), count.to_string());
                    e.details.insert("BurstPosition".into(), position.into());
                    e.details.insert("BurstStartUtc".into(), start.to_rfc3339());
                    e.details.insert("BurstEndUtc".into(), end.to_rfc3339());
                }
                group = None;
            }
        }
    }
    let mut keep = remove.into_iter();
    entries.retain(|_| !keep.next().unwrap_or(false));
}
