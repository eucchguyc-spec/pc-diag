use super::{table, value};
use crate::ram_export::suite_name;
use diag_model::{ImportedMemtest86Report, RamTestReport};
use std::io::{self, Write};

pub(super) fn native(w: &mut dyn Write, r: &RamTestReport) -> io::Result<()> {
    table(
        w,
        "System Memory Test (Windows)",
        [
            "Result",
            "Suite",
            "Passes",
            "MiB",
            "Page mode",
            "Threads",
            "Errors",
            "Bits in error mask",
        ],
        [[
            r.result.as_str().into(),
            suite_name(&r.config.suite).into(),
            format!("{} / {}", r.passes_completed, r.config.passes),
            r.allocated_mib.to_string(),
            r.allocation_mode.clone(),
            r.threads_used.to_string(),
            r.total_errors.to_string(),
            r.bits_in_error_mask_hex.clone(),
        ]],
    )?;
    table(
        w,
        "Memory test counters",
        [
            "Start (UTC)",
            "End (UTC)",
            "0 → 1",
            "1 → 0",
            "L1 failures",
            "WHEA 19 delta",
            "CPU / IMC suspected",
            "Thermal warnings",
        ],
        [[
            r.started_at_utc.to_rfc3339(),
            value(r.ended_at_utc.map(|t| t.to_rfc3339())),
            r.flip_0_to_1_count.to_string(),
            r.flip_1_to_0_count.to_string(),
            r.l1_self_check_failures.to_string(),
            value(r.whea19_delta_count),
            r.suspected_cpu_or_imc_flag.to_string(),
            r.thermal_warnings.len().to_string(),
        ]],
    )?;
    table(
        w,
        "Cache policy",
        ["Mode", "Write", "Flush", "Line bytes", "Flush s"],
        [[
            format!("{:?}", r.cache_bypass_used),
            r.write_primitive_used.clone(),
            r.flush_primitive_used.clone(),
            r.cache_line_size_bytes.to_string(),
            format!("{:.6}", r.total_flush_secs),
        ]],
    )?;
    table(
        w,
        "RAM patterns",
        [
            "Pattern",
            "Runs",
            "Errors",
            "GB/s",
            "Duration s",
            "Flush s",
            "Note",
        ],
        r.per_pattern_stats.iter().map(|p| {
            [
                p.pattern_id.as_str().into(),
                p.runs.to_string(),
                p.errors.to_string(),
                format!("{:.3}", p.bandwidth_gbps),
                format!("{:.4}", p.duration_secs),
                format!("{:.6}", p.flush_secs),
                crate::ram_export::pattern_note(p),
            ]
        }),
    )?;
    table(
        w,
        "RAM warnings",
        ["Source", "Message"],
        r.watchdog_events
            .iter()
            .map(|s| ["Watchdog".into(), s.clone()])
            .chain(r.warnings.iter().map(|s| ["RAM".into(), s.clone()]))
            .chain(r.thermal_warnings.iter().map(|e| {
                [
                    e.sensor_name.clone(),
                    format!(
                        "{} · {:.1} °C · {}",
                        e.timestamp_utc.to_rfc3339(),
                        e.temp_c,
                        e.message
                    ),
                ]
            })),
    )?;
    writeln!(
        w,
        "\n{} {}",
        crate::ram_export::LIMITATION,
        crate::ram_export::ECC
    )
}

pub(super) fn external(w: &mut dyn Write, r: &ImportedMemtest86Report) -> io::Result<()> {
    table(
        w,
        "External UEFI Memory Test (MemTest86)",
        [
            "Source",
            "Imported UTC",
            "Version",
            "Edition",
            "Result",
            "Passes",
            "Errors",
        ],
        [[
            r.source_filename.clone(),
            r.imported_at_utc.to_rfc3339(),
            value(r.tool_version.as_deref()),
            value(r.edition.as_deref()),
            value(r.result_status.as_deref()),
            value(r.passes_completed),
            value(r.total_errors),
        ]],
    )?;
    table(
        w,
        "External error summary",
        [
            "Corrected ECC",
            "Uncorrected ECC",
            "Bits in error mask",
            "Lowest address",
            "Highest address",
        ],
        [[
            value(r.ecc_corrected),
            value(r.ecc_uncorrected),
            value(r.bits_in_error_mask_hex.as_deref()),
            value(r.lowest_error_addr.as_deref()),
            value(r.highest_error_addr.as_deref()),
        ]],
    )?;
    table(
        w,
        "External tests",
        ["Test", "Errors"],
        r.per_test_errors
            .iter()
            .map(|(k, v)| [k.clone(), v.to_string()]),
    )?;
    table(
        w,
        "External failing modules",
        ["Module"],
        r.failing_dimms.iter().map(|v| [v.clone()]),
    )?;
    table(
        w,
        "External recent errors",
        ["Sample"],
        r.recent_error_samples.iter().take(100).map(|v| [v.clone()]),
    )
}

#[test]
fn external_and_native_sections_preserve_origin_and_escape_all_cells() {
    let mut snapshot = diag_model::SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, None);
    snapshot.ram_test_report = Some(RamTestReport {
        total_errors: 20,
        result: diag_model::RamTestResult::Fail,
        ..Default::default()
    });
    snapshot.imported_memtest86 = Some(ImportedMemtest86Report {
        source_filename: "R|A<script>.xml".into(),
        result_status: Some("PASS".into()),
        total_errors: Some(0),
        recent_error_samples: vec!["<script> | [x]".into()],
        ..Default::default()
    });
    let mut text = Vec::new();
    crate::write_snapshot_markdown(&mut text, &snapshot).unwrap();
    let text = String::from_utf8(text).unwrap();
    for needle in [
        "## System Memory Test (Windows)",
        "## External UEFI Memory Test (MemTest86)",
        "FAIL",
        "PASS",
        r"R\|A&lt;script&gt;.xml",
    ] {
        assert!(text.contains(needle));
    }
    assert!(!text.contains("<script>"));
}
