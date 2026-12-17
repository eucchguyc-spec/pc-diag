use std::io::Write;

use chrono::SecondsFormat;
use diag_model::{DiagnosticTag, EventsReport, Incident, IncidentCategory, SystemSnapshot};

use crate::{Error, Format};

pub(super) fn write(
    out: &mut dyn Write,
    snapshot: &SystemSnapshot,
    format: Format,
) -> Result<(), Error> {
    match format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, snapshot)?;
            writeln!(out)?;
        }
        Format::Table | Format::Md => {
            if let Some(report) = &snapshot.events {
                table(out, report, format == Format::Md)?;
            }
        }
    }
    Ok(())
}

// Output cells can contain provider-supplied strings. Keep each row on one
// line, without terminal control sequences or extra Markdown columns.
pub(super) fn cell(value: &str, markdown: bool) -> String {
    let mut result = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            ch if ch.is_control()
                || matches!(ch,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' |
                    '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                ) =>
            {
                result.push(' ')
            }
            '|' if !markdown => result.push('¦'),
            '\\' | '|' | '<' | '>' | '*' | '_' | '[' | ']' | '~' | '\x60' if markdown => {
                result.push('\\');
                result.push(ch);
            }
            _ => result.push(ch),
        }
    }
    result
}

fn summary(out: &mut dyn Write, report: &EventsReport, md: bool) -> Result<(), Error> {
    // Tags overlap, e.g. a forced shutdown can also carry a GpuTdr tag.
    let mut counts = Vec::with_capacity(IncidentCategory::ALL.len() + 1);
    for category in IncidentCategory::ALL {
        let tag = DiagnosticTag::from(category);
        let count = report
            .incidents
            .iter()
            .filter(|i| i.tags.contains(&tag))
            .count();
        counts.push(format!("{tag:?}={count}"));
    }
    counts.push(format!(
        "NormalShutdown={}",
        report.summary.normal_shutdown_count
    ));
    if md {
        writeln!(out, "```text")?;
    }
    // A single eight-tag line wraps in a conventional 80-column console.
    for line in counts.chunks(4) {
        writeln!(out, "{}", line.join(" | "))?;
    }
    for path in &report.summary.permission_warnings {
        writeln!(out, "PermissionDenied={}", cell(path, false))?;
    }
    for error in &report.collection_errors {
        writeln!(out, "CollectionError={}", cell(error, false))?;
    }
    if md {
        writeln!(out, "```")?;
    }
    writeln!(out)?;
    Ok(())
}

fn columns(incident: &Incident, md: bool) -> [String; 3] {
    let timestamp = incident
        .timestamp_utc
        .to_rfc3339_opts(SecondsFormat::AutoSi, true);
    let mut code = cell(&incident.primary_code, md);
    if let Some(name) = &incident.bugcheck_name {
        code.push(' ');
        code.push_str(&cell(name, md));
    }
    [timestamp, format!("{:?}", incident.category), code]
}

fn table(out: &mut dyn Write, report: &EventsReport, md: bool) -> Result<(), Error> {
    summary(out, report, md)?;
    let headings = ["Timestamp", "Category", "Code"];
    let (edge, end) = if md { ("| ", " |") } else { ("", "") };
    // Only the first three columns contain ASCII labels. The last column
    // can have arbitrary Unicode names and never needs padding.
    let mut widths = [0; 3];
    if !md {
        widths = headings.map(str::len);
        for incident in &report.incidents {
            for (width, value) in widths.iter_mut().zip(columns(incident, false)) {
                *width = (*width).max(value.len());
            }
        }
    }
    let [tw, cw, kw] = widths;
    let [time, category, code] = headings;
    writeln!(
        out,
        "{edge}{time:tw$} | {category:cw$} | {code:kw$} | Device/File{end}"
    )?;
    if md {
        writeln!(out, "| --- | --- | --- | --- |")?;
    }
    for incident in &report.incidents {
        let [time, category, code] = columns(incident, md);
        let device = cell(incident.device_or_file.as_deref().unwrap_or(""), md);
        writeln!(
            out,
            "{edge}{time:tw$} | {category:cw$} | {code:kw$} | {device}{end}"
        )?;
    }
    Ok(())
}
