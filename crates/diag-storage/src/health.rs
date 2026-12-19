//! P3L-Strict for solid-state devices and independent HDD scoring.

use std::collections::BTreeMap;

use diag_model::{
    AtaSmartData, DiagnosticTag, DriveMediaKind, DriveStorageReport, HddHealthResult, HealthGrade,
    P3LHealthResult, ScanStatus, SurfaceScanSummary,
};

use crate::grading::P3LScanStats;

/// Inputs to the P3L-Strict SSD formula. Wear and spare are percentages.
/// Missing SMART values are left unmeasured, including manufacturer-rated TBW.
#[derive(Debug, Clone, Default)]
pub struct P3LHealthInput {
    pub w_used: Option<f64>,
    pub uncorrectable: f64,
    pub pending: f64,
    pub reallocated: f64,
    pub spare_percent: Option<f64>,
    pub temperature_c: Option<f64>,
    pub rated_tbw: Option<f64>,
    pub host_writes_tb: Option<f64>,
    pub nand_writes_tb: Option<f64>,
    pub power_on_hours: Option<f64>,
    pub scan: Option<P3LScanStats>,
}

pub struct P3LStrictHealth;

impl P3LStrictHealth {
    /// The order and constants here mirror P3LStrictHealth.cs. Round the
    /// final weighted value once, with midpoint ties away from zero.
    pub fn evaluate(input: &P3LHealthInput) -> P3LHealthResult {
        let w_used = adjusted_wear(input);
        let wear_score = wear_score(w_used);
        let scan = input.scan.as_ref().filter(|s| s.has_scan);
        let scan_score = scan.map_or(65.0, scan_score);
        let mut u = input.uncorrectable;
        if scan.is_some_and(|stats| stats.read_failures > 0) {
            u += 1.0;
        }
        let (integrity, multiplier) = integrity(input, u);
        let raw = 0.40 * wear_score + 0.40 * integrity + 0.20 * scan_score;
        let health = (raw * multiplier).round().clamp(0.0, 100.0) as u8;
        let grade = match health {
            93.. => HealthGrade::Excellent,
            82.. => HealthGrade::Good,
            65.. => HealthGrade::Caution,
            40.. => HealthGrade::Warning,
            _ => HealthGrade::Danger,
        };
        let mut result = P3LHealthResult {
            wear_score,
            integrity,
            scan_score,
            multiplier,
            health,
            grade,
            scan_not_probed: scan.is_none(),
            remaining_life_suppressed: false,
            firmware_untrusted: false,
            remaining_days: None,
        };
        fill_remaining_life(input, w_used, u, &mut result);
        result
    }
}

fn adjusted_wear(input: &P3LHealthInput) -> Option<f64> {
    let mut w = input.w_used.filter(|w| !w.is_nan())?.clamp(0.0, 120.0);
    if let (Some(rated), Some(written)) = (input.rated_tbw, input.host_writes_tb)
        && rated > 0.0
    {
        let tbw = (written / rated * 100.0).clamp(0.0, 120.0);
        w = w.max((0.6 * w + 0.4 * tbw).max(tbw));
    }
    if w < 15.0 && input.power_on_hours.is_some_and(|hours| hours > 20_000.0) {
        w = w.max(12.0);
    }
    Some(w)
}

fn wear_score(used: Option<f64>) -> f64 {
    let Some(w) = used else { return 100.0 };
    let adjusted = if w <= 25.0 {
        w
    } else if w <= 55.0 {
        25.0 + 1.35 * (w - 25.0)
    } else {
        25.0 + 1.35 * 30.0 + 2.1 * (w - 55.0)
    };
    (100.0 - adjusted).clamp(0.0, 100.0)
}

fn integrity(input: &P3LHealthInput, u: f64) -> (f64, f64) {
    let (p, r) = (input.pending, input.reallocated);
    let mut score = 100.0;
    if u >= 1.0 {
        score -= (55.0 + 12.0 * u).min(90.0);
    }
    if p >= 1.0 {
        score -= (25.0 + 6.0 * p).min(55.0);
    }
    if r >= 1.0 {
        let log2 = (1.0 + r).ln() / 2.0_f64.ln();
        score -= (18.0 + 10.0 * log2).min(50.0);
    }
    if let Some(spare) = input.spare_percent {
        let spare = spare.clamp(0.0, 100.0);
        score -= (100.0 - spare) * 0.8;
        if spare < 20.0 {
            score -= 30.0;
        }
        if spare < 10.0 {
            score -= 20.0;
        }
    }
    if let (Some(nand), Some(host)) = (input.nand_writes_tb, input.host_writes_tb)
        && host > 0.0
    {
        let waf = nand / host;
        if waf > 2.5 {
            score -= (6.0 * (waf - 2.5)).min(20.0);
        }
    }
    if let Some(temp) = input.temperature_c {
        score -= ((temp - 65.0).max(0.0) * 1.6).min(20.0);
    }
    let multiplier = if u >= 1.0 {
        0.28
    } else if p >= 1.0 {
        0.50
    } else if r >= 1.0 {
        0.62
    } else if input.spare_percent.is_some_and(|s| s < 50.0) {
        0.78
    } else {
        1.00
    };
    (score.clamp(0.0, 100.0), multiplier)
}

fn scan_score(stats: &P3LScanStats) -> f64 {
    let mut score = if stats.read_failures > 0 { 25.0 } else { 100.0 };
    score -= (600.0 * stats.slow_ratio).min(50.0);
    let (seq, rnd) = if stats.is_nvme {
        (5.0, 0.8)
    } else {
        (12.0, 2.5)
    };
    if let Some(p95) = stats.p95_seq_1mb_ms {
        score -= (5.0 * (p95 - seq).max(0.0)).min(30.0);
    }
    if let Some(p95) = stats.p95_rnd_4k_ms {
        score -= (12.0 * (p95 - rnd).max(0.0)).min(25.0);
    }
    if let Some(cv) = stats.coefficient_of_variation {
        score -= (45.0 * cv).min(20.0);
    }
    score.clamp(0.0, 100.0)
}

fn fill_remaining_life(
    input: &P3LHealthInput,
    w_used: Option<f64>,
    u: f64,
    result: &mut P3LHealthResult,
) {
    result.remaining_life_suppressed = u >= 1.0
        || input.pending >= 1.0
        || input.reallocated >= 1.0
        || w_used.is_some_and(|w| w >= 70.0)
        || input.spare_percent.is_some_and(|s| s < 20.0)
        || input.scan.as_ref().is_some_and(|s| s.read_failures > 0);
    if result.remaining_life_suppressed {
        return;
    }
    let Some(days_on) = input.power_on_hours.map(|h| h / 24.0).filter(|d| *d >= 1.0) else {
        return;
    };
    let tbw_days = input
        .rated_tbw
        .zip(input.host_writes_tb)
        .and_then(|(rated, written)| {
            let daily = written / days_on;
            let remaining = rated - written;
            (daily > 1e-6 && remaining > 0.0).then(|| remaining / daily)
        });
    let wear_days = w_used.and_then(|w| {
        let rate = w / days_on;
        ((1.0..90.0).contains(&w) && rate > 0.0).then(|| (90.0 - w) / rate)
    });
    let estimate = match (tbw_days, wear_days) {
        (Some(a), Some(b)) => {
            let lo = a.min(b);
            result.firmware_untrusted = lo > 0.0 && a.max(b) / lo > 2.0;
            lo
        }
        (Some(days), None) | (None, Some(days)) => days,
        _ => return,
    };
    let days = 0.7 * estimate;
    if days > 0.0 && days.is_finite() {
        result.remaining_days = Some(days.min(20.0 * 365.25));
    }
}

impl P3LScanStats {
    /// Only a completed sample set represents the selected area. Confirmed
    /// failures still count when verification was interrupted.
    pub fn from_summary(scan: &SurfaceScanSummary, is_nvme: bool) -> Self {
        let read_failures = confirmed_failures(scan);
        let mut stats = Self {
            has_scan: read_failures > 0,
            is_nvme,
            read_failures,
            ..Default::default()
        };
        // Allocated-only scans may have no contiguous 1 MiB measurements.
        if scan.status == ScanStatus::Complete && scan.p95_ms.is_some() {
            stats.has_scan = true;
            stats.p50_seq_1mb_ms = scan.p50_ms;
            stats.p95_seq_1mb_ms = scan.p95_ms;
            stats.coefficient_of_variation = scan.cv;
            stats.slow_ratio = scan.slow_ratio;
        }
        stats
    }
}

fn confirmed_failures(scan: &SurfaceScanSummary) -> u32 {
    scan.read_failures.max(scan.damaged_cells)
}

fn ssd_input(report: &DriveStorageReport) -> P3LHealthInput {
    let nvme = report.media_kind == DriveMediaKind::Nvme;
    let mut input = P3LHealthInput {
        scan: report
            .scan
            .as_ref()
            .map(|s| P3LScanStats::from_summary(s, nvme)),
        ..Default::default()
    };
    if nvme {
        if let Some(n) = &report.nvme_smart {
            input.w_used = n.percentage_used.map(f64::from);
            input.uncorrectable = n.media_errors as f64;
            input.spare_percent = n.available_spare_pct.map(f64::from);
            input.temperature_c = n.temperature_c.map(f64::from);
            input.host_writes_tb = n.host_writes_tb;
            input.power_on_hours = n.power_on_hours.map(|h| h as f64);
        }
    } else if let Some(ata) = &report.ata_smart {
        input.w_used = ata.wear_level_used_pct.map(f64::from);
        input.uncorrectable = ata.uncorrectable_sectors.unwrap_or(0) as f64;
        input.pending = ata.pending_sectors.unwrap_or(0) as f64;
        input.reallocated = ata.reallocated_sectors.unwrap_or(0) as f64;
        input.temperature_c = ata.temperature_c.map(f64::from);
        input.host_writes_tb = ata.total_host_writes_tb;
        input.power_on_hours = ata.power_on_hours.map(|h| h as f64);
    }
    input
}

// HDD policy in points. The first observed count sets the minimum penalty,
// each doubling adds five points up to the explicit cap. CRC affects only
// InterfaceLink, never the platter score.
fn hdd_health(smart: Option<&AtaSmartData>, damaged: u32) -> HddHealthResult {
    let mut deductions = BTreeMap::new();
    let mut count_penalty = |key: &str, value: Option<u64>, first: u8, cap: u8| {
        if let Some(n) = value.filter(|&n| n > 0) {
            let points = u32::from(first) + 5 * n.ilog2();
            deductions.insert(key.to_owned(), points.min(u32::from(cap)) as u8);
        }
    };
    count_penalty("05", smart.and_then(|a| a.reallocated_sectors), 10, 40);
    count_penalty("C5", smart.and_then(|a| a.pending_sectors), 30, 60);
    count_penalty("C6", smart.and_then(|a| a.uncorrectable_sectors), 55, 90);
    count_penalty("0A", smart.and_then(|a| a.spin_retry_count), 10, 40);
    count_penalty("damaged_cells", Some(u64::from(damaged)), 60, 100);
    if let Some(t) = smart.and_then(|a| a.temperature_c).filter(|&t| t > 55) {
        deductions.insert("temperature_c".into(), ((t - 55).min(10) * 2) as u8);
    }
    let health = deductions
        .values()
        .fold(100u8, |score, cost| score.saturating_sub(*cost));
    let grade = match health {
        95.. => HealthGrade::Good,
        75.. => HealthGrade::Caution,
        50.. => HealthGrade::Warning,
        _ => HealthGrade::Danger,
    };
    HddHealthResult {
        health,
        grade,
        deductions,
    }
}

// P3L assigns full wear points to unmeasured wear. Keep its calculation
// unchanged and gate publication of a positive grade at the report layer.
fn complete_smart(report: &DriveStorageReport) -> bool {
    use DriveMediaKind::*;
    match report.media_kind {
        Nvme => report.nvme_smart.as_ref().is_some_and(|n| {
            n.percentage_used.is_some()
                && n.available_spare_pct.is_some()
                && n.available_spare_threshold_pct.is_some()
                && n.temperature_c.is_some()
        }),
        Hdd | SataSsd => report.ata_smart.as_ref().is_some_and(|a| {
            a.reallocated_sectors.is_some()
                && a.pending_sectors.is_some()
                && a.uncorrectable_sectors.is_some()
                && a.temperature_c.is_some()
                && if report.media_kind == Hdd {
                    a.spin_retry_count.is_some()
                } else {
                    a.wear_level_used_pct.is_some()
                }
        }),
        Unknown => false,
    }
}

/// Derive the mutually exclusive media scores and the two independent
/// diagnostic tags. Repeated evaluations preserve unrelated event tags.
pub fn evaluate(report: &mut DriveStorageReport) {
    use DiagnosticTag::{InterfaceLink, MediaHealth};
    use DriveMediaKind::*;

    const INCOMPLETE: &str = "Health:IncompleteSmart";
    const CRITICAL: &str = "Health:NvmeCriticalWarning";
    const LOW_SPARE: &str = "Health:SpareBelowThreshold";
    let damaged = report.scan.as_ref().map_or(0, confirmed_failures);
    let ata = report.ata_smart.as_ref();
    let nvme = report.nvme_smart.as_ref();
    let critical = nvme.is_some_and(|n| n.critical_warning != 0);
    let low_spare = nvme.is_some_and(|n| {
        n.available_spare_pct
            .zip(n.available_spare_threshold_pct)
            .is_some_and(|(spare, threshold)| spare < threshold)
    });
    let link = ata.is_some_and(|a| a.udma_crc_errors.unwrap_or(0) > 0)
        || report.pcie_link.as_ref().is_some_and(|p| p.is_downgraded)
        || report
            .linked_event_counts
            .as_ref()
            .is_some_and(|e| e.whea_17 > 0);
    let media = damaged > 0
        || ata.is_some_and(|a| {
            [
                a.reallocated_sectors,
                a.pending_sectors,
                a.uncorrectable_sectors,
            ]
            .into_iter()
            .flatten()
            .any(|n| n > 0)
        })
        || critical
        || low_spare
        || nvme.is_some_and(|n| n.media_errors > 0);
    report
        .tags
        .retain(|tag| !matches!(tag, InterfaceLink | MediaHealth));
    if link {
        report.tags.push(InterfaceLink);
    }
    if media {
        report.tags.push(MediaHealth);
    }

    report.ssd_health = None;
    report.hdd_health = None;
    report
        .warnings
        .retain(|warning| !matches!(warning.as_str(), INCOMPLETE | CRITICAL | LOW_SPARE));
    if report.media_kind == Unknown {
        return;
    }
    let complete = complete_smart(report);
    if !complete {
        report.warnings.push(INCOMPLETE.into());
    }
    if critical {
        report.warnings.push(CRITICAL.into());
    }
    if low_spare {
        report.warnings.push(LOW_SPARE.into());
    }
    // The controller warning bits and the vendor's spare threshold aren't
    // inputs to P3L. Do not present a reassuring grade or project lifetime
    // in spite of them, even when a full scan has perfect timings.
    let reliable = complete && !media;
    let publish = |grade| reliable || !matches!(grade, HealthGrade::Excellent | HealthGrade::Good);
    match report.media_kind {
        Hdd if ata.is_some() || damaged > 0 => {
            let result = hdd_health(ata, damaged);
            report.hdd_health = publish(result.grade).then_some(result);
        }
        SataSsd | Nvme
            if damaged > 0
                || (report.media_kind == Nvme && nvme.is_some())
                || (report.media_kind == SataSsd && ata.is_some()) =>
        {
            let mut result = P3LStrictHealth::evaluate(&ssd_input(report));
            if !reliable {
                result.remaining_days = None;
                result.remaining_life_suppressed = true;
            }
            report.ssd_health = publish(result.grade).then_some(result);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
