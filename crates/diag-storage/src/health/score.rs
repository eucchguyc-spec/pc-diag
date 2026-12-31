//! Derive a reproducible SSD score from independent evidence. The P3L
//! diagnostics (including lifetime suppression) remain available on the drive.
use super::{P3LHealthInput, P3LStrictHealth, integrity, ssd_grade, ssd_input};
use diag_model::{
    DiagnosticTag, DriveMediaKind, DriveStorageReport, HealthGrade, HealthScoreDeduction,
};

const EVENT_LIMIT: u8 = 35;

pub(super) fn clear(d: &mut DriveStorageReport) {
    d.smart_health_score = 0;
    d.smart_score_available = false;
    d.scan_health_penalty = 0;
    d.event_stability_penalty = 0;
    d.event_penalty_capped = false;
    d.score_breakdown.clear();
    d.health_grade_note.clear();
}

fn entry(category: &str, reason: String, points: u8) -> HealthScoreDeduction {
    HealthScoreDeduction {
        category: category.into(),
        reason,
        delta: -i16::from(points),
    }
}

// Apply P3L's wear and integrity weights and multiplier with no latency or
// failed-read evidence. The scan's 20 points are left intact until measured.
fn smart_baseline(
    d: &DriveStorageReport,
    input: &P3LHealthInput,
    wear: f64,
) -> (u8, Vec<HealthScoreDeduction>) {
    let mut rows = vec![entry("SMART", "SMART 基準起點 100".into(), 0)];
    let mut score = 100u8;
    let mut step = |next: u8, reason: String| {
        rows.push(entry("SMART", reason, score.saturating_sub(next)));
        score = next;
    };
    let weighted = |integrity: f64, factor: f64| {
        ((0.4 * wear + 0.4 * integrity + 20.) * factor)
            .round()
            .clamp(0., 100.) as u8
    };
    if let Some(used) = input.w_used.filter(|_| wear < 100.) {
        let reason = if used < 12. && input.power_on_hours.is_some_and(|h| h > 20_000.) {
            format!("Percentage Used {used:.0}% · POH > 20,000 h")
        } else {
            format!("Percentage Used {used:.0}%")
        };
        step(weighted(100., 1.), reason);
    }
    let mut measured = P3LHealthInput::default();
    let after = |measured: &P3LHealthInput| {
        let (integrity, factor) = integrity(measured, measured.uncorrectable);
        weighted(integrity, factor)
    };
    if let Some(spare) = input.spare_percent.filter(|&spare| spare < 100.) {
        measured.spare_percent = Some(spare);
        step(after(&measured), format!("Available Spare {spare:.0}%"));
    }
    if let Some(temp) = input.temperature_c.filter(|&t| t > 65.) {
        measured.temperature_c = Some(temp);
        step(after(&measured), format!("SMART {temp:.0} °C"));
    }
    if input.reallocated > 0. {
        measured.reallocated = input.reallocated;
        step(
            after(&measured),
            format!("05 Reallocated ×{:.0}", input.reallocated),
        );
    }
    if input.pending > 0. {
        measured.pending = input.pending;
        step(
            after(&measured),
            format!("C5 Pending ×{:.0}", input.pending),
        );
    }
    if input.uncorrectable > 0. {
        measured.uncorrectable = input.uncorrectable;
        let label = if d.media_kind == DriveMediaKind::Nvme {
            "Media Errors"
        } else {
            "C6 Uncorrectable"
        };
        step(
            after(&measured),
            format!("{label} ×{:.0}", input.uncorrectable),
        );
    }
    // Vendor alarms are not P3L inputs. Keep a hard ceiling in the danger
    // band even if flash wear or scan timings otherwise look good.
    let mut danger = |reason| {
        let loss = score.saturating_sub(39);
        rows.push(entry("SMART", reason, loss));
        score -= loss;
    };
    if let Some(n) = d.nvme_smart.as_ref() {
        if n.critical_warning != 0 {
            danger(format!("Critical Warning 0x{:02X}", n.critical_warning));
        }
        if let Some((spare, threshold)) = n
            .available_spare_pct
            .zip(n.available_spare_threshold_pct)
            .filter(|(s, t)| s < t)
        {
            danger(format!("Spare {spare}% < {threshold}%"));
        }
    }
    if input.w_used.is_some_and(|w| w >= 80.) {
        danger("Percentage Used ≥ 80%".into());
    }
    (score, rows)
}

// Per-event policy: the first occurrence reflects severity; every further
// occurrence adds five points. Display the applied, not the requested, losses.
fn events(d: &mut DriveStorageReport, cap: bool) {
    d.tags
        .retain(|tag| *tag != DiagnosticTag::StorageResetError);
    let Some(b) = d.linked_event_counts.as_ref() else {
        return;
    };
    let limit = if cap { EVENT_LIMIT } else { 100 };
    for (name, count, first) in [
        ("stornvme 129", b.stornvme_129, 15),
        ("disk 7", b.disk_7, 20),
        ("disk 11", b.disk_11, 10),
        ("disk 51", b.disk_51, 10),
        ("disk 153", b.disk_153, 5),
        ("KP41", b.correlated_kp41, 5),
    ] {
        if count == 0 {
            continue;
        }
        let requested = (first + (count - 1).min(20) * 5) as u8;
        let applied = requested.min(limit - d.event_stability_penalty);
        d.event_penalty_capped |= cap && applied < requested;
        d.event_stability_penalty += applied;
        d.score_breakdown
            .push(entry("Event", format!("{name} ×{count}"), applied));
    }
    if d.event_stability_penalty > 0 {
        d.tags.push(DiagnosticTag::StorageResetError);
    }
}

pub(super) fn evaluate_ssd(
    d: &mut DriveStorageReport,
    complete: bool,
    smart_alert: bool,
    damaged: u32,
) {
    let input = ssd_input(d);
    let mut p3l = P3LStrictHealth::evaluate(&input);
    let (baseline, rows) = smart_baseline(d, &input, p3l.wear_score);
    // Do not publish an optimistic score when critical attributes are missing.
    if complete || smart_alert || ssd_grade(baseline) >= HealthGrade::Caution {
        d.smart_health_score = baseline;
        d.smart_score_available = true;
        d.score_breakdown = rows;
    }
    if !p3l.scan_not_probed {
        d.scan_health_penalty = d.smart_health_score.saturating_sub(p3l.health);
    }
    events(d, complete && !smart_alert);
    let event_alert = d.event_stability_penalty != 0;
    let note = if smart_alert {
        "硬體健康異常，請先備份並核對 SMART。"
    } else if damaged > 0 {
        "表面掃描確認讀取失敗，請先備份並複驗。"
    } else if !complete {
        "SMART 資料不全，未能確認硬體健康。"
    } else if event_alert {
        "SMART 未見重大異常，但有掉盤或逾時相關事件，請檢查插槽、韌體及供電。"
    } else if d.scan_health_penalty > 0 {
        "表面掃描延遲影響綜合分數，請核對慢區。"
    } else {
        "SMART 未見重大異常。"
    };
    d.health_grade_note = note.into();
    if !d.smart_score_available && damaged == 0 {
        return;
    }
    if !complete || smart_alert || damaged > 0 {
        p3l.remaining_days = None;
        p3l.remaining_life_suppressed = true;
    }
    let physical = if d.smart_score_available {
        baseline - d.scan_health_penalty
    } else {
        // A confirmed damaged area can still be reported without SMART.
        p3l.health
    };
    p3l.health = physical.saturating_sub(d.event_stability_penalty);
    p3l.grade = ssd_grade(p3l.health);
    d.ssd_health = Some(p3l);
}
