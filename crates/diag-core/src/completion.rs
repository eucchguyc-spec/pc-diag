//! Project terminal worker reports into desktop notifications without rerunning diagnostics.
use crate::DiagEvent;
use diag_model::{
    BenchMetric, BenchMode, CoreHealthVerdict, CpuDegradationReport, DriveBenchmarkReport, NavTab,
    RamTestReport, RamTestResult, ScanStatus, SurfaceScanSummary, TestCompletionSummary,
    TestCompletionVerdict as Verdict,
};

pub fn should_show_completion_popup(
    summary: &TestCompletionSummary,
    enabled: bool,
    last_notified_run_id: Option<u64>,
) -> bool {
    enabled
        && summary.verdict != Verdict::CancelledByUser
        && last_notified_run_id.is_none_or(|id| summary.run_id > id)
}

pub(crate) fn summarize(
    run_id: u64,
    tab: NavTab,
    terminal: &DiagEvent,
    cancelled: bool,
    duration_secs: f64,
    finished_at_local: String,
) -> Option<TestCompletionSummary> {
    let mut result = TestCompletionSummary {
        run_id,
        test_kind: tab.test_kind(),
        target_tab: tab,
        duration_secs: duration_secs.max(0.0),
        finished_at_local,
        ..Default::default()
    };
    let verdict = match (tab, terminal) {
        (NavTab::Ping, DiagEvent::PingReport(r)) => {
            let line = |s: &diag_model::PingTargetStats| {
                format!(
                    "{} / {:.1}%",
                    s.p95_ms
                        .map_or_else(|| "—".into(), |v| format!("{v:.1} ms")),
                    s.loss_pct
                )
            };
            result.highlights = vec![
                ("介面".into(), r.route.medium.label()),
                ("Gateway P95 / 丟包".into(), line(&r.gateway)),
                ("公網 P95 / 丟包".into(), line(&r.public)),
                ("Spike".into(), r.spike_events.to_string()),
                ("歸因".into(), r.verdict.headline.clone()),
            ];
            result.warning_count = r.spike_events;
            if r.cancelled {
                Verdict::CancelledByUser
            } else if r.gateway.sent == 0 || r.error.is_some() {
                result.error_count = 1;
                Verdict::Failed
            } else if r.spike_events > 0 {
                Verdict::CompletedWithWarnings
            } else {
                Verdict::Passed
            }
        }
        (NavTab::AiGpu, DiagEvent::AiGpuReport(report)) => {
            result.error_count = report.error_count;
            result.warning_count = report.warning_count;
            result.highlights = vec![
                (
                    "顯卡 / 模式".into(),
                    format!("{} · {:?}", report.gpus.len(), report.config.mode),
                ),
                (
                    "算數錯位".into(),
                    report
                        .gpus
                        .iter()
                        .map(|g| g.sdc_error_count)
                        .sum::<u64>()
                        .to_string(),
                ),
                (
                    "WHEA 17".into(),
                    report
                        .whea17_delta
                        .map_or_else(|| "—".into(), |v| v.to_string()),
                ),
                ("結果".into(), report.status.clone()),
            ];
            report.verdict?
        }
        (NavTab::RmaClone, DiagEvent::RmaReport(r)) if !r.dry_run => {
            result.highlights = vec![
                (
                    "目標".into(),
                    r.target_disk_number
                        .map_or_else(|| "WIM".into(), |n| format!("Disk {n}")),
                ),
                ("完成階段".into(), r.completed_stages.len().to_string()),
                ("結果".into(), r.message.clone()),
            ];
            if r.cancelled {
                Verdict::CancelledByUser
            } else if r.success {
                Verdict::Passed
            } else if !r.blockers.is_empty() {
                result.warning_count = r.blockers.len() as u64;
                Verdict::AbortedByGuard
            } else {
                result.error_count = 1;
                Verdict::Failed
            }
        }
        (NavTab::Ram, DiagEvent::RamReport(r)) => ram(&mut result, r)?,
        (NavTab::CpuDegradation, DiagEvent::CpuReport(r)) => cpu(&mut result, r),
        (NavTab::StorageScan, DiagEvent::Scan(drive)) => scan(
            &mut result,
            drive.device_index,
            drive.scan.as_ref()?,
            &drive.warnings,
        ),
        (NavTab::StorageBenchmark, DiagEvent::Benchmark(r)) => benchmark(&mut result, r),
        (_, DiagEvent::Failed(reason)) => {
            result.highlights.push(("失敗原因".into(), reason.clone()));
            match reason.split_whitespace().next().unwrap_or_default() {
                "Bench:Cancelled" => Verdict::CancelledByUser,
                "DriveChanged"
                | "CheckpointMismatch"
                | "MissingDriveSerial"
                | "AmbiguousDriveSerial"
                | "Storage:DriveChanged"
                | "Bench:DriveChanged"
                | "Bench:MediaHealthChanged:Refresh"
                | "Bench:VolumeDriveMismatch"
                | "Bench:InsufficientSpace"
                | "Bench:ReadOnly"
                | "Bench:RangeExceedsDisk" => Verdict::AbortedByGuard,
                _ => Verdict::Failed,
            }
        }
        (_, DiagEvent::Done) if cancelled => Verdict::CancelledByUser,
        _ => return None,
    };
    result.verdict = if cancelled {
        Verdict::CancelledByUser
    } else {
        verdict
    };
    let name = match tab {
        NavTab::Ram => "記憶體測試",
        NavTab::CpuDegradation => "CPU 縮缸檢測",
        NavTab::GpuVram => "GPU / VRAM 測試",
        NavTab::AiGpu => "Local AI 顯卡測試",
        NavTab::Ping => "跳 Ping 測試",
        NavTab::StorageScan => "儲存裝置掃描",
        NavTab::StorageBenchmark => "儲存裝置測速",
        NavTab::AutoTriage => "自動驗機",
        NavTab::RmaClone => "系統複製與遷移",
    };
    let suffix = match result.verdict {
        Verdict::Passed | Verdict::CompletedWithWarnings => "完成",
        Verdict::Failed => "失敗",
        Verdict::AbortedByGuard => "已中止",
        Verdict::CancelledByUser => "已取消",
    };
    result.title = format!("{name}{suffix}");
    Some(result)
}

fn completed(s: &TestCompletionSummary) -> Verdict {
    if s.error_count > 0 {
        Verdict::Failed
    } else if s.warning_count > 0 {
        Verdict::CompletedWithWarnings
    } else {
        Verdict::Passed
    }
}

fn ram(s: &mut TestCompletionSummary, r: &RamTestReport) -> Option<Verdict> {
    s.error_count = r.total_errors;
    s.warning_count = (r.thermal_warnings.len() + r.watchdog_events.len() + r.warnings.len())
        as u64
        + u64::from(r.suspected_cpu_or_imc_flag);
    s.highlights = vec![
        (
            "容量 / 分頁".into(),
            format!("{} MiB / {}", r.allocated_mib, r.allocation_mode),
        ),
        (
            "完成輪次".into(),
            format!("{} / {}", r.passes_completed, r.config.passes),
        ),
        ("錯位數".into(), r.total_errors.to_string()),
    ];
    // The report stores threshold crossings, not a continuous temperature maximum.
    if let Some(peak) = r
        .thermal_warnings
        .iter()
        .map(|w| w.temp_c)
        .filter(|t| t.is_finite())
        .reduce(f32::max)
    {
        s.highlights
            .push(("警告峰值".into(), format!("{peak:.1} °C")));
    }
    match r.result {
        RamTestResult::Running => None,
        RamTestResult::Cancelled => Some(Verdict::CancelledByUser),
        RamTestResult::AbortedWatchdog => {
            if let Some(reason) = r.watchdog_events.last() {
                s.highlights.push(("結束原因".into(), reason.clone()));
            }
            Some(Verdict::AbortedByGuard)
        }
        RamTestResult::Fail => Some(Verdict::Failed),
        RamTestResult::Pass => {
            if let Some(reason) = r.watchdog_events.last().or_else(|| r.warnings.first()) {
                s.highlights.push(("警告項目".into(), reason.clone()));
            }
            if r.passes_completed < r.config.passes || r.allocated_mib == 0 {
                s.warning_count = s.warning_count.max(1);
            }
            Some(completed(s))
        }
    }
}

fn cpu(s: &mut TestCompletionSummary, r: &CpuDegradationReport) -> Verdict {
    // The anomaly log is capped. Per-core counters survive truncation but omit unmapped WHEA.
    let failed = r
        .core_results
        .iter()
        .filter(|c| c.verdict == CoreHealthVerdict::Fail)
        .count();
    let whea = r
        .core_results
        .iter()
        .map(|c| c.whea_18_count + c.whea_19_count)
        .sum::<u64>()
        .max(
            r.anomalies
                .iter()
                .filter(|a| a.kind.starts_with("Whea"))
                .count() as u64,
        );
    let computation = r
        .core_results
        .iter()
        .map(|c| c.checksum_errors + c.exceptions_caught)
        .sum::<u64>();
    s.error_count = (whea + computation)
        .max(r.anomalies.len() as u64)
        .max(failed as u64);
    s.warning_count =
        r.warnings.len() as u64 + u64::from(r.core_results.iter().any(|c| c.thermal_throttled));
    s.highlights = vec![
        ("完成輪次".into(), r.completed_loops.to_string()),
        ("異常核心".into(), failed.to_string()),
        (
            "WHEA 增量".into(),
            if r.whea_available || whea > 0 {
                whea.to_string()
            } else {
                "—".into()
            },
        ),
    ];
    if let Some(temp) = r.peak_pkg_temp_c {
        s.highlights
            .push(("最高溫".into(), format!("{temp:.1} °C")));
    }
    if r.stop_reason != "Completed" {
        s.highlights
            .push(("結束原因".into(), r.stop_reason.clone()));
    }
    match r.stop_reason.as_str() {
        "Cancelled" => Verdict::CancelledByUser,
        "PackageTemperatureLimit"
        | "PackageTemperatureLost"
        | "CpuTelemetryTimeout"
        | "CpuTelemetryUnavailable"
        | "WorkerTimeout"
        | "StartupTimeout"
        | "EvidenceLimit"
        | "LoopLimit" => Verdict::AbortedByGuard,
        "CompletedWheaUnavailable" | "IncompleteCoverage" => {
            s.warning_count = s.warning_count.max(1);
            completed(s)
        }
        "Completed" if r.overall_passed => completed(s),
        _ => Verdict::Failed,
    }
}

fn scan(
    s: &mut TestCompletionSummary,
    device: u32,
    r: &SurfaceScanSummary,
    warnings: &[String],
) -> Verdict {
    // scan_selected merges scan evidence and unrelated SMART metadata on the drive.
    let mut scan_warnings = warnings.iter().filter(|warning| {
        matches!(
            warning.as_str(),
            "TemperatureUnavailable"
                | "BufferedFallback"
                | "NoFullMiBSamples"
                | "VerificationCoverageChanged"
                | "VerificationHistoryUnavailable"
                | "VerificationTransientError"
                | "VerificationHistoryLimited"
                | "MissingDriveSerial"
                | "AmbiguousDriveSerial"
        ) || warning.starts_with("BitmapFallback:")
    });
    let first_warning = scan_warnings.next();
    s.error_count = u64::from(r.damaged_cells);
    s.warning_count = u64::from(r.slow_cells)
        + u64::from(r.pending_cells)
        + u64::from(r.thermal_throttle_events)
        + u64::from(first_warning.is_some())
        + scan_warnings.count() as u64;
    if r.bytes_processed < r.bytes_total
        || r.bytes_scanned == 0
        || r.read_failures > 0 && r.damaged_cells == 0
    {
        s.warning_count = s.warning_count.max(1);
    }
    s.highlights = vec![
        ("裝置".into(), format!("PhysicalDrive{device}")),
        (
            "掃描進度".into(),
            format!("{} / {} MiB", r.bytes_processed >> 20, r.bytes_total >> 20),
        ),
        ("損壞區塊".into(), r.damaged_cells.to_string()),
        ("慢速區塊".into(), r.slow_cells.to_string()),
    ];
    if let Some(warning) = first_warning {
        s.highlights.push(("警告項目".into(), warning.clone()));
    } else if let Some(ms) = r.p95_ms {
        s.highlights
            .push(("P95 延遲".into(), format!("{ms:.2} ms")));
    }
    if r.status == ScanStatus::Complete {
        completed(s)
    } else {
        Verdict::Failed
    }
}

fn benchmark(s: &mut TestCompletionSummary, r: &DriveBenchmarkReport) -> Verdict {
    let expected = r.config.profiles();
    let speed = |metric: &BenchMetric| metric.mb_per_sec.is_finite() && metric.mb_per_sec > 0.0;
    let measured = expected
        .iter()
        .filter(|&&profile| {
            r.profiles.iter().any(|p| {
                p.profile == profile
                    && p.read.as_ref().is_some_and(speed)
                    && (r.config.mode == BenchMode::ReadOnlyRaw
                        || p.write.as_ref().is_some_and(speed))
            })
        })
        .count();
    s.warning_count = u64::from(r.thermal_paused_count);
    s.highlights = vec![
        (
            "裝置".into(),
            format!("PhysicalDrive{}", r.config.drive_index),
        ),
        (
            "測速項目".into(),
            format!("{measured} / {}", expected.len()),
        ),
    ];
    for (label, write) in [("最高讀取", false), ("最高寫入", true)] {
        if let Some(peak) = r
            .profiles
            .iter()
            .filter_map(|p| {
                if write {
                    p.write.as_ref()
                } else {
                    p.read.as_ref()
                }
            })
            .map(|m| m.mb_per_sec)
            .reduce(f64::max)
        {
            s.highlights.push((label.into(), format!("{peak:.1} MB/s")));
        }
    }
    if let Some(temp) = r.peak_temp_c {
        s.highlights.push(("最高溫".into(), format!("{temp} °C")));
    }
    if measured == 0 || measured != expected.len() {
        Verdict::Failed
    } else {
        completed(s)
    }
}

#[cfg(test)]
mod tests;
