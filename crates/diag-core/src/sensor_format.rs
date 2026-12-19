//! Shared text report for the Windows console and the Sensors clipboard.
use diag_model::{PawnioStatus, SensorSourceTier, UnifiedSensorTreeReport};
use std::fmt::Write;

fn clean(value: &str) -> String {
    value.replace(char::is_control, " ").replace('|', "¦")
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
                let value = if missing {
                    "N/A (needs PawnIO)".into()
                } else {
                    format(row.value)
                };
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
