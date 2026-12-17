//! Offline, self-contained snapshots. Only the fields used by the report cross
//! this boundary. A serial, source path or raw disk contents never belong here.
use crate::{Error, paths};
use chrono::Utc;
use diag_model::DriveStorageReport;
use diag_storage::Checkpoint;
use serde_json::{Value, json};
use std::{io::Write, path::Path};

fn drive(d: &DriveStorageReport) -> Value {
    // Represent wide counters as decimal strings so JS cannot round away bits.
    let nvme = d.nvme_smart.as_ref().map(|n| {
        json!({
            "critical_warning": n.critical_warning, "temperature_c": n.temperature_c,
            "spare": n.available_spare_pct, "threshold": n.available_spare_threshold_pct,
            "wear": n.percentage_used, "written": n.data_units_written.to_string(),
            "read": n.data_units_read.to_string(), "host_writes_tb": n.host_writes_tb,
            "power_on_hours": n.power_on_hours.map(|v|v.to_string()),
            "unsafe_shutdowns": n.unsafe_shutdowns.map(|v|v.to_string()),
            "media_errors": n.media_errors.to_string(),
            "error_count": n.error_info_log_entries.to_string(),
        })
    });
    let errors: Vec<_> = d
        .nvme_error_log
        .iter()
        .map(|e| {
            json!([
                e.error_count.to_string(),
                e.status,
                e.lba.to_string(),
                e.namespace_id
            ])
        })
        .collect();
    let test = d.self_test.as_ref().map(|t| {
        let mut value = json!(t);
        value["last_lba"] = json!(t.last_lba.map(|n| n.to_string()));
        value["last_power_on_hours"] = json!(t.last_power_on_hours.map(|n| n.to_string()));
        value
    });
    json!({
        "index": d.device_index, "model": d.model, "firmware": d.firmware,
        "kind": d.media_kind, "bytes": d.capacity_bytes.to_string(),
        "sector": d.sector_size, "link": d.pcie_link, "nvme": nvme, "ata": d.ata_smart,
        "test": test, "ssd": d.ssd_health, "hdd": d.hdd_health,
        "tags": d.tags, "warnings": d.warnings, "errors": errors
    })
}

// Imported captures may contain free-form strings from other versions.
// Keep only defined tags and valid physical byte ranges in shareable reports.
fn scan_warning(tag: &str, total: u64) -> &str {
    if matches!(
        tag,
        "BufferedFallback"
            | "TemperatureUnavailable"
            | "NoFullMiBSamples"
            | "VerificationCoverageChanged"
            | "VerificationHistoryUnavailable"
            | "VerificationTransientError"
            | "VerificationHistoryLimited"
    ) {
        return tag;
    }
    if let Some((a, b)) = tag
        .strip_prefix("BitmapFallback:")
        .and_then(|s| s.split_once('-'))
        && let (Ok(start), Ok(end)) = (a.parse::<u64>(), b.parse::<u64>())
        && start < end
        && end <= total
        && tag == format!("BitmapFallback:{start}-{end}")
    {
        return tag;
    }
    "UnknownCheckpointWarning"
}

fn surface(s: &Checkpoint) -> Value {
    // One digit per cell, preserving Suspect and Unscanned as distinct states.
    let cells: String = s
        .cells
        .iter()
        .map(|g| char::from(b'0' + *g as u8))
        .collect();
    let stats = s.summary(Path::new(""));
    let warnings: std::collections::BTreeSet<_> = s
        .warnings
        .iter()
        .map(|w| scan_warning(w, s.bytes_total))
        .collect();
    json!({
        "kind": s.media_kind, "columns": s.columns, "cells": cells, "stats": stats,
        "bytes": s.bytes_total.to_string(), "step": s.bytes_per_cell.to_string(),
        "samples": s.samples_seen.to_string(), "warnings": warnings
    })
}

fn render(out: &mut dyn Write, payload: &Value) -> Result<(), Error> {
    // Escape the script-data termination delimiter before embedding untrusted
    // model names and warning strings. The frontend also escapes interpolations.
    let data = serde_json::to_string(payload)?
        .replace('<', r"\u003c")
        .replace('>', r"\u003e")
        .replace('&', r"\u0026");
    for fragment in [
        include_str!("report/header.html"),
        include_str!("report/style.css"),
        include_str!("report/body.html"),
        &data,
        "</script><script>",
        include_str!("report/view.js"),
        "</script></body></html>\n",
    ] {
        out.write_all(fragment.as_bytes())?;
    }
    Ok(())
}

pub(super) fn export(
    base: &Path,
    input: Option<&Path>,
    path: Option<&Path>,
    stdout: &mut dyn Write,
) -> Result<(), Error> {
    let default = if input.is_some() {
        "data/snapshots/surface.html"
    } else {
        "data/snapshots/storage.html"
    };
    let output = path.unwrap_or_else(|| Path::new(default));
    if !output
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("html"))
    {
        return Err(Error::Path);
    }
    let mut payload = if let Some(path) = input {
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("bin"))
        {
            return Err(Error::Path);
        }
        let state =
            diag_storage::checkpoint::load(&base.join(path)).map_err(super::storage_error)?;
        json!({"surface":surface(&state)})
    } else {
        let reports = diag_storage::list().map_err(super::storage_error)?;
        json!({"drives":reports.iter().map(drive).collect::<Vec<_>>()})
    };
    let generated = chrono::DateTime::<Utc>::from(std::time::SystemTime::now());
    payload["generated"] = json!(generated.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    paths::save(base, output, |out| render(out, &payload))?;
    writeln!(
        stdout,
        "Report={}",
        crate::output::cell(&base.join(output).display().to_string(), false)
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::{CellGrade, NvmeSmartData};

    #[test]
    fn no_serial_or_executable_markup_and_counters_are_exact() {
        let report = DriveStorageReport {
            model: "</script><b>bad & data</b>".into(),
            serial: "PrivateIdentifier".into(),
            device_path: "SensitivePath".into(),
            nvme_smart: Some(NvmeSmartData {
                data_units_written: u128::MAX,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut data = Vec::new();
        render(&mut data, &json!({"drives":[drive(&report)]})).unwrap();
        let html = String::from_utf8(data).unwrap();
        assert!(!html.contains("PrivateIdentifier") && !html.contains("SensitivePath"));
        assert!(!html.contains("</script><b>"));
        assert!(html.contains(r"\u003c/script\u003e"));
        assert!(html.contains(&format!("\"{}\"", u128::MAX)));
    }

    #[test]
    fn scan_preserves_exact_ranges_and_pending_cells_without_identity() {
        let s = Checkpoint {
            cells: vec![CellGrade::Damaged, CellGrade::Suspect, CellGrade::Unscanned],
            serial: "SecretSerial".into(),
            bytes_total: (1u64 << 54) + 512,
            bytes_per_cell: 1u64 << 53,
            ..Default::default()
        };
        let payload = surface(&s);
        assert_eq!(payload["cells"], "680");
        assert_eq!(payload["bytes"], s.bytes_total.to_string());
        assert!(!payload.to_string().contains("SecretSerial"));
    }

    #[test]
    fn cannot_replace_checkpoint_or_read_an_arbitrary_extension() {
        let base = std::env::current_dir().unwrap();
        for (input, output) in [("test.bin", "test.bin"), ("config.toml", "out.html")] {
            assert!(matches!(
                export(
                    &base,
                    Some(Path::new(input)),
                    Some(Path::new(output)),
                    &mut Vec::new()
                ),
                Err(Error::Path)
            ));
        }
    }

    #[test]
    fn imported_warning_cannot_disclose_a_serial_or_source_path() {
        let state = Checkpoint {
            bytes_total: 4096,
            serial: "PRIVATEID".into(),
            warnings: vec![
                "TemperatureUnavailable".into(),
                "BitmapFallback:0-4096".into(),
                "BitmapFallback:0-PRIVATEID".into(),
                r"C:\PRIVATEID.bin".into(),
            ],
            ..Default::default()
        };
        let data = surface(&state);
        assert_eq!(
            data["warnings"],
            json!([
                "BitmapFallback:0-4096",
                "TemperatureUnavailable",
                "UnknownCheckpointWarning"
            ])
        );
        assert!(!data.to_string().contains("PRIVATEID"));
    }
}
