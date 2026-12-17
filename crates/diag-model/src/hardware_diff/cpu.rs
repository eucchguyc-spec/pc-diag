use super::{Changes, HardwareChange, pair};
use crate::{CoreDegradationResult, CpuDegradationReport};

fn identity(core: &CoreDegradationResult) -> String {
    if core.apic_ids.is_empty() || core.apic_ids.contains(&u32::MAX) {
        return String::new();
    }
    let mut ids = core.apic_ids.clone();
    ids.sort_unstable();
    format!("{}:{ids:?}", core.is_p_core)
}

pub(crate) fn cpu_degradation(
    old: &CpuDegradationReport,
    new: &CpuDegradationReport,
) -> Vec<HardwareChange> {
    let mut changes = Changes::default();
    let d = &mut changes;
    d.compare(
        "CPU",
        "processor",
        &old.topology.processor_name,
        &new.topology.processor_name,
    );
    d.compare(
        "CPU",
        "cpuid",
        &old.topology.cpuid_signature,
        &new.topology.cpuid_signature,
    );
    d.compare(
        "CPU",
        "microcode",
        &old.microcode.revision_hex,
        &new.microcode.revision_hex,
    );
    d.compare(
        "CPU",
        "microcode_risk",
        old.microcode.risk_level,
        new.microcode.risk_level,
    );
    d.compare("CPU", "diagnostic_config", &old.config, &new.config);
    d.compare("CPU", "passed", old.overall_passed, new.overall_passed);
    d.compare("CPU", "stop_reason", &old.stop_reason, &new.stop_reason);
    d.compare(
        "CPU",
        "completed_loops",
        old.completed_loops,
        new.completed_loops,
    );
    d.compare(
        "CPU",
        "whea_available",
        old.whea_available,
        new.whea_available,
    );
    d.compare("CPU", "anomalies", old.anomalies.len(), new.anomalies.len());
    if old.topology.processor_name != new.topology.processor_name
        || old.topology.cpuid_signature != new.topology.cpuid_signature
    {
        return changes.0;
    }
    if let (Some(x), Some(y)) = (old.peak_pkg_temp_c, new.peak_pkg_temp_c) {
        d.compare("CPU", "peak_pkg_temp_c", x, y);
    }
    // Ordinal numbers alone are not stable across a topology/firmware change.
    for (a, b) in pair(&old.core_results, &new.core_results, &[identity]) {
        let (Some(before), Some(after)) = (a, b) else {
            continue;
        };
        let (x, y) = (&old.core_results[before], &new.core_results[after]);
        let target = format!("CPU #{} APIC {:?}", y.core_index, y.apic_ids);
        d.compare(&target, "verdict", x.verdict, y.verdict);
        d.compare(
            &target,
            "verified_blocks",
            x.verified_blocks,
            y.verified_blocks,
        );
        d.compare(
            &target,
            "checksum_errors",
            x.checksum_errors,
            y.checksum_errors,
        );
        d.compare(
            &target,
            "exceptions",
            x.exceptions_caught,
            y.exceptions_caught,
        );
        if old.whea_available && new.whea_available {
            d.compare(&target, "whea_19", x.whea_19_count, y.whea_19_count);
            d.compare(&target, "whea_18", x.whea_18_count, y.whea_18_count);
        }
        d.compare(
            &target,
            "thermal_throttled",
            x.thermal_throttled,
            y.thermal_throttled,
        );
        if let (Some(a), Some(b)) = (x.peak_freq_mhz, y.peak_freq_mhz) {
            d.compare(&target, "peak_freq_mhz", a, b);
        }
        if let (Some(a), Some(b)) = (x.peak_perf_pct, y.peak_perf_pct) {
            d.compare(&target, "peak_perf_pct", a, b);
        }
        if let (Some(a), Some(b)) = (x.peak_ratio, y.peak_ratio) {
            d.compare(&target, "peak_ratio", a, b);
        }
    }
    changes.0
}

#[test]
fn matches_reordered_apic_sets_and_ignores_unknown_and_unmonitored_data() {
    let core = |ids| CoreDegradationResult {
        apic_ids: ids,
        ..Default::default()
    };
    let old = CpuDegradationReport {
        core_results: vec![core(vec![0, 1]), core(vec![u32::MAX])],
        ..Default::default()
    };
    let mut new = old.clone();
    new.core_results[0].apic_ids.reverse();
    new.core_results[0].checksum_errors = 1;
    new.core_results[0].whea_19_count = 2;
    new.core_results[0].peak_freq_mhz = Some(5100.);
    new.core_results[1].checksum_errors = 4;
    new.core_results.reverse();
    let changes = cpu_degradation(&old, &new);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].field, "checksum_errors");
    assert_eq!(changes[0].new, 1);
}
