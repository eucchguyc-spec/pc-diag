//! Shared text report for the Windows console and the Sensors clipboard.
use diag_model::{
    DimmThermalStatus, PawnioStatus, SensorIssue, SensorRow, SensorSourceTier,
    UnifiedSensorTreeReport, WddmVoltageStatus as Voltage,
};
use std::fmt::Write;

fn clean(value: &str) -> String {
    value.replace(char::is_control, " ").replace('|', "¦")
}

/// Keep terms local to the interface that produced the evidence. A driver
/// declining a query cannot establish that a physical sensor is missing.
pub fn sensor_issue_label(issue: &SensorIssue, zh: bool) -> &'static str {
    use SensorIssue::*;
    let (cn, en) = match issue {
        RequiresElevation => ("需管理員權限", "Needs admin"),
        PawnIoInactive => ("需啟用 PawnIO", "Needs PawnIO"),
        AwaitingSample => ("等待取樣", "Awaiting sample"),
        InvalidReading => ("無效讀數", "Invalid value"),
        FanInput { raw_rpm: 0 | 65535 } => ("無轉速訊號", "No tach signal"),
        FanInput { .. } => ("轉速超界", "RPM out of range"),
        Dimm { probe } => match probe.status {
            DimmThermalStatus::NotAdvertised => ("未標示溫感", "No TSOD flag"),
            DimmThermalStatus::Advertised => ("探頭未確認", "Unverified TSOD"),
            DimmThermalStatus::Unrecognized => ("未識別探頭", "Unknown sensor"),
            DimmThermalStatus::Disabled => ("探頭停用", "Sensor disabled"),
            DimmThermalStatus::ReadFailed => ("讀取失敗", "Read failed"),
            DimmThermalStatus::InvalidValue => ("無效溫度", "Invalid temp"),
            _ => ("探頭未確認", "Unknown probe"),
        },
        GpuVoltage { status, .. } => match status {
            Voltage::QueryFailed => ("查詢失敗", "Query failed"),
            Voltage::ZeroReported => ("未回報電壓", "No voltage"),
            Voltage::OutOfRange => ("電壓超界", "Out of range"),
            _ => ("來源未確認", "No 3D source"),
        },
        GpuMemory { probe } => match probe.nvml_field_status.or(probe.nvml_query_status) {
            Some(3) => ("驅動未提供", "Not exposed"),
            Some(4) => ("權限不足", "Access denied"),
            Some(0) | None => ("未有顯存溫度", "No VRAM temp"),
            _ => ("查詢失敗", "Query failed"),
        },
        NvmeProbe { raw_kelvin: 0 } => ("未實作探頭", "Not implemented"),
        NvmeProbe { .. } => ("無效溫度", "Invalid temp"),
        AtaCounter { .. } => ("未取得計數", "No counter"),
        NoTelemetry => ("來源未回報", "No reading"),
    };
    if zh { cn } else { en }
}

pub fn sensor_issue_detail(issue: &SensorIssue, zh: bool) -> String {
    use SensorIssue::*;
    let lang = |cn, en| if zh { cn } else { en };
    match issue {
        FanInput { raw_rpm } => {
            let note = match raw_rpm {
                0 | 65535 => lang(
                    "無有效轉速。停轉、未接線或沒有回傳轉速均有可能。",
                    "No valid RPM. The fan may be stopped, disconnected or missing a tach signal.",
                ),
                _ => lang("超出有效轉速範圍。", "Outside the accepted RPM range."),
            };
            format!("Super I/O 0x{raw_rpm:04X} · {note}")
        }
        Dimm { probe } => {
            let note = match probe.status {
                DimmThermalStatus::NotAdvertised => lang(
                    "DDR4 SPD 第 14 位元組未標示溫度探頭。",
                    "DDR4 SPD byte 14 does not advertise a temperature sensor.",
                ),
                DimmThermalStatus::Advertised => lang(
                    "DDR4 SPD 標示有探頭，但未能確認其身份。",
                    "DDR4 SPD advertises a sensor but its identity could not be verified.",
                ),
                DimmThermalStatus::ReadFailed => lang(
                    "已識別探頭，讀取溫度失敗。",
                    "Sensor identified, temperature read failed.",
                ),
                DimmThermalStatus::Unknown => lang(
                    "未確認 SPD 溫感聲明或探頭身份，無法判定有否探頭。",
                    "Unconfirmed SPD flag and sensor identity. Sensor presence is unknown.",
                ),
                _ => sensor_issue_label(issue, zh),
            };
            let index_note = lang(
                "編號依匯流排位址排列，未必對應主板插槽。",
                "Index follows bus address and may differ from the slot label.",
            );
            let mut text = format!("{note} SMBus #{} · {index_note}", probe.index);
            if let (Some(maker), Some(id)) = (probe.tsod_manufacturer, probe.tsod_device) {
                let _ = write!(text, " TSOD 0x{maker:04X}/0x{id:04X}");
            } else if let (Some(header), Some(kind)) = (probe.spd_header, probe.spd_memory_type) {
                let _ = write!(text, " SPD 0x{header:04X} / 0x{kind:02X}");
            }
            text
        }
        GpuVoltage { status, raw_mv } => {
            let value = raw_mv.map(|n| format!(" · {n} mV")).unwrap_or_default();
            let note = lang("未取得有效 3D 引擎電壓。", "No valid 3D engine voltage.");
            format!("WDDM {status:?}{value} · {note}")
        }
        GpuMemory { probe } => {
            let code = |n: Option<i32>| match n {
                None => "—".to_string(),
                Some(3) => "3 (NOT_SUPPORTED)".to_string(),
                Some(4) => "4 (NO_PERMISSION)".to_string(),
                Some(n) => n.to_string(),
            };
            let note = lang("未取得有效顯存溫度", "No valid memory temperature");
            let query = code(probe.nvml_query_status);
            let field = code(probe.nvml_field_status);
            let thermal = code(probe.nvml_thermal_status);
            let targets = &probe.thermal_targets;
            format!(
                "NVML {note} · API {query} · field 82={field} · thermal {thermal} · targets {targets:?}"
            )
        }
        NvmeProbe { raw_kelvin: 0 } => lang(
            "NVMe 額外探頭回傳 0 K，表示該欄位未實作。綜合溫度獨立回報。",
            "NVMe reports 0 K for an unimplemented sensor. Composite temperature is separate.",
        )
        .into(),
        NvmeProbe { raw_kelvin } => {
            format!(
                "NVMe SMART {raw_kelvin} K · {}",
                sensor_issue_label(issue, zh)
            )
        }
        AtaCounter { statistics_error } => {
            let mut text = lang(
                "未取得可靠的 ATA 累計量，未換算廠商自訂單位。",
                "No reliable ATA total. Vendor-specific units were not assumed.",
            )
            .to_owned();
            if let Some(error) = statistics_error {
                let _ = write!(text, " {}", clean(error));
            }
            text
        }
        _ => sensor_issue_label(issue, zh).into(),
    }
}

pub(crate) fn current_text(row: &SensorRow, status: &PawnioStatus) -> String {
    if row.source_tier == SensorSourceTier::PawnIo && !status.is_active() {
        return if *status == PawnioStatus::RequiresElevation {
            "N/A (needs admin)".into()
        } else {
            "N/A (needs PawnIO)".into()
        };
    }
    if row.value.is_none()
        && let Some(issue) = &row.issue
    {
        return format!("N/A ({})", sensor_issue_detail(issue, false));
    }
    row.format_value(row.value)
}
pub(crate) fn state(s: &PawnioStatus) -> String {
    match s {
        PawnioStatus::BlockedByAntiCheat { detected } => {
            format!("BlockedByAntiCheat ({})", clean(&detected.join(" / ")))
        }
        PawnioStatus::LoadFailed { reason } => format!("LoadFailed ({})", clean(reason)),
        PawnioStatus::SignatureOrTrustError { reason } => {
            format!("SignatureOrTrustError ({})", clean(reason))
        }
        PawnioStatus::ActiveAttachedSystem {
            detected_version, ..
        } => format!("ActiveAttachedSystem v{}", clean(detected_version)),
        PawnioStatus::UnlistedModules { modules } => {
            format!("CustomModule ({} unlisted)", modules.len())
        }
        other => format!("{other:?}"),
    }
}

pub fn sensor_tree_text(report: &UnifiedSensorTreeReport) -> String {
    let mut text = String::new();
    let _ = writeln!(
        text,
        "{}  |  PawnIO  {}",
        report
            .sampled_at_utc
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        state(&report.pawnio_status)
    );
    let _ = writeln!(
        text,
        "{:<38} | {:>20} | {:>16} | {:>16}",
        "Hardware / Category / Sensor", "Value", "Min", "Max"
    );
    for node in &report.nodes {
        let name = clean(&node.name);
        let _ = write!(text, "[{:?}] {name}", node.kind);
        if let Some(sub) = &node.subtitle {
            let _ = write!(text, "  ({})", clean(sub));
        }
        text.push('\n');
        for group in &node.groups {
            let _ = writeln!(text, "  {}", group.category.label());
            for row in &group.rows {
                let missing = row.source_tier == SensorSourceTier::PawnIo
                    && !report.pawnio_status.is_active();
                let format = |v| clean(&row.format_value(if missing { None } else { v }));
                let value = clean(&current_text(row, &report.pawnio_status));
                let _ = writeln!(
                    text,
                    "   {}{:<33} | {:>20} | {:>16} | {:>16}",
                    if row.is_alert && !missing { "! " } else { "  " },
                    clean(&row.label),
                    value,
                    format(row.min),
                    format(row.max)
                );
            }
        }
    }
    text
}
