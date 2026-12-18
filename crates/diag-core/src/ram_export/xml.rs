use super::*;

fn field(w: &mut dyn Write, key: &'static str, value: impl Display) -> io::Result<()> {
    writeln!(w, "<{key}>{}</{key}>", Esc(&value.to_string()))
}

fn optional(w: &mut dyn Write, key: &'static str, value: Option<impl Display>) -> io::Result<()> {
    if let Some(value) = value {
        field(w, key, value)?;
    }
    Ok(())
}

fn configuration(w: &mut dyn Write, r: &RamTestReport) -> io::Result<()> {
    let c = &r.config;
    writeln!(w, "<Configuration>")?;
    field(w, "Suite", suite_name(&c.suite))?;
    for p in c.patterns() {
        field(w, "EnabledPattern", p.as_str())?;
    }
    optional(w, "RequestedMiB", c.requested_mib)?;
    field(w, "Passes", c.passes)?;
    field(w, "Scheduling", format_args!("{:?}", c.scheduling))?;
    field(
        w,
        "CacheBypassMode",
        format_args!("{:?}", c.cache_bypass_mode),
    )?;
    field(w, "TryLargePages", c.try_large_pages)?;
    field(w, "BitFadeWaitSecs", c.bit_fade_wait_secs)?;
    field(w, "EnableRowHammer", c.enable_row_hammer)?;
    field(w, "MaxErrorCount", c.max_error_count)?;
    field(w, "ThermalWarnC", c.thermal_warn_c)?;
    field(w, "CheckpointEnabled", c.checkpoint_path.is_some())?;
    writeln!(w, "</Configuration>\n<Execution>")?;
    field(w, "AllocatedMiB", r.allocated_mib)?;
    field(w, "AllocationMode", &r.allocation_mode)?;
    field(w, "VirtualLockedMiB", r.virtual_locked_mib)?;
    field(w, "ThreadsUsed", r.threads_used)?;
    field(w, "SchedulingUsed", format_args!("{:?}", r.scheduling_used))?;
    for core in &r.core_types {
        field(w, "CoreType", core)?;
    }
    field(
        w,
        "CacheBypassUsed",
        format_args!("{:?}", r.cache_bypass_used),
    )?;
    field(w, "CacheLineSizeBytes", r.cache_line_size_bytes)?;
    field(w, "WritePrimitiveUsed", &r.write_primitive_used)?;
    field(w, "FlushPrimitiveUsed", &r.flush_primitive_used)?;
    field(w, "TotalFlushSecs", r.total_flush_secs)?;
    writeln!(w, "</Execution>")?;
    if let Some(snapshot) = &r.smbios_snapshot {
        writeln!(w, "<SMBIOS>")?;
        optional(w, "TotalCapacityMiB", snapshot.total_capacity_mib)?;
        field(w, "SlotCount", snapshot.slot_count)?;
        for d in &snapshot.sticks {
            writeln!(w, "<MemoryDevice>")?;
            field(w, "Populated", d.populated)?;
            optional(w, "DeviceLocator", d.device_locator.as_deref())?;
            optional(w, "CapacityMiB", d.capacity_mib)?;
            optional(w, "ConfiguredSpeedMTs", d.configured_speed_mts)?;
            optional(w, "ConfiguredVoltageMV", d.configured_voltage_mv)?;
            optional(w, "Manufacturer", d.manufacturer.as_deref())?;
            optional(w, "PartNumber", d.part_number.as_deref())?;
            writeln!(w, "</MemoryDevice>")?;
        }
        writeln!(w, "</SMBIOS>")?;
    }
    Ok(())
}

pub(super) fn render(w: &mut dyn Write, r: &RamTestReport) -> io::Result<()> {
    writeln!(
        w,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<RamTestReport source="pc-diag" schema="1">"#
    )?;
    field(w, "Result", r.result.as_str())?;
    field(w, "StartedAtUtc", r.started_at_utc.to_rfc3339())?;
    optional(w, "EndedAtUtc", r.ended_at_utc.map(|at| at.to_rfc3339()))?;
    field(w, "PassesCompleted", r.passes_completed)?;
    field(w, "PatternsCompleted", r.patterns_completed)?;
    configuration(w, r)?;
    writeln!(w, "<ErrorStatistics>")?;
    field(w, "TotalErrors", r.total_errors)?;
    field(w, "BitsInErrorMask", &r.bits_in_error_mask_hex)?;
    field(w, "Flip0To1Count", r.flip_0_to_1_count)?;
    field(w, "Flip1To0Count", r.flip_1_to_0_count)?;
    field(w, "L1SelfCheckFailures", r.l1_self_check_failures)?;
    optional(w, "WHEA19DeltaCount", r.whea19_delta_count)?;
    field(w, "SuspectedCpuOrImc", r.suspected_cpu_or_imc_flag)?;
    for (idx, n) in r.byte_lane_error_counts.iter().enumerate() {
        writeln!(w, r#"<ByteLane index="{idx}">{n}</ByteLane>"#)?;
    }
    for (idx, n) in r.bit_error_counts.iter().enumerate() {
        writeln!(w, r#"<Bit index="{idx}">{n}</Bit>"#)?;
    }
    writeln!(w, "</ErrorStatistics>\n<PatternStats>")?;
    for item in &r.per_pattern_stats {
        writeln!(w, "<Pattern>")?;
        field(w, "PatternId", item.pattern_id.as_str())?;
        field(w, "Runs", item.runs)?;
        field(w, "BytesProcessed", item.bytes_processed)?;
        field(w, "BandwidthGBps", item.bandwidth_gbps)?;
        field(w, "DurationSecs", item.duration_secs)?;
        field(w, "FlushSecs", item.flush_secs)?;
        field(w, "Errors", item.errors)?;
        field(w, "Note", pattern_note(item))?;
        writeln!(w, "</Pattern>")?;
    }
    writeln!(w, "</PatternStats>\n<ErrorSamples>")?;
    for e in r.error_samples.iter().take(100) {
        writeln!(w, "<ErrorSample>")?;
        field(w, "Pass", e.pass)?;
        field(w, "PatternId", e.pattern_id.as_str())?;
        field(w, "ByteOffset", e.byte_offset)?;
        optional(w, "OffsetDeltaFromPrev", e.offset_delta_from_prev)?;
        field(w, "ExpectedHex", &e.expected_hex)?;
        field(w, "ActualHex", &e.actual_hex)?;
        optional(w, "RereadHex", e.reread_hex.as_deref())?;
        field(w, "RereadClass", format_args!("{:?}", e.reread_class))?;
        field(w, "ProcessorGroup", e.processor_group)?;
        field(w, "LogicalProcessor", e.logical_processor)?;
        optional(w, "L1SelfCheckPassed", e.l1_self_check_passed)?;
        writeln!(w, "</ErrorSample>")?;
    }
    writeln!(w, "</ErrorSamples>\n<Temperatures>")?;
    for (name, t) in &r.latest_temperatures {
        writeln!(w, "<Sensor>")?;
        field(w, "Name", name)?;
        field(w, "TempC", t)?;
        writeln!(w, "</Sensor>")?;
    }
    writeln!(w, "</Temperatures>\n<Warnings>")?;
    for event in &r.thermal_warnings {
        writeln!(w, "<ThermalWarning>")?;
        field(w, "TimestampUtc", event.timestamp_utc.to_rfc3339())?;
        field(w, "SensorName", &event.sensor_name)?;
        field(w, "TempC", event.temp_c)?;
        field(w, "Message", &event.message)?;
        writeln!(w, "</ThermalWarning>")?;
    }
    for event in &r.watchdog_events {
        field(w, "WatchdogEvent", event)?;
    }
    for warning in &r.warnings {
        field(w, "Warning", warning)?;
    }
    writeln!(w, "</Warnings>")?;
    field(w, "Coverage", LIMITATION)?;
    field(w, "OnDieEcc", ECC)?;
    writeln!(w, "</RamTestReport>")
}
