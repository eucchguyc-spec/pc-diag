use super::{Changes, HardwareChange, key, pair};
use crate::{
    BenchProfileKind, CrossCorrelationSummary, DriveBenchmarkReport, DriveStorageReport,
    SessionReport,
};
use serde_json::{Value, json};

macro_rules! fields {
    ($diff:ident,$id:expr,$a:expr,$b:expr,$($field:ident),+ $(,)?) => {
        $($diff.compare($id,stringify!($field), &$a.$field, &$b.$field);)+
    }
}

// Keep 128-bit NVMe counters lossless, including counts beyond the range
// representable by a standard serde_json::Value number.
fn counter(n: u128) -> Value {
    u64::try_from(n).map_or_else(|_| Value::String(n.to_string()), Value::from)
}

fn smart(d: &mut Changes, id: &str, a: &DriveStorageReport, b: &DriveStorageReport) {
    if let (Some(x), Some(y)) = (&a.nvme_smart, &b.nvme_smart) {
        fields!(
            d,
            id,
            x,
            y,
            critical_warning,
            temperature_c,
            available_spare_pct,
            available_spare_threshold_pct,
            percentage_used,
            host_writes_tb,
            power_on_hours,
            unsafe_shutdowns,
            media_errors,
            error_info_log_entries
        );
        d.compare(
            id,
            "data_units_read",
            counter(x.data_units_read),
            counter(y.data_units_read),
        );
        d.compare(
            id,
            "data_units_written",
            counter(x.data_units_written),
            counter(y.data_units_written),
        );
    } else {
        d.compare(
            id,
            "nvme_smart_available",
            a.nvme_smart.is_some(),
            b.nvme_smart.is_some(),
        );
    }
    if let (Some(x), Some(y)) = (&a.ata_smart, &b.ata_smart) {
        fields!(
            d,
            id,
            x,
            y,
            source,
            threshold_source,
            reallocated_sectors,
            pending_sectors,
            uncorrectable_sectors,
            udma_crc_errors,
            spin_retry_count,
            temperature_c,
            power_on_hours,
            wear_level_used_pct,
            total_host_writes_tb,
            thresholds,
            normalized,
            worst,
            raw_attributes
        );
    } else {
        d.compare(
            id,
            "ata_smart_available",
            a.ata_smart.is_some(),
            b.ata_smart.is_some(),
        );
    }
}

// Compare only measurements present on both sides. Selecting just one row or
// using read-only mode must never turn missing measurements into zeroes.
fn benchmark(d: &mut Changes, id: &str, a: &DriveBenchmarkReport, b: &DriveBenchmarkReport) {
    d.compare(id, "benchmark.config", &a.config, &b.config);
    // Bound the work on imported JSON even if a report contains duplicate rows.
    for kind in crate::BenchPreset::DefaultCdm8
        .profiles()
        .iter()
        .copied()
        .chain([BenchProfileKind::Seq1MQ1T1])
    {
        let (Some(old), Some(new)) = (
            a.profiles.iter().find(|p| p.profile == kind),
            b.profiles.iter().find(|p| p.profile == kind),
        ) else {
            continue;
        };
        let profile = format!("benchmark.{}", kind.label());
        d.compare(
            id,
            &format!("{profile}.actual_threads"),
            old.actual_threads,
            new.actual_threads,
        );
        for (op, left, right) in [
            ("read", &old.read, &new.read),
            ("write", &old.write, &new.write),
        ] {
            let (Some(x), Some(y)) = (left, right) else {
                continue;
            };
            let field = format!("{profile}.{op}");
            d.compare(
                id,
                &format!("{field}.mb_per_sec"),
                x.mb_per_sec,
                y.mb_per_sec,
            );
            if kind == BenchProfileKind::Rnd4KQ1T1 {
                d.compare(
                    id,
                    &format!("{field}.latency_avg_us"),
                    x.latency_avg_us,
                    y.latency_avg_us,
                );
                d.compare(
                    id,
                    &format!("{field}.latency_p99_us"),
                    x.latency_p99_us,
                    y.latency_p99_us,
                );
            }
        }
    }
}

pub(crate) fn storage(
    old: &[DriveStorageReport],
    new: &[DriveStorageReport],
) -> Vec<HardwareChange> {
    let mut d = Changes::default();
    // Never compare two different serials as one device just because they
    // occupied the same PhysicalDrive number in different boots.
    for (i, j) in pair(
        old,
        new,
        &[
            |x| {
                if x.serial.trim().is_empty() {
                    String::new()
                } else {
                    format!("{}|{}", key(&x.model), key(&x.serial))
                }
            },
            |x| format!("{}|{}|{}", key(&x.model), key(&x.serial), x.device_index),
        ],
    ) {
        let a = i.map(|i| &old[i]);
        let b = j.map(|j| &new[j]);
        let Some(dev) = b.or(a) else { continue };
        let id = format!("PhysicalDrive{} {}", dev.device_index, dev.model);
        if let (Some(a), Some(b)) = (a, b) {
            fields!(
                d,
                &id,
                a,
                b,
                device_index,
                firmware,
                controller_vendor_id,
                controller_device_id,
                media_kind,
                capacity_bytes,
                sector_size,
                pcie_link,
                ssd_health,
                smart_health_score,
                smart_score_available,
                scan_health_penalty,
                event_stability_penalty,
                event_penalty_capped,
                score_breakdown,
                health_grade_note,
                hdd_health,
                self_test,
                nvme_error_log,
                linked_event_counts,
                scan,
                warnings
            );
            d.tags(&id, &a.tags, &b.tags);
            smart(&mut d, &id, a, b);
            if let (Some(x), Some(y)) = (&a.last_benchmark, &b.last_benchmark) {
                benchmark(&mut d, &id, x, y);
            }
        } else {
            let identity = |x: &DriveStorageReport| json!({"model":x.model,"serial":x.serial,"device_index":x.device_index});
            d.compare(&id, "drive", a.map(identity), b.map(identity));
        }
    }
    d.0
}

pub(crate) fn session(a: &SessionReport, b: &SessionReport) -> Vec<HardwareChange> {
    let mut d = Changes::default();
    fields!(
        d,
        "session",
        a,
        b,
        etw_present_active,
        etw_dpc_active,
        cancelled,
        degraded_reasons,
        config
    );
    let (x, y) = (&a.summary, &b.summary);
    fields!(
        d,
        "summary",
        x,
        y,
        sample_count,
        frame_count,
        fps_avg,
        fps_1_percent_low,
        max_frame_time_ms,
        spike_count,
        tag_counts,
        silent_tdr_events,
        session_storage_events
    );
    let tags = |s: &crate::SessionSummary| {
        s.tag_counts
            .iter()
            .filter(|(_, n)| **n > 0)
            .map(|(t, _)| *t)
            .collect::<Vec<_>>()
    };
    d.tags("summary", &tags(x), &tags(y));
    d.0
}

pub(crate) fn correlations(
    a: &CrossCorrelationSummary,
    b: &CrossCorrelationSummary,
) -> Vec<HardwareChange> {
    let mut d = Changes::default();
    fields!(d, "correlations", a, b, drives, gpus);
    d.0
}

/// New incidents retain their full evidence in new_incidents. Compare the
/// state of shared IDs without treating XML inclusion as a state change.
pub(crate) fn events(a: &crate::EventsReport, b: &crate::EventsReport) -> Vec<HardwareChange> {
    let mut d = Changes::default();
    let by_id: std::collections::BTreeMap<_, _> =
        b.incidents.iter().map(|i| (i.id.as_str(), i)).collect();
    for old in &a.incidents {
        if let Some(current) = by_id.get(old.id.as_str()) {
            fields!(
                d,
                &old.id,
                old,
                current,
                category,
                severity,
                primary_code,
                bugcheck_name,
                device_or_file
            );
            d.tags(&old.id, &old.tags, &current.tags);
        } else {
            d.compare(&old.id, "incident", Some(old.category), None);
        }
    }
    d.compare(
        "events",
        "permission_warnings",
        &a.summary.permission_warnings,
        &b.summary.permission_warnings,
    );
    d.compare(
        "events",
        "collection_errors",
        &a.collection_errors,
        &b.collection_errors,
    );
    d.0
}
