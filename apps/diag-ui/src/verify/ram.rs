//! Deterministic renderer input. No XML files, memory test or device queries.
use crate::{
    ram::{accept_import, accept_report, summary},
    state::{Job, State},
};
use diag_model::{
    CacheBypassMode, CpuSchedulingMode, ErrorReReadClass, ImportedMemtest86Report, PatternStat,
    RamErrorSample, RamPatternId, RamProgress, RamSuitePreset, RamTestConfig, RamTestReport,
    RamTestResult, SmbiosMemorySnapshot, SmbiosMemoryStickInfo, ThermalWarningEvent,
};
use std::{
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

fn report(fail: bool) -> RamTestReport {
    let start = UNIX_EPOCH + Duration::from_secs(1_740_000_000);
    let config = RamTestConfig::default();
    let sticks = ["DIMM_A2", "DIMM_B2"]
        .into_iter()
        .map(|slot| SmbiosMemoryStickInfo {
            populated: true,
            device_locator: Some(slot.into()),
            capacity_mib: Some(16384),
            configured_speed_mts: Some(6000),
            configured_voltage_mv: Some(1350),
            manufacturer: Some("Example".into()),
            part_number: Some("DDR5-6000".into()),
        })
        .collect();
    let mut report = RamTestReport {
        result: if fail {
            RamTestResult::Fail
        } else {
            RamTestResult::Running
        },
        started_at_utc: start.into(),
        ended_at_utc: fail.then(|| (start + Duration::from_secs(420)).into()),
        allocated_mib: 16384,
        allocation_mode: "LargePages2MiB".into(),
        virtual_locked_mib: 16384,
        threads_used: 12,
        scheduling_used: CpuSchedulingMode::AllCores,
        core_types: (0..12)
            .map(|i| format!("G0:{i} {}", if i < 8 { "P" } else { "E" }))
            .collect(),
        cache_bypass_used: CacheBypassMode::Auto,
        cache_line_size_bytes: 64,
        write_primitive_used: "AVX-256 NT".into(),
        flush_primitive_used: "CLFLUSH".into(),
        total_flush_secs: 0.,
        passes_completed: if fail { 3 } else { 1 },
        patterns_completed: if fail { 30 } else { 16 },
        smbios_snapshot: Some(SmbiosMemorySnapshot {
            total_capacity_mib: Some(32768),
            slot_count: 4,
            sticks,
        }),
        whea19_delta_count: Some(u64::from(fail)),
        latest_temperatures: [("DIMM_A2".into(), 51.5), ("DIMM_B2".into(), 53.)].into(),
        per_pattern_stats: config
            .patterns()
            .into_iter()
            .enumerate()
            .map(|(i, pattern_id)| PatternStat {
                pattern_id,
                errors: if fail && pattern_id == RamPatternId::ReadWriteTurnaround {
                    2
                } else {
                    0
                },
                bandwidth_gbps: 33.124 + i as f64 * 1.63,
                duration_secs: 5.4 + i as f64,
                flush_secs: if pattern_id == RamPatternId::CacheCoherencyContention {
                    0.
                } else {
                    0.214 + i as f64 * 0.115
                },
                runs: if fail { 3 } else { 1 + u32::from(i < 6) },
                ..Default::default()
            })
            .collect(),
        config,
        ..Default::default()
    };
    report.total_flush_secs = report.per_pattern_stats.iter().map(|p| p.flush_secs).sum();
    if fail {
        report.total_errors = 2;
        report.bits_in_error_mask_hex = "0x0000000000010020".into();
        report.flip_0_to_1_count = 1;
        report.flip_1_to_0_count = 1;
        report.byte_lane_error_counts = [1, 0, 1, 0, 0, 0, 0, 0];
        report.bit_error_counts[5] = 1;
        report.bit_error_counts[16] = 1;
        report.suspected_cpu_or_imc_flag = true;
        report.thermal_warnings.push(ThermalWarningEvent {
            timestamp_utc: (start + Duration::from_secs(118)).into(),
            sensor_name: "CPU Package".into(),
            temp_c: 95.8,
            message: "Warning".into(),
        });
        for n in 0..2 {
            let (expected, actual) = if n == 0 { (0, 32) } else { (65536, 0) };
            report.error_samples.push(RamErrorSample {
                pass: 2,
                pattern_id: RamPatternId::ReadWriteTurnaround,
                byte_offset: 0x201000 + n * 4096,
                offset_delta_from_prev: (n == 1).then_some(4096),
                expected_hex: format!("{expected:#018X}"),
                actual_hex: format!("{actual:#018X}"),
                reread_hex: Some("0x0000000000000000".into()),
                reread_class: if n == 0 {
                    ErrorReReadClass::TransientOrReadError
                } else {
                    ErrorReReadClass::PersistentOrWriteError
                },
                logical_processor: 4,
                processor_group: 0,
                l1_self_check_passed: (n == 0).then_some(true),
            });
        }
    }
    report
}

pub(crate) fn fixture(s: &mut State, index: usize) {
    s.ram = Default::default();
    s.job = None;
    s.status.clear();
    s.saved = None;
    s.snapshot = None;
    s.ram.config.checkpoint_path = Some("data/ram/checkpoint.json".into());
    match index {
        1 => {
            let p = RamProgress {
                report: report(false),
                pass: 2,
                pattern_id: RamPatternId::CacheCoherencyContention,
                pattern_index: 7,
                pattern_count: 10,
                fraction: 0.551,
                phase: "Testing".into(),
                elapsed_secs: 204.,
            };
            s.job = Some(Job::Ram);
            s.status = summary(s.lang, &p);
            s.ram.progress = Some(Box::new(p));
        }
        2 => accept_report(s, Arc::new(report(true))),
        3 => accept_import(
            s,
            Arc::new(ImportedMemtest86Report {
                source_filename: "MemTest86-example.xml".into(),
                tool_version: Some("12.0".into()),
                edition: Some("Pro".into()),
                result_status: Some("FAIL".into()),
                imported_at_utc: (UNIX_EPOCH + Duration::from_secs(1_740_003_600)).into(),
                passes_completed: Some(4),
                total_errors: Some(2),
                ecc_corrected: Some(0),
                ecc_uncorrected: Some(0),
                bits_in_error_mask_hex: Some("0x0000000000010020".into()),
                lowest_error_addr: Some("0x1080C000".into()),
                highest_error_addr: Some("0x1080D000".into()),
                per_test_errors: [
                    ("Test 9   ·   Modulo 20".into(), 0),
                    ("Test 11  ·   Random 64".into(), 1),
                    ("Test 12  ·   Random 128".into(), 1),
                ]
                .into(),
                failing_dimms: vec!["DIMM_B2".into()],
                recent_error_samples: vec![
                    "Test 11   0x1080C000   CPU 4".into(),
                    "Test 12   0x1080D000   CPU 4".into(),
                ],
            }),
        ),
        4 => {
            s.ram.config.suite = RamSuitePreset::Custom {
                enabled_patterns: RamPatternId::ALL.into(),
            };
            s.ram.config.enable_row_hammer = true;
            s.ram.config.requested_mib = Some(1024);
            s.ram.config.scheduling = CpuSchedulingMode::CustomCount(4);
            s.ram.config.cache_bypass_mode = CacheBypassMode::FlushAll;
        }
        _ => {}
    }
}
