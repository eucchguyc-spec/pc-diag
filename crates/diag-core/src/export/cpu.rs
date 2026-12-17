use super::{table, tags, value};
use diag_model::CpuDegradationReport;
use std::io::{self, Write};

pub(super) fn write(out: &mut dyn Write, report: &CpuDegradationReport) -> io::Result<()> {
    let cfg = &report.config;
    let topology = &report.topology;
    let micro = &report.microcode;
    table(
        out,
        "CPU stability",
        [
            "Processor",
            "CPUID",
            "P / E",
            "Microcode",
            "Assessment",
            "Note",
        ],
        [[
            topology.processor_name.clone(),
            topology.cpuid_signature.clone(),
            format!("{} / {}", topology.p_core_count, topology.e_core_count),
            micro.revision_hex.clone(),
            format!("{:?}", micro.risk_level),
            micro.spec_note.clone(),
        ]],
    )?;
    table(
        out,
        "CPU run",
        [
            "Start UTC",
            "End UTC",
            "Seconds",
            "Preset",
            "Selection",
            "Policy",
            "Loops",
            "Limit °C",
            "Peak °C",
            "Passed",
            "Stop",
            "WHEA",
            "Tags",
        ],
        [[
            report.started_at_utc.to_rfc3339(),
            report.ended_at_utc.to_rfc3339(),
            format!("{:.3}", report.actual_duration_secs),
            format!("{:?}", cfg.preset),
            format!("{:?} {:?}", cfg.core_selection, cfg.selected_core_indices),
            format!("{:?}", cfg.failure_policy),
            format!(
                "{}/{}",
                report.completed_loops,
                cfg.loops.map_or_else(|| "∞".into(), |v| v.to_string())
            ),
            cfg.pkg_temp_limit_c.to_string(),
            value(report.peak_pkg_temp_c),
            report.overall_passed.to_string(),
            report.stop_reason.clone(),
            report.whea_available.to_string(),
            tags(&report.tags),
        ]],
    )?;
    table(
        out,
        "CPU workloads",
        [
            "Workload",
            "Seconds / core or stage",
            "Allocation",
            "SMT",
            "Active / idle ms",
            "Jitter",
        ],
        cfg.stages.iter().filter(|s| s.runnable()).map(|s| {
            [
                format!("{:?}", s.kind),
                s.duration_secs.to_string(),
                format!("{:?}", s.thread_allocation),
                s.allow_smt.to_string(),
                format!("{} / {}", value(s.pulse_active_ms), value(s.pulse_idle_ms)),
                s.pulse_jitter.to_string(),
            ]
        }),
    )?;
    table(
        out,
        "CPU physical cores",
        [
            "Core",
            "Type",
            "Favored",
            "APIC IDs",
            "Peak MHz",
            "Peak %",
            "Peak ratio",
            "Thermal",
            "Verified",
            "Checksum errors",
            "Exceptions",
            "WHEA 19 / 18",
            "Verdict",
        ],
        report.core_results.iter().map(|core| {
            [
                core.core_index.to_string(),
                if core.is_p_core { "P" } else { "E" }.into(),
                core.is_favored.to_string(),
                core.apic_ids
                    .iter()
                    .map(|id| value((*id != u32::MAX).then_some(id)))
                    .collect::<Vec<_>>()
                    .join(", "),
                value(core.peak_freq_mhz.map(|v| format!("{v:.1}"))),
                value(core.peak_perf_pct.map(|v| format!("{v:.1}"))),
                value(core.peak_ratio),
                if core.thermal_throttled {
                    "Active observed"
                } else {
                    "—"
                }
                .into(),
                core.verified_blocks.to_string(),
                core.checksum_errors.to_string(),
                core.exceptions_caught.to_string(),
                if report.whea_available || core.whea_19_count > 0 || core.whea_18_count > 0 {
                    format!("{} / {}", core.whea_19_count, core.whea_18_count)
                } else {
                    "—".into()
                },
                format!("{:?}", core.verdict),
            ]
        }),
    )?;
    table(
        out,
        "CPU anomalies",
        [
            "UTC",
            "Elapsed ms",
            "Loop",
            "Workload",
            "Core",
            "APIC",
            "Kind",
            "Detail",
            "Channel",
            "Record ID",
        ],
        report.anomalies.iter().map(|a| {
            [
                a.timestamp_utc.to_rfc3339(),
                a.elapsed_ms.to_string(),
                a.loop_index.to_string(),
                format!("{:?}", a.workload),
                value(a.physical_core),
                value(a.apic_id),
                a.kind.clone(),
                a.detail.clone(),
                value(a.channel.as_deref()),
                value(a.event_record_id),
            ]
        }),
    )?;
    table(
        out,
        "CPU monitoring warnings",
        ["Source"],
        report.warnings.iter().map(|s| [s.clone()]),
    )
}

#[test]
fn export_keeps_precise_whea_location_and_unknown_ids() {
    use diag_model::{CoreDegradationResult, DegradationAnomaly};
    let r = CpuDegradationReport {
        core_results: vec![CoreDegradationResult {
            apic_ids: vec![u32::MAX],
            ..Default::default()
        }],
        anomalies: vec![DegradationAnomaly {
            kind: "WheaCorrected19".into(),
            channel: Some("System".into()),
            event_record_id: Some(4982),
            detail: "Cache | <test>".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut out = Vec::new();
    write(&mut out, &r).unwrap();
    let md = String::from_utf8(out).unwrap();
    assert!(md.contains("System | 4982"));
    assert!(md.contains("Cache \\| &lt;test&gt;"));
    assert!(!md.contains("4294967295"));
}
