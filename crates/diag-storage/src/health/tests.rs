use super::*;
use DiagnosticTag::*;
use HealthGrade::*;
use diag_model::{DriveEventBinding, NvmeSmartData, PcieLinkInfo};

fn complete_nvme() -> NvmeSmartData {
    NvmeSmartData {
        percentage_used: Some(5),
        available_spare_pct: Some(100),
        available_spare_threshold_pct: Some(10),
        temperature_c: Some(40),
        ..Default::default()
    }
}

fn complete_ata() -> AtaSmartData {
    AtaSmartData {
        reallocated_sectors: Some(0),
        pending_sectors: Some(0),
        uncorrectable_sectors: Some(0),
        spin_retry_count: Some(0),
        wear_level_used_pct: Some(5),
        temperature_c: Some(40),
        ..Default::default()
    }
}

#[test]
fn fragments_alone_cannot_imply_a_perfect_latency_score() {
    let mut drive = DriveStorageReport {
        media_kind: DriveMediaKind::Nvme,
        nvme_smart: Some(complete_nvme()),
        scan: Some(SurfaceScanSummary {
            mode: diag_model::ScanMode::AllocatedOnly,
            bytes_scanned: 256 * 1024,
            status: diag_model::ScanStatus::Complete,
            ..Default::default()
        }),
        ..Default::default()
    };
    evaluate(&mut drive);
    let health = drive.ssd_health.as_ref().unwrap();
    assert!(health.scan_not_probed);
    assert_eq!(health.scan_score, 65.0);
    drive.scan.as_mut().unwrap().damaged_cells = 1;
    evaluate(&mut drive);
    assert_eq!(drive.ssd_health.unwrap().multiplier, 0.28);
    assert_eq!(drive.tags, [MediaHealth]);
}

// The reference Check uses approximate integer targets. Check those as written,
// then additionally pin the exact non-truncated result of each formula.
fn acceptance(
    [w, r, p, u, spare, temp]: [f64; 6],
    [wear, integrity, scan, multiplier, health]: [f64; 5],
    grade: HealthGrade,
    exact: (f64, u8),
) {
    let result = P3LStrictHealth::evaluate(&P3LHealthInput {
        w_used: Some(w),
        reallocated: r,
        pending: p,
        uncorrectable: u,
        spare_percent: Some(spare),
        temperature_c: Some(temp),
        ..Default::default()
    });
    assert!((result.wear_score - wear).abs() <= 1.01);
    assert!((result.integrity - integrity).abs() <= 1.01);
    assert!((result.scan_score - scan).abs() <= 1.01);
    assert!((result.multiplier - multiplier).abs() <= 0.011);
    assert!((f64::from(result.health) - health).abs() <= 1.0);
    assert_eq!(result.grade, grade);
    assert_eq!((result.wear_score, result.health), exact);
    assert_eq!(
        (result.integrity, result.scan_score, result.multiplier),
        (integrity, scan, multiplier)
    );
}

#[test]
fn verify_acceptance_1() {
    acceptance(
        [5., 0., 0., 0., 100., 40.],
        [95., 100., 65., 1., 91.],
        Good,
        (95., 91),
    );
}

#[test]
fn verify_acceptance_2() {
    // 41.25 * 0.40 + 100 * 0.40 + 65 * 0.20 = 69.5, rounded away from zero.
    acceptance(
        [50., 0., 0., 0., 100., 40.],
        [41., 100., 65., 1., 69.],
        Caution,
        (41.25, 70),
    );
}

#[test]
fn verify_acceptance_3() {
    acceptance(
        [5., 1., 0., 0., 100., 40.],
        [95., 72., 65., 0.62, 49.],
        Warning,
        (95., 49),
    );
}

#[test]
fn verify_acceptance_4() {
    acceptance(
        [5., 0., 0., 1., 100., 40.],
        [95., 33., 65., 0.28, 18.],
        Danger,
        (95., 18),
    );
}

#[test]
fn verify_acceptance_5() {
    acceptance(
        [20., 0., 0., 0., 80., 40.],
        [80., 84., 65., 1., 79.],
        Caution,
        (80., 79),
    );
}

#[test]
fn remaining_life_tracks_disagreement_suppression_and_upper_limit() {
    let mut input = P3LHealthInput {
        w_used: Some(50.0),
        host_writes_tb: Some(10.0),
        rated_tbw: Some(100.0),
        power_on_hours: Some(2400.0),
        ..Default::default()
    };
    let result = P3LStrictHealth::evaluate(&input);
    assert!(result.firmware_untrusted);
    assert_eq!(result.remaining_days, Some(56.0));
    input.pending = 1.0;
    let result = P3LStrictHealth::evaluate(&input);
    assert!(result.remaining_life_suppressed);
    assert_eq!(result.multiplier, 0.50);
    assert_eq!(result.remaining_days, None);
    let result = P3LStrictHealth::evaluate(&P3LHealthInput {
        w_used: Some(10.0),
        power_on_hours: Some(2_400_000.0),
        ..Default::default()
    });
    assert_eq!(result.wear_score, 88.0);
    assert_eq!(result.remaining_days, Some(7_305.0));
}

#[test]
fn p3l_preserves_nvme_vs_sata_gates_and_verified_failures() {
    for (kind, score) in [
        (DriveMediaKind::Nvme, 85.0),
        (DriveMediaKind::SataSsd, 100.0),
    ] {
        let mut report = DriveStorageReport {
            media_kind: kind,
            nvme_smart: (kind == DriveMediaKind::Nvme).then(complete_nvme),
            ata_smart: (kind == DriveMediaKind::SataSsd).then(complete_ata),
            scan: Some(SurfaceScanSummary {
                status: diag_model::ScanStatus::Complete,
                p50_ms: Some(2.0),
                p95_ms: Some(8.0),
                bytes_scanned: 1 << 20,
                ..Default::default()
            }),
            ..Default::default()
        };
        evaluate(&mut report);
        assert_eq!(report.ssd_health.as_ref().unwrap().scan_score, score);
        report.scan.as_mut().unwrap().damaged_cells = 1;
        evaluate(&mut report);
        let result = report.ssd_health.unwrap();
        assert_eq!(result.multiplier, 0.28);
        assert!(result.remaining_life_suppressed);
        assert_eq!(report.tags, [MediaHealth]);
    }
}

#[test]
fn hdd_crc_is_only_a_link_tag_and_does_not_change_the_hdd_score() {
    let mut report = DriveStorageReport {
        media_kind: DriveMediaKind::Hdd,
        ata_smart: Some(AtaSmartData {
            udma_crc_errors: Some(25),
            ..complete_ata()
        }),
        tags: vec![StorageResetError],
        ..Default::default()
    };
    evaluate(&mut report);
    assert!(report.ssd_health.is_none());
    assert_eq!(report.tags, [StorageResetError, InterfaceLink]);
    assert_eq!(report.hdd_health.as_ref().unwrap().health, 100);
    report.ata_smart.as_mut().unwrap().pending_sectors = Some(1);
    evaluate(&mut report);
    assert_eq!(report.tags, [StorageResetError, InterfaceLink, MediaHealth]);
    let result = report.hdd_health.unwrap();
    assert_eq!(result.deductions["C5"], 30);
    assert_eq!(result.grade, Warning);
}

#[test]
fn hdd_scores_saturate_and_show_all_penalties() {
    let smart = AtaSmartData {
        reallocated_sectors: Some(u64::MAX),
        pending_sectors: Some(2),
        uncorrectable_sectors: Some(1),
        spin_retry_count: Some(3),
        temperature_c: Some(65),
        ..Default::default()
    };
    let result = hdd_health(Some(&smart), 1);
    assert_eq!(result.health, 0);
    assert_eq!(result.grade, Danger);
    assert_eq!(result.deductions.len(), 6);
    assert_eq!(result.deductions["05"], 40);
    assert_eq!(result.deductions["0A"], 15);
}

#[test]
fn pcie_and_whea_are_link_only_and_spare_is_media_only() {
    let mut report = DriveStorageReport {
        media_kind: DriveMediaKind::Nvme,
        pcie_link: Some(PcieLinkInfo {
            is_downgraded: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    evaluate(&mut report);
    assert_eq!(report.tags, [InterfaceLink]);
    assert!(report.ssd_health.is_none());
    report.pcie_link = None;
    report.linked_event_counts = Some(DriveEventBinding {
        whea_17: 1,
        ..Default::default()
    });
    evaluate(&mut report);
    assert_eq!(report.tags, [InterfaceLink]);
    report.linked_event_counts = None;
    report.nvme_smart = Some(NvmeSmartData {
        available_spare_pct: Some(30),
        available_spare_threshold_pct: Some(40),
        ..Default::default()
    });
    evaluate(&mut report);
    assert_eq!(report.tags, [MediaHealth]);
    assert_eq!(report.ssd_health.unwrap().multiplier, 0.78);
}

#[test]
fn clean_scan_cannot_replace_missing_smart_but_verified_damage_still_counts() {
    use DriveMediaKind::*;
    for media_kind in [Hdd, SataSsd, Nvme] {
        let mut report = DriveStorageReport {
            media_kind,
            scan: Some(SurfaceScanSummary {
                status: diag_model::ScanStatus::Complete,
                bytes_scanned: 1 << 20,
                p50_ms: Some(1.0),
                p95_ms: Some(1.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        evaluate(&mut report);
        assert!(report.hdd_health.is_none() && report.ssd_health.is_none());
        assert_eq!(report.warnings, ["Health:IncompleteSmart"]);

        report.scan.as_mut().unwrap().damaged_cells = 1;
        evaluate(&mut report);
        assert_eq!(report.tags, [MediaHealth]);
        assert_eq!(report.warnings, ["Health:IncompleteSmart"]);
        let grade = match media_kind {
            Hdd => report.hdd_health.unwrap().grade,
            _ => report.ssd_health.unwrap().grade,
        };
        assert_eq!(grade, Danger);
    }
}

#[test]
fn crc_only_is_not_a_platter_measurement_and_warning_clears_after_refresh() {
    let mut report = DriveStorageReport {
        media_kind: DriveMediaKind::Hdd,
        ata_smart: Some(AtaSmartData {
            udma_crc_errors: Some(3),
            ..Default::default()
        }),
        warnings: vec!["ATA:D5:AccessDenied".into()],
        ..Default::default()
    };
    evaluate(&mut report);
    evaluate(&mut report);
    assert_eq!(report.tags, [InterfaceLink]);
    assert!(report.hdd_health.is_none());
    assert_eq!(
        report.warnings,
        ["ATA:D5:AccessDenied", "Health:IncompleteSmart"]
    );

    report.ata_smart.as_mut().unwrap().pending_sectors = Some(1);
    evaluate(&mut report);
    assert_eq!(report.tags, [InterfaceLink, MediaHealth]);
    assert_eq!(report.hdd_health.as_ref().unwrap().grade, Warning);
    assert_eq!(report.warnings.len(), 2);

    report.ata_smart = Some(complete_ata());
    evaluate(&mut report);
    assert_eq!(report.hdd_health.unwrap().grade, Good);
    assert_eq!(report.warnings, ["ATA:D5:AccessDenied"]);
    assert!(report.tags.is_empty());
}

#[test]
fn missing_ssd_wear_is_not_zero_wear() {
    for media_kind in [DriveMediaKind::Nvme, DriveMediaKind::SataSsd] {
        let mut report = DriveStorageReport {
            media_kind,
            ..Default::default()
        };
        if media_kind == DriveMediaKind::Nvme {
            report.nvme_smart = Some(NvmeSmartData {
                percentage_used: None,
                ..complete_nvme()
            });
        } else {
            report.ata_smart = Some(AtaSmartData {
                wear_level_used_pct: None,
                ..complete_ata()
            });
        }
        evaluate(&mut report);
        assert!(report.ssd_health.is_none());
        assert_eq!(report.warnings, ["Health:IncompleteSmart"]);
        if let Some(n) = &mut report.nvme_smart {
            n.media_errors = 1;
        }
        if let Some(a) = &mut report.ata_smart {
            a.uncorrectable_sectors = Some(1);
        }
        evaluate(&mut report);
        assert_eq!(report.ssd_health.unwrap().grade, Danger);
        assert_eq!(report.tags, [MediaHealth]);
        assert_eq!(report.warnings, ["Health:IncompleteSmart"]);
    }
}

#[test]
fn controller_warnings_suppress_optimistic_scores_and_life_even_after_a_clean_scan() {
    let mut drive = DriveStorageReport {
        media_kind: DriveMediaKind::Nvme,
        nvme_smart: Some(NvmeSmartData {
            power_on_hours: Some(2400),
            ..complete_nvme()
        }),
        scan: Some(SurfaceScanSummary {
            status: ScanStatus::Complete,
            p95_ms: Some(1.0),
            bytes_scanned: 1 << 20,
            ..Default::default()
        }),
        ..Default::default()
    };
    evaluate(&mut drive);
    let healthy = drive.ssd_health.clone().unwrap();
    assert_eq!(healthy.grade, Excellent);
    assert!(healthy.remaining_days.is_some());
    for (mask, spare, threshold, reason) in [
        (0x08, 100, 10, "Health:NvmeCriticalWarning"),
        (0, 96, 97, "Health:SpareBelowThreshold"),
    ] {
        let smart = drive.nvme_smart.as_mut().unwrap();
        smart.critical_warning = mask;
        smart.available_spare_pct = Some(spare);
        smart.available_spare_threshold_pct = Some(threshold);
        evaluate(&mut drive);
        evaluate(&mut drive);
        assert_eq!(drive.tags, [MediaHealth]);
        assert_eq!(drive.warnings, [reason]);
        let alarm = drive.ssd_health.as_ref().unwrap();
        assert_eq!(alarm.grade, Danger);
        assert!(alarm.remaining_life_suppressed && alarm.remaining_days.is_none());
    }
    drive.nvme_smart.as_mut().unwrap().percentage_used = Some(50);
    evaluate(&mut drive);
    let alarm = drive.ssd_health.as_ref().unwrap();
    assert_eq!(alarm.grade, Danger);
    assert!(alarm.remaining_life_suppressed && alarm.remaining_days.is_none());
    drive.nvme_smart.as_mut().unwrap().media_errors = 1;
    evaluate(&mut drive);
    assert_eq!(drive.ssd_health.as_ref().unwrap().grade, Danger);
    drive.nvme_smart = Some(NvmeSmartData {
        power_on_hours: Some(2400),
        ..complete_nvme()
    });
    evaluate(&mut drive);
    assert_eq!(drive.ssd_health, Some(healthy));
    assert!(drive.tags.is_empty() && drive.warnings.is_empty());
}

#[test]
fn incomplete_smart_with_measurable_wear_cannot_predict_remaining_days() {
    let mut drive = DriveStorageReport {
        media_kind: DriveMediaKind::SataSsd,
        ata_smart: Some(AtaSmartData {
            wear_level_used_pct: Some(50),
            power_on_hours: Some(2400),
            pending_sectors: None,
            ..complete_ata()
        }),
        ..Default::default()
    };
    evaluate(&mut drive);
    let result = drive.ssd_health.unwrap();
    assert_eq!(result.grade, Caution);
    assert!(result.remaining_life_suppressed);
    assert_eq!(result.remaining_days, None);
}

#[test]
fn incomplete_scan_only_contributes_verified_failures() {
    use diag_model::ScanStatus::*;
    for status in [Scanning, Verifying, Interrupted] {
        let mut report = DriveStorageReport {
            media_kind: DriveMediaKind::Nvme,
            nvme_smart: Some(complete_nvme()),
            scan: Some(SurfaceScanSummary {
                status,
                bytes_scanned: 1 << 20,
                p50_ms: Some(1.0),
                p95_ms: Some(500.0),
                cv: Some(0.8),
                slow_ratio: 0.25,
                ..Default::default()
            }),
            ..Default::default()
        };
        evaluate(&mut report);
        let result = report.ssd_health.as_ref().unwrap();
        assert!(result.scan_not_probed);
        assert_eq!(result.scan_score, 65.0);
        report.scan.as_mut().unwrap().read_failures = 1;
        evaluate(&mut report);
        let result = report.ssd_health.unwrap();
        assert_eq!(result.scan_score, 25.0);
        assert_eq!(result.multiplier, 0.28);
        assert_eq!(report.tags, [MediaHealth]);
    }
}

#[test]
fn unknown_media_cannot_inherit_an_ssd_or_hdd_rating() {
    let mut report = DriveStorageReport {
        ata_smart: Some(complete_ata()),
        nvme_smart: Some(complete_nvme()),
        ..Default::default()
    };
    evaluate(&mut report);
    assert!(report.ssd_health.is_none() && report.hdd_health.is_none());
    assert!(report.warnings.is_empty());
}

fn heavy_events() -> DriveEventBinding {
    DriveEventBinding {
        stornvme_129: 3,
        disk_51: 1,
        disk_153: 3,
        system_kp41_count: 12,
        correlated_kp41: 1,
        ..Default::default()
    }
}

#[test]
fn clean_smart_caps_only_event_losses_and_retains_evidence_for_every_source() {
    let mut d = DriveStorageReport {
        media_kind: DriveMediaKind::Nvme,
        nvme_smart: Some(NvmeSmartData {
            percentage_used: Some(0),
            ..complete_nvme()
        }),
        linked_event_counts: Some(heavy_events()),
        ..Default::default()
    };
    evaluate(&mut d);
    assert!(d.smart_score_available && d.event_penalty_capped);
    assert_eq!((d.smart_health_score, d.event_stability_penalty), (100, 35));
    assert_eq!(d.ssd_health.as_ref().unwrap().health, 65);
    assert_eq!(d.tags, [StorageResetError]);
    assert!(d.score_breakdown.iter().any(|x| x.category == "SMART"));
    assert!(
        d.score_breakdown
            .iter()
            .any(|x| x.category == "Event" && x.reason == "stornvme 129 ×3" && x.delta == -25)
    );
    assert!(d.score_breakdown.iter().any(|x| x.reason == "KP41 ×1"));
    assert_eq!(d.score_breakdown.iter().map(|x| x.delta).sum::<i16>(), -35);
    let original = d.clone();
    evaluate(&mut d);
    assert_eq!(d, original);
    d.linked_event_counts = None;
    evaluate(&mut d);
    assert_eq!(d.ssd_health.unwrap().health, 100);
    assert_eq!(d.event_stability_penalty, 0);
    assert!(!d.event_penalty_capped && d.tags.is_empty());
}

#[test]
fn physical_alarms_bypass_event_cap_and_retain_red_media_warning() {
    for (critical_warning, media_errors, spare, wear) in [
        (1, 0, 100, 0),
        (0, 1, 100, 0),
        (0, 0, 9, 0),
        (0, 0, 100, 80),
    ] {
        let mut d = DriveStorageReport {
            media_kind: DriveMediaKind::Nvme,
            nvme_smart: Some(NvmeSmartData {
                critical_warning,
                media_errors,
                available_spare_pct: Some(spare),
                percentage_used: Some(wear),
                ..complete_nvme()
            }),
            linked_event_counts: Some(heavy_events()),
            ..Default::default()
        };
        evaluate(&mut d);
        assert!(d.tags.contains(&MediaHealth) && d.tags.contains(&StorageResetError));
        assert_eq!(d.event_stability_penalty, 55);
        assert!(!d.event_penalty_capped);
        assert!(d.smart_health_score < 40);
        assert_eq!(d.ssd_health.as_ref().unwrap().grade, Danger);
        let before = d.smart_health_score;
        assert_eq!(
            d.score_breakdown
                .iter()
                .filter(|x| x.category == "SMART")
                .map(|x| x.delta)
                .sum::<i16>(),
            i16::from(before) - 100
        );
        d.linked_event_counts = None;
        evaluate(&mut d);
        assert_eq!(d.smart_health_score, before);
        assert_eq!(d.ssd_health.unwrap().health, before);
    }
}

#[test]
fn confirmed_damage_affects_physical_score_even_with_normal_smart_and_events() {
    let mut d = DriveStorageReport {
        media_kind: DriveMediaKind::SataSsd,
        ata_smart: Some(complete_ata()),
        linked_event_counts: Some(heavy_events()),
        ..Default::default()
    };
    evaluate(&mut d);
    let before = d.smart_health_score;
    d.scan = Some(SurfaceScanSummary {
        damaged_cells: 1,
        ..Default::default()
    });
    evaluate(&mut d);
    assert_eq!(d.smart_health_score, before);
    assert_eq!(d.event_stability_penalty, 35);
    assert!(d.scan_health_penalty > 0 && d.tags.contains(&MediaHealth));
    assert_eq!(d.ssd_health.as_ref().unwrap().grade, Danger);
    d.scan = None;
    d.ata_smart.as_mut().unwrap().uncorrectable_sectors = Some(1);
    evaluate(&mut d);
    assert_eq!(d.scan_health_penalty, 0);
    assert_eq!(d.event_stability_penalty, 55);
    assert!(d.score_breakdown.iter().any(|x| x.reason.contains("C6")));
    d.ata_smart = None;
    evaluate(&mut d);
    assert!(!d.smart_score_available && d.ssd_health.is_none());
    assert!(d.health_grade_note.contains("不全"));
    assert!(d.tags.contains(&StorageResetError));
}
