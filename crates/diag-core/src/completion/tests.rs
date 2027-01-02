use super::*;
use diag_model::{
    BenchProfileResult, CoreDegradationResult, DegradationAnomaly, DriveStorageReport, TestKind,
    ThermalWarningEvent,
};

#[test]
fn popup_matrix_respects_preferences_cancellation_and_run_identity() {
    for verdict in [
        Verdict::Passed,
        Verdict::CompletedWithWarnings,
        Verdict::Failed,
        Verdict::AbortedByGuard,
        Verdict::CancelledByUser,
    ] {
        let summary = TestCompletionSummary {
            run_id: 8,
            verdict,
            ..Default::default()
        };
        let eligible = verdict != Verdict::CancelledByUser;
        assert_eq!(should_show_completion_popup(&summary, true, None), eligible);
        assert_eq!(
            should_show_completion_popup(&summary, true, Some(7)),
            eligible
        );
        assert!(!should_show_completion_popup(&summary, false, None));
        assert!(!should_show_completion_popup(&summary, true, Some(8)));
        assert!(!should_show_completion_popup(&summary, true, Some(9)));
    }
}

fn result(tab: NavTab, event: &DiagEvent) -> TestCompletionSummary {
    let summary = summarize(3, tab, event, false, 123.4, "14:15:16".into()).unwrap();
    assert_eq!(summary.run_id, 3);
    assert_eq!(summary.target_tab, tab);
    assert_eq!(summary.duration_secs, 123.4);
    assert_eq!(summary.finished_at_local, "14:15:16");
    assert!((1..=5).contains(&summary.highlights.len()));
    summary
}

#[test]
fn ram_thermal_watchdog_and_bit_errors_stay_distinct() {
    let mut r = RamTestReport {
        allocated_mib: 64,
        result: RamTestResult::Pass,
        passes_completed: 3,
        ..Default::default()
    };
    let ram = |r: &RamTestReport| result(NavTab::Ram, &DiagEvent::RamReport(r.clone().into()));
    assert_eq!(ram(&r).verdict, Verdict::Passed);
    r.thermal_warnings.push(ThermalWarningEvent {
        temp_c: 95.0,
        ..Default::default()
    });
    r.watchdog_events.push("WatchdogWarning".into());
    let warned = ram(&r);
    assert_eq!(warned.verdict, Verdict::CompletedWithWarnings);
    assert_eq!((warned.error_count, warned.warning_count), (0, 2));
    r.total_errors = 2;
    assert_eq!(ram(&r).verdict, Verdict::Failed);
    r.result = RamTestResult::AbortedWatchdog;
    assert_eq!(ram(&r).verdict, Verdict::AbortedByGuard);
    r.result = RamTestResult::Cancelled;
    assert_eq!(ram(&r).verdict, Verdict::CancelledByUser);
}

#[test]
fn cpu_guard_and_incomplete_coverage_cannot_pass_or_invent_hardware_errors() {
    for (reason, verdict) in [
        ("PackageTemperatureLimit", Verdict::AbortedByGuard),
        ("WorkerTimeout", Verdict::AbortedByGuard),
        ("WorkerUnavailable", Verdict::Failed),
        ("CompletedWheaUnavailable", Verdict::CompletedWithWarnings),
        ("IncompleteCoverage", Verdict::CompletedWithWarnings),
        ("Cancelled", Verdict::CancelledByUser),
    ] {
        let event = DiagEvent::CpuReport(Box::new(CpuDegradationReport {
            stop_reason: reason.into(),
            ..Default::default()
        }));
        let summary = result(NavTab::CpuDegradation, &event);
        assert_eq!(summary.verdict, verdict);
        assert_eq!(summary.error_count, 0);
    }
}

#[test]
fn cpu_whea_and_core_evidence_are_counted_once() {
    let event = DiagEvent::CpuReport(Box::new(CpuDegradationReport {
        stop_reason: "PassCompletedWithErrors".into(),
        core_results: vec![CoreDegradationResult {
            verdict: CoreHealthVerdict::Fail,
            whea_19_count: 1,
            ..Default::default()
        }],
        anomalies: vec![DegradationAnomaly {
            kind: "WheaCorrected19".into(),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let summary = result(NavTab::CpuDegradation, &event);
    assert_eq!(summary.verdict, Verdict::Failed);
    assert_eq!(summary.error_count, 1);
}

#[test]
fn scan_uses_verified_cells_and_ignores_unrelated_smart_metadata() {
    for (damaged_cells, slow_cells, verdict) in [
        (0, 0, Verdict::Passed),
        (0, 1, Verdict::CompletedWithWarnings),
        (1, 1, Verdict::Failed),
    ] {
        let event = DiagEvent::Scan(Box::new(DriveStorageReport {
            warnings: vec!["ATA:F1:Assumed512ByteLba".into()],
            scan: Some(SurfaceScanSummary {
                status: ScanStatus::Complete,
                bytes_total: 1 << 20,
                bytes_processed: 1 << 20,
                bytes_scanned: 1 << 20,
                damaged_cells,
                slow_cells,
                ..Default::default()
            }),
            ..Default::default()
        }));
        assert_eq!(result(NavTab::StorageScan, &event).verdict, verdict);
    }
}

#[test]
fn scan_tracks_protection_availability_and_refused_resume_without_smart_noise() {
    let drive = DriveStorageReport {
        warnings: vec![
            "ATA:F1:Assumed512ByteLba".into(),
            "TemperatureUnavailable".into(),
            "BitmapFallback:0-4".into(),
        ],
        scan: Some(SurfaceScanSummary {
            status: ScanStatus::Complete,
            bytes_total: 1 << 20,
            bytes_processed: 1 << 20,
            bytes_scanned: 1 << 20,
            ..Default::default()
        }),
        ..Default::default()
    };
    let s = result(NavTab::StorageScan, &DiagEvent::Scan(Box::new(drive)));
    assert_eq!(s.verdict, Verdict::CompletedWithWarnings);
    assert_eq!(s.warning_count, 2);
    assert_eq!(s.error_count, 0);
    for reason in [
        "CheckpointMismatch",
        "MissingDriveSerial",
        "AmbiguousDriveSerial",
    ] {
        let guard = result(NavTab::StorageScan, &DiagEvent::Failed(reason.into()));
        assert_eq!(guard.verdict, Verdict::AbortedByGuard);
    }
}

#[test]
fn raw_benchmark_needs_reads_but_no_writes() {
    let mut report = DriveBenchmarkReport::default();
    let summary = |r: &DriveBenchmarkReport| {
        result(
            NavTab::StorageBenchmark,
            &DiagEvent::Benchmark(Box::new(r.clone())),
        )
    };
    assert_eq!(summary(&report).verdict, Verdict::Failed);
    report.profiles = report
        .config
        .profiles()
        .into_iter()
        .map(|profile| BenchProfileResult {
            profile,
            read: Some(BenchMetric {
                mb_per_sec: 102.0,
                ..Default::default()
            }),
            ..Default::default()
        })
        .collect();
    assert_eq!(summary(&report).test_kind, TestKind::StorageScan);
    assert_eq!(summary(&report).verdict, Verdict::Passed);
    report.thermal_paused_count = 1;
    assert_eq!(summary(&report).verdict, Verdict::CompletedWithWarnings);
    report.config.mode = BenchMode::ReadWrite;
    assert_eq!(summary(&report).verdict, Verdict::Failed);
}

#[test]
fn only_terminal_reports_create_summaries_and_stop_suppresses_failure() {
    let event = DiagEvent::Failed("I/O error".into());
    assert_eq!(result(NavTab::StorageScan, &event).verdict, Verdict::Failed);
    let cancelled = summarize(7, NavTab::StorageScan, &event, true, 0.5, String::new()).unwrap();
    assert_eq!(cancelled.verdict, Verdict::CancelledByUser);
    let early = summarize(8, NavTab::Ram, &DiagEvent::Done, true, 0.0, String::new()).unwrap();
    assert_eq!(early.verdict, Verdict::CancelledByUser);
    let guard = DiagEvent::Failed("Bench:InsufficientSpace available=0".into());
    assert_eq!(
        result(NavTab::StorageBenchmark, &guard).verdict,
        Verdict::AbortedByGuard
    );
    for event in [
        DiagEvent::Done,
        DiagEvent::Benchmark(Box::default()),
        DiagEvent::RamReport(
            RamTestReport {
                result: RamTestResult::Running,
                ..Default::default()
            }
            .into(),
        ),
    ] {
        assert!(summarize(1, NavTab::Ram, &event, false, 2.0, String::new()).is_none());
    }
}

#[test]
fn rma_summary_distinguishes_protection_failure_and_cancellation() {
    use diag_model::RmaCloneReport;
    let report = |r: RmaCloneReport| DiagEvent::RmaReport(Box::new(r));
    let event = report(RmaCloneReport {
        dry_run: true,
        ..Default::default()
    });
    assert!(summarize(1, NavTab::RmaClone, &event, false, 1.0, String::new()).is_none());
    for (r, expected) in [
        (
            RmaCloneReport {
                success: true,
                ..Default::default()
            },
            Verdict::Passed,
        ),
        (
            RmaCloneReport {
                cancelled: true,
                ..Default::default()
            },
            Verdict::CancelledByUser,
        ),
        (
            RmaCloneReport {
                blockers: vec!["protected".into()],
                ..Default::default()
            },
            Verdict::AbortedByGuard,
        ),
        (
            RmaCloneReport {
                target_modified: true,
                ..Default::default()
            },
            Verdict::Failed,
        ),
    ] {
        let s = result(NavTab::RmaClone, &report(r));
        assert_eq!(s.test_kind, TestKind::RmaClone);
        assert_eq!(s.verdict, expected);
        assert_eq!(
            should_show_completion_popup(&s, true, None),
            expected != Verdict::CancelledByUser
        );
    }
}

#[test]
fn ai_gpu_guard_terminal_is_not_lost_or_downgraded_to_a_warning() {
    let report = diag_model::AiGpuReport {
        verdict: Some(Verdict::AbortedByGuard),
        status: "GPU #3 · 單卡 132 W / 100 W".into(),
        error_count: 1,
        ..Default::default()
    };
    let event = DiagEvent::AiGpuReport(Box::new(report));
    let alert = result(NavTab::AiGpu, &event);
    assert_eq!(alert.test_kind, TestKind::AiGpu);
    assert_eq!(alert.verdict, Verdict::AbortedByGuard);
    assert!(alert.highlights.iter().any(|(_, s)| s.contains("GPU #3")));
    assert!(should_show_completion_popup(&alert, true, None));
    assert!(!should_show_completion_popup(
        &alert,
        true,
        Some(alert.run_id)
    ));
    assert!(
        summarize(
            7,
            NavTab::AiGpu,
            &DiagEvent::AiGpuProgress(Box::default()),
            false,
            1.,
            String::new()
        )
        .is_none()
    );
}

#[test]
fn ping_background_finish_notifies_and_cancel_stays_silent() {
    let mut r = diag_model::PingTestReport {
        mode: diag_model::PingTestMode::BackgroundMonitor,
        ..Default::default()
    };
    r.gateway.sent = 8;
    r.public.sent = 8;
    let done = |r: &diag_model::PingTestReport| {
        result(
            NavTab::Ping,
            &DiagEvent::PingReport(std::sync::Arc::new(r.clone())),
        )
    };
    let success = done(&r);
    assert_eq!(success.test_kind, TestKind::Ping);
    assert_eq!(success.highlights.len(), 5);
    assert!(should_show_completion_popup(&success, true, None));
    r.spike_events = 2;
    assert_eq!(done(&r).verdict, Verdict::CompletedWithWarnings);
    r.error = Some("ICMP error".into());
    assert_eq!(done(&r).verdict, Verdict::Failed);
    r.cancelled = true;
    assert!(!should_show_completion_popup(&done(&r), true, None));
}
