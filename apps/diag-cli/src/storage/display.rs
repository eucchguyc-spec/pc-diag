use std::fmt::Display;
use std::io::{self, Write};

use crate::output::cell;
use diag_model::{DriveStorageReport, PcieLinkInfo, SelfTestRecord};

pub(super) fn number<T: Display>(n: Option<T>) -> String {
    n.map(|n| n.to_string()).unwrap_or_else(|| "-".into())
}

fn decimal(n: Option<f64>) -> String {
    n.map(|n| format!("{n:.3}")).unwrap_or_else(|| "-".into())
}

fn field(s: &str) -> String {
    if s.is_empty() {
        "-".into()
    } else {
        cell(s, false)
    }
}

fn optional_field(s: &Option<String>) -> String {
    field(s.as_deref().unwrap_or_default())
}

fn link(pcie: &Option<PcieLinkInfo>) -> String {
    let Some(p) = pcie else {
        return "-".into();
    };
    format!(
        "Gen{}x{}/Gen{}x{}",
        number(p.current_gen),
        number(p.current_width),
        number(p.max_gen),
        number(p.max_width)
    )
}

fn health(drive: &DriveStorageReport) -> String {
    if let Some(h) = &drive.ssd_health {
        format!("{} {:?}", h.health, h.grade)
    } else if let Some(h) = &drive.hdd_health {
        format!("{} {:?}", h.health, h.grade)
    } else {
        "-".into()
    }
}

fn smart(drive: &DriveStorageReport) -> String {
    if let Some(n) = &drive.nvme_smart {
        format!(
            "C={} Used%={} Spare%={} CW=0x{:02X} Media={}",
            number(n.temperature_c),
            number(n.percentage_used),
            number(n.available_spare_pct),
            n.critical_warning,
            n.media_errors
        )
    } else if let Some(a) = &drive.ata_smart {
        format!(
            "C={} 05={} C5={} C6={} C7={} 0A={}",
            number(a.temperature_c),
            number(a.reallocated_sectors),
            number(a.pending_sectors),
            number(a.uncorrectable_sectors),
            number(a.udma_crc_errors),
            number(a.spin_retry_count)
        )
    } else {
        "-".into()
    }
}

pub(crate) fn list(out: &mut dyn Write, drives: &[DriveStorageReport]) -> io::Result<()> {
    writeln!(
        out,
        "Drive | Model | Media | Bytes | PCIe Current/Max | SMART | Health | SelfTest | Tags"
    )?;
    for d in drives {
        let tags = d
            .tags
            .iter()
            .map(|tag| format!("{tag:?}"))
            .collect::<Vec<_>>()
            .join(",");
        writeln!(
            out,
            "{} | {} | {:?} | {} | {} | {} | {} | {} | {}",
            d.device_index,
            field(&d.model),
            d.media_kind,
            number((d.capacity_bytes > 0).then_some(d.capacity_bytes)),
            link(&d.pcie_link),
            smart(d),
            health(d),
            match &d.self_test {
                Some(test) if test.in_progress => match test.progress_pct {
                    Some(pct) => format!("InProgress {pct}%"),
                    None => "InProgress".into(),
                },
                Some(test) => field(&test.last_status),
                None => "-".into(),
            },
            field(&tags)
        )?;
    }
    for d in drives {
        for warning in &d.warnings {
            writeln!(out, "Drive={} Warning={}", d.device_index, field(warning))?;
        }
    }
    Ok(())
}

pub(super) fn self_test(out: &mut dyn Write, record: &SelfTestRecord) -> io::Result<()> {
    writeln!(
        out,
        "Supported={} InProgress={} LastStatus={} LastLBA={} LastPowerOnHours={}",
        record.supported,
        record.in_progress,
        field(&record.last_status),
        number(record.last_lba),
        number(record.last_power_on_hours)
    )?;
    if let Some(oacs) = record.nvme_oacs {
        write!(out, "OACS=0x{oacs:04X} ")?;
    }
    if record.in_progress {
        write!(out, "ProgressPct={} ", number(record.progress_pct))?;
    }
    writeln!(
        out,
        "LogReadable={} Source={} Error={}",
        number(record.log_readable),
        optional_field(&record.source),
        optional_field(&record.error)
    )
}

pub(super) fn details(out: &mut dyn Write, d: &DriveStorageReport) -> io::Result<()> {
    list(out, std::slice::from_ref(d))?;
    writeln!(
        out,
        "Path={} Serial={} Firmware={} SectorBytes={}",
        field(&d.device_path),
        field(&d.serial),
        field(&d.firmware),
        number((d.sector_size > 0).then_some(d.sector_size))
    )?;
    if let Some(n) = &d.nvme_smart {
        writeln!(
            out,
            "DataUnitsRead={} DataUnitsWritten={} HostWritesTB={} PowerOnHours={} UnsafeShutdowns={} SpareThreshold%={} ErrorInfoEntries={}",
            n.data_units_read,
            n.data_units_written,
            decimal(n.host_writes_tb),
            number(n.power_on_hours),
            number(n.unsafe_shutdowns),
            number(n.available_spare_threshold_pct),
            n.error_info_log_entries
        )?;
    }
    if !d.nvme_error_log.is_empty() {
        writeln!(out, "Count | SQID | CID | Status | Parameter | LBA | NSID")?;
        for entry in &d.nvme_error_log {
            writeln!(
                out,
                "{} | {} | {} | 0x{:04X} | 0x{:04X} | {} | {}",
                entry.error_count,
                entry.submission_queue_id,
                entry.command_id,
                entry.status,
                entry.parameter_error_location,
                entry.lba,
                entry.namespace_id
            )?;
        }
    }
    if let Some(a) = &d.ata_smart {
        writeln!(
            out,
            "SmartSource={} ThresholdSource={}",
            optional_field(&a.source),
            optional_field(&a.threshold_source)
        )?;
        writeln!(
            out,
            "PowerOnHours={} WearUsed%={} HostWritesTB={} HostReadsTB={}",
            number(a.power_on_hours),
            number(a.wear_level_used_pct),
            decimal(a.total_host_writes_tb),
            decimal(a.total_host_reads_tb)
        )?;
        if let Some(stats) = &a.device_statistics {
            writeln!(
                out,
                "DeviceStatistics={} LogicalSectorsRead={} LogicalSectorsWritten={} Error={}",
                optional_field(&stats.source),
                number(stats.logical_sectors_read),
                number(stats.logical_sectors_written),
                optional_field(&stats.error)
            )?;
        }
        writeln!(out, "ID | Raw | Normalized | Worst | Threshold")?;
        for (id, value) in &a.raw_attributes {
            writeln!(
                out,
                "{id:02X} | {value} | {} | {} | {}",
                number(a.normalized.get(id)),
                number(a.worst.get(id)),
                number(a.thresholds.get(id))
            )?;
        }
    }
    if !d.health_grade_note.is_empty() {
        writeln!(
            out,
            "SMARTBaseline={} ScanDeduction={} EventDeduction={} EventLimitApplied={} {}",
            number(d.smart_score_available.then_some(d.smart_health_score)),
            number(
                d.smart_score_available
                    .then_some(-i16::from(d.scan_health_penalty))
            ),
            number(
                d.linked_event_counts
                    .as_ref()
                    .map(|_| -i16::from(d.event_stability_penalty))
            ),
            d.event_penalty_capped,
            field(&d.health_grade_note)
        )?;
        for item in &d.score_breakdown {
            if item.category == "SMART" && item.delta == 0 {
                continue;
            }
            writeln!(
                out,
                "{} {} {:+}",
                field(&item.category),
                field(&item.reason),
                item.delta
            )?;
        }
    }
    if let Some(h) = &d.ssd_health {
        writeln!(
            out,
            "Wear={:.2} Integrity={:.2} Scan={:.2} Multiplier={:.2} ScanNotProbed={} RemainingDays={} Suppressed={} FirmwareUntrusted={}",
            h.wear_score,
            h.integrity,
            h.scan_score,
            h.multiplier,
            h.scan_not_probed,
            decimal(h.remaining_days),
            h.remaining_life_suppressed,
            h.firmware_untrusted
        )?;
    }
    if let Some(h) = &d.hdd_health {
        for (key, points) in &h.deductions {
            writeln!(out, "Deduction={} Points={points}", field(key))?;
        }
    }
    if let Some(test) = &d.self_test {
        self_test(out, test)?;
    }
    if let Some(s) = &d.scan {
        writeln!(
            out,
            "PendingCells={} SkippedCells={} SamplesSeen={} SamplesRetained={}",
            s.pending_cells, s.skipped_cells, s.samples_seen, s.samples_retained
        )?;
        writeln!(
            out,
            "Mode={:?} Status={:?} Unbuffered={} ElapsedMs={} Total={} Processed={} Scanned={} Cells={} BytesPerCell={}",
            s.mode,
            s.status,
            s.unbuffered,
            s.elapsed_ms,
            s.bytes_total,
            s.bytes_processed,
            s.bytes_scanned,
            s.cell_count,
            s.bytes_per_cell
        )?;
        writeln!(
            out,
            "P50ms={} P95ms={} CV={} SlowRatio={:.5} Slow={} Damaged={} ReadFailures={} ReverifiedFalsePositives={}",
            decimal(s.p50_ms),
            decimal(s.p95_ms),
            decimal(s.cv),
            s.slow_ratio,
            s.slow_cells,
            s.damaged_cells,
            s.read_failures,
            s.reverified_false_positives
        )?;
        writeln!(
            out,
            "PeakC={} ThermalEvents={} Checkpoint={}",
            number(s.peak_temp_c),
            s.thermal_throttle_events,
            field(&s.checkpoint_path)
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_visible_only_for_the_active_test() {
        for (active, pct, summary, detail) in [
            (true, Some(0), "InProgress 0%", "ProgressPct=0"),
            (true, Some(60), "InProgress 60%", "ProgressPct=60"),
            (true, None, "InProgress", "ProgressPct=-"),
            (false, None, "NoResult", ""),
        ] {
            let drive = DriveStorageReport {
                self_test: Some(SelfTestRecord {
                    supported: true,
                    in_progress: active,
                    progress_pct: pct,
                    last_status: "NoResult".into(),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let mut out = Vec::new();
            details(&mut out, &drive).unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.lines().nth(1).unwrap().contains(summary));
            assert_eq!(text.contains("ProgressPct="), active);
            assert!(text.contains(detail));
        }
    }
}
