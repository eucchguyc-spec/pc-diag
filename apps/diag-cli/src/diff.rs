use super::{Error, Format, output};
use diag_model::{EventSummaryCounts, SnapshotDiff};
use std::io::Write;

pub(super) fn write(out: &mut dyn Write, d: &SnapshotDiff, format: Format) -> Result<(), Error> {
    if format == Format::Json {
        serde_json::to_writer_pretty(&mut *out, d)?;
        writeln!(out)?;
        return Ok(());
    }
    let md = format == Format::Md;
    let cell = |v: &str| output::cell(v, md);
    writeln!(out, "| Module | Target | Field | Old | New |")?;
    if md {
        writeln!(out, "|---|---|---|---|---|")?;
    }
    if d.old_summary.is_some() || d.new_summary.is_some() {
        if let Some(c) = &d.event_scope {
            if c.old_days != c.new_days {
                writeln!(
                    out,
                    "| Events | Lookback | Different windows | {} d | {} d |",
                    c.old_days, c.new_days
                )?;
            }
            if c.old_partial || c.new_partial {
                let coverage = |partial| {
                    if partial {
                        "Partial"
                    } else {
                        "No errors reported"
                    }
                };
                writeln!(
                    out,
                    "| Events | Coverage | Check sources | {} | {} |",
                    coverage(c.old_partial),
                    coverage(c.new_partial)
                )?;
            }
            if c.old_capture_utc > c.new_capture_utc {
                writeln!(
                    out,
                    "| Events | Capture order | B precedes A | {} | {} |",
                    c.old_capture_utc, c.new_capture_utc
                )?;
            }
        }
        // The stored delta treats absent reports as empty for compatibility.
        // Human-readable output must distinguish an unavailable source from a
        // report that actually observed zero events.
        let count = |s: Option<u32>| s.map_or_else(|| "—".into(), |v| v.to_string());
        if d.old_summary.is_some() != d.new_summary.is_some() {
            let coverage = |s: &Option<EventSummaryCounts>| {
                if s.is_some() {
                    "Present"
                } else {
                    "Unavailable"
                }
            };
            writeln!(
                out,
                "| Events | Report | Availability | {} | {} |",
                coverage(&d.old_summary),
                coverage(&d.new_summary)
            )?;
        }
        for (category, delta) in &d.by_category_delta {
            if *delta != 0 {
                let current = |s: &Option<EventSummaryCounts>| {
                    count(
                        s.as_ref()
                            .and_then(|s| s.by_category.get(category).copied()),
                    )
                };
                writeln!(
                    out,
                    "| Events | {category:?} | Count | {} | {} |",
                    current(&d.old_summary),
                    current(&d.new_summary)
                )?;
            }
        }
        if d.normal_shutdown_delta != 0 {
            writeln!(
                out,
                "| Events | NormalShutdown | Count | {} | {} |",
                count(d.old_summary.as_ref().map(|s| s.normal_shutdown_count)),
                count(d.new_summary.as_ref().map(|s| s.normal_shutdown_count))
            )?;
        }
        for incident in d
            .new_incidents
            .iter()
            .filter(|_| d.old_summary.is_some() && d.new_summary.is_some())
        {
            let event_label = if d
                .event_scope
                .as_ref()
                .is_some_and(|c| incident.timestamp_utc <= c.old_capture_utc)
            {
                "Events (historical)"
            } else {
                "Events"
            };
            writeln!(
                out,
                "| {event_label} | {} | {:?} | — | {} |",
                cell(&incident.id),
                incident.category,
                cell(&incident.primary_code)
            )?;
        }
    }
    for (module, changes) in [
        ("Events", &d.event_changes),
        ("Storage", &d.storage_changes),
        ("GPU", &d.gpu_changes),
        ("Display", &d.display_changes),
        ("Platform", &d.platform_changes),
        ("Devices & drivers", &d.devices_changes),
        ("Sensors", &d.sensor_changes),
        ("CPU diagnostics", &d.cpu_degradation_changes),
        ("Valorant", &d.valorant_changes),
        ("Timeline", &d.timeline_changes),
        ("Session", &d.session_changes),
        ("Correlations", &d.correlation_changes),
    ] {
        for change in changes.iter().flatten() {
            writeln!(
                out,
                "| {module} | {} | {} | {} | {} |",
                cell(&change.target),
                cell(&change.field),
                cell(&change.old.to_string()),
                cell(&change.new.to_string())
            )?;
        }
    }
    Ok(())
}
