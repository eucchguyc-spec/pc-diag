//! Focused commands do not start unrelated hardware collectors.
use crate::{Error, Format, output::cell};
use clap::{Args, ValueEnum};
use diag_model::{
    OverallReadiness, ReadinessStatus, TimelineConfig, TimelineKind, TimelineLane,
    UnifiedTimelineReport, ValorantReadinessReport,
    code_catalog::{self, CodeDefinition},
};
use serde::Serialize;
use std::{collections::BTreeMap, io::Write, path::Path};

fn lane(s: &str) -> Result<TimelineLane, String> {
    use TimelineLane::*;
    match s.trim().to_ascii_lowercase().as_str() {
        "boot" | "power" | "bootpower" => Ok(BootPower),
        "update" | "updates" | "updateservicing" => Ok(UpdateServicing),
        "driver" | "drivers" | "driverservice" => Ok(DriverService),
        "kernel" | "bsod" | "bsodkernel" => Ok(BsodKernel),
        "gpu" | "gpudisplay" => Ok(GpuDisplay),
        "disk" | "storage" | "storageio" => Ok(StorageIo),
        "whea" | "pcie" | "wheapcie" => Ok(WheaPcie),
        "app" | "appcrash" => Ok(AppCrash),
        "usb" | "pnp" | "usbpnp" => Ok(UsbPnp),
        _ => Err("lane = boot,update,driver,bsod,gpu,storage,whea,app,usb".into()),
    }
}

#[derive(Args)]
pub(super) struct TimelineArgs {
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..))]
    days: Option<u32>,
    /// Hide routine activity, retaining errors and warnings.
    #[arg(long)]
    errors_only: bool,
    /// Comma-separated boot,update,driver,bsod,gpu,storage,whea,app,usb.
    #[arg(long,value_delimiter=',',value_parser=lane)]
    lanes: Vec<TimelineLane>,
    /// Exact event ID from timeline JSON. The anchor may be outside the selected lanes.
    #[arg(long)]
    anchor: Option<String>,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

#[cfg(windows)]
pub(super) fn timeline(opts: TimelineArgs, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let config = crate::settings(base)?;
    let days = opts.days.unwrap_or(config.events.lookback_days);
    let cfg = &config.timeline;
    let (events, activity) = std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("diag-activity".into())
            .spawn_scoped(scope, || diag_events::collect_activity(days, cfg))?;
        let events = diag_events::scan_for_snapshot(days)?;
        Ok::<_, Error>((
            events,
            worker
                .join()
                .map_err(|_| std::io::Error::other("ActivityWorker"))?,
        ))
    })?;
    let report = diag_events::build_unified_timeline(days, cfg, activity, events.events.as_ref());
    write_timeline(report, cfg, &opts, out)
}

#[derive(Serialize)]
struct Filtered<'a> {
    #[serde(flatten)]
    report: &'a UnifiedTimelineReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    anchor_id: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    deltas: BTreeMap<&'a str, &'a str>,
}

fn write_timeline(
    mut report: UnifiedTimelineReport,
    cfg: &TimelineConfig,
    opts: &TimelineArgs,
    out: &mut dyn Write,
) -> Result<(), Error> {
    // Resolve T0 before filtering. Relative times stay stable when a lane is hidden.
    let mut deltas = Vec::new();
    if let Some(id) = &opts.anchor {
        deltas = diag_events::compute_anchor_deltas(&report.entries, id);
        if deltas.is_empty() {
            return Err(Error::Anchor);
        }
    }
    let mut keep = Vec::new();
    let mut index = 0;
    report.entries.retain(|entry| {
        let selected = (!opts.errors_only || entry.kind != TimelineKind::Activity)
            && (opts.lanes.is_empty() || opts.lanes.contains(&entry.lane));
        if selected && let Some(delta) = deltas.get(index) {
            keep.push(delta.as_str());
        }
        index += 1;
        selected
    });
    report.clusters = diag_events::compute_clusters(&report.entries, cfg.cluster_gap_secs);
    report.lane_counts.clear();
    for row in &report.entries {
        *report.lane_counts.entry(row.lane).or_default() += 1;
    }
    if opts.format == Format::Json {
        let result = Filtered {
            report: &report,
            anchor_id: opts.anchor.as_deref(),
            deltas: report
                .entries
                .iter()
                .map(|e| e.id.as_str())
                .zip(keep)
                .collect(),
        };
        serde_json::to_writer_pretty(&mut *out, &result)?;
        writeln!(out)?;
        return Ok(());
    }
    let md = opts.format == Format::Md;
    let (start, end) = if md { ("| ", " |") } else { ("", "") };
    let source_width = if md {
        0
    } else {
        report
            .entries
            .iter()
            .map(|e| e.source.chars().count())
            .max()
            .unwrap_or(6)
            .max(6)
    };
    let delta_width = if md {
        0
    } else {
        keep.iter().map(|s| s.len()).max().unwrap_or(5).max(5)
    };
    let tw = if md { 0 } else { 24 };
    let lw = if md { 0 } else { 15 };
    writeln!(
        out,
        "{start}{:<tw$} | {:>delta_width$} | {:<lw$} | {:<source_width$} | Summary{end}",
        "Timestamp", "Delta", "Lane", "Source"
    )?;
    if md {
        writeln!(out, "|---|---:|---|---|---|")?;
    }
    for (i, e) in report.entries.iter().enumerate() {
        let time = e
            .timestamp_utc
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let delta = keep.get(i).copied().unwrap_or("—");
        let lane = format!("{:?}", e.lane);
        writeln!(
            out,
            "{start}{time:<tw$} | {delta:>delta_width$} | {lane:<lw$} | {:<source_width$} | {}{end}",
            cell(&e.source, md),
            cell(&e.summary, md)
        )?;
    }
    for warning in &report.channel_warnings {
        writeln!(out, "\nChannelWarning={}", cell(warning, md))?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum View {
    Table,
    Json,
}

fn hex(s: &str) -> Result<u64, String> {
    let s = s.trim();
    let value = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    if !value.is_empty()
        && value.bytes().all(|c| c.is_ascii_hexdigit())
        && let Ok(n) = u64::from_str_radix(value, 16)
    {
        return Ok(n);
    }
    Err("expected 64-bit hexadecimal value".into())
}

#[derive(Args)]
pub(super) struct LookupArgs {
    code: String,
    /// Hexadecimal P1 (or the bitmask, reason code, boot type or KP41 BugcheckCode).
    #[arg(long,value_parser=hex)]
    p1: Option<u64>,
    /// Hexadecimal P2 (KP41 PowerButtonTimestamp).
    #[arg(long,value_parser=hex)]
    p2: Option<u64>,
    /// Hexadecimal P3 (KP41 SleepInProgress).
    #[arg(long,value_parser=hex)]
    p3: Option<u64>,
    #[arg(long,value_parser=hex)]
    p4: Option<u64>,
    #[arg(long, value_enum, default_value = "table")]
    format: View,
    /// English technical descriptions.
    #[arg(long)]
    english: bool,
}

#[derive(Serialize)]
struct LookupRow {
    #[serde(flatten)]
    definition: CodeDefinition,
    parameters: BTreeMap<String, String>,
    decoded_params: Vec<CodeDefinition>,
}

pub(super) fn lookup(opts: LookupArgs, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let index = crate::rules::index(base);
    lookup_in(opts, &index, out)
}

fn lookup_in(
    opts: LookupArgs,
    index: &diag_model::KnownErrorsIndex,
    out: &mut dyn Write,
) -> Result<(), Error> {
    let mut result = Vec::new();
    let params = [opts.p1, opts.p2, opts.p3, opts.p4];
    let values: BTreeMap<_, _> = params
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.map(|n| (format!("p{}", i + 1), format!("0x{n:X}"))))
        .collect();
    let mut definitions = code_catalog::lookup_localized(&opts.code, opts.english);
    let mut context = values.clone();
    for (key, val) in ["BugcheckCode", "PowerButtonTimestamp", "SleepInProgress"]
        .into_iter()
        .zip(params)
    {
        if let Some(n) = val {
            context.insert(key.into(), n.to_string());
        }
    }
    if let Some(n) = opts.p1 {
        for key in [
            "ReasonCode",
            "BootType",
            "mask",
            "CriticalWarning",
            "ThrottleReasons",
        ] {
            context.insert(key.into(), format!("0x{n:X}"));
        }
    }
    if definitions.is_empty() && !values.is_empty() {
        definitions = code_catalog::decode_dynamic(&opts.code, &context, opts.english);
    }
    for definition in definitions {
        let decoded_params = if values.is_empty() {
            Vec::new()
        } else {
            code_catalog::decode_dynamic(definition.code, &context, opts.english)
        };
        result.push(LookupRow {
            definition,
            parameters: values.clone(),
            decoded_params,
        });
    }
    // Keep the localized catalog and all decoded parameters for known codes.
    // Supplement them only for changed or newly acquired rules.
    let query = diag_core::rule_query(&opts.code, None, &context);
    let supplement = index.find(&query).filter(|r| {
        result.is_empty() || diag_model::builtin_known_errors_index().find(&query) != Some(*r)
    });
    if opts.format == View::Json {
        let mut rows = serde_json::to_value(&result)?;
        if let Some(rule) = supplement {
            if let Some(row) = rows.get_mut(0) {
                row["known_rule"] = serde_json::to_value(rule)?;
            } else {
                rows = serde_json::json!([{
                    "code":opts.code, "symbol":rule.title,"spec":rule.spec,
                    "causes":rule.causes, "check_locations":[rule.check],
                    "parameters":values,"decoded_params":[],"known_rule":rule
                }]);
            }
        }
        serde_json::to_writer_pretty(&mut *out, &rows)?;
        writeln!(out)?;
    } else {
        if result.is_empty() && supplement.is_none() {
            writeln!(out, "UnknownCode={}", cell(&opts.code, false))?;
        }
        for row in result {
            write_definition(out, &row.definition)?;
            for (k, v) in &row.parameters {
                writeln!(out, "{k:14} {v}")?;
            }
            for decoded in row.decoded_params {
                writeln!(out, "Decoded Params")?;
                write_definition(out, &decoded)?;
            }
            writeln!(out)?;
        }
        if let Some(rule) = supplement {
            writeln!(
                out,
                "Rule v{}  {}  {}  {}",
                index.db_version(),
                cell(&opts.code, false),
                rule.title,
                rule.severity
            )?;
            writeln!(out, "{:<14} {}", "Spec", rule.spec)?;
            if !rule.causes.is_empty() {
                writeln!(out, "{:<14} {}", "Causes", rule.causes.join(" · "))?;
            }
            writeln!(out, "{:<14} {}", "Check", rule.check)?;
            if rule.needs_review {
                writeln!(out, "Source        {} (unreviewed)", rule.source)?;
            }
        }
    }
    Ok(())
}
fn write_definition(out: &mut dyn Write, d: &CodeDefinition) -> Result<(), Error> {
    for (heading, value) in [
        ("Code", d.code),
        ("Symbol", d.symbol),
        ("Subsystem", d.subsystem),
        ("Spec", d.spec),
    ] {
        writeln!(out, "{heading:14} {value}")?;
    }
    if let Some(spec) = d.param_spec {
        writeln!(out, "{:<14} {spec}", "Parameters")?;
    }
    for (heading, values) in [("Causes", d.causes), ("Check", d.check_locations)] {
        if !values.is_empty() {
            writeln!(out, "{heading:14} {}", values.join(" · "))?;
        }
    }
    Ok(())
}

#[derive(Args)]
pub(super) struct ReadinessArgs {
    #[arg(long, value_enum, default_value = "table")]
    format: View,
    /// Observe service and process changes once per second. Never starts the game or a driver.
    #[arg(long, value_name="SECONDS",value_parser=clap::value_parser!(u32).range(1..=600))]
    watch: Option<u32>,
}
mod valorant;
#[cfg(windows)]
pub(super) fn readiness(opts: ReadinessArgs, out: &mut dyn Write) -> Result<(), Error> {
    let report = diag_platform::collect_readiness();
    if let Some(seconds) = opts.watch {
        return valorant::observe(&report, seconds, opts.format, out);
    }
    write_readiness(&report, opts.format, out)
}
fn readiness_json(r: &ValorantReadinessReport) -> Result<serde_json::Value, Error> {
    let mut doc = serde_json::to_value(r)?;
    doc["launch_observation"] = serde_json::to_value(r.launch_observation())?;
    doc["launch_summary"] = r.launch_summary(false).into();
    doc["vanguard_condition"] = serde_json::to_value(r.vanguard_services.condition())?;
    doc["overall_scope"] = "platform_preflight".into();
    doc["related_codes_are_references"] = true.into();
    for (check, row) in r
        .checks
        .iter()
        .zip(doc["checks"].as_array_mut().into_iter().flatten())
    {
        if matches!(check.status, ReadinessStatus::Fail | ReadinessStatus::Warn)
            && let Some(guide) = r.guide_for(check, false)
        {
            row["spec"] = guide.spec.into();
            row["causes"] = serde_json::to_value(guide.causes)?;
            row["check_locations"] = serde_json::to_value(guide.check_locations)?;
        }
    }
    Ok(doc)
}

fn write_readiness(
    r: &ValorantReadinessReport,
    format: View,
    out: &mut dyn Write,
) -> Result<(), Error> {
    if format == View::Json {
        serde_json::to_writer_pretty(&mut *out, &readiness_json(r)?)?;
        writeln!(out)?;
        return Ok(());
    }
    let verdict = match r.overall {
        OverallReadiness::Ready => "READY".into(),
        OverallReadiness::ReadyWithWarnings => format!(
            "READY WITH WARNINGS ({} Warning{})",
            r.warning_count,
            if r.warning_count == 1 { "" } else { "s" }
        ),
        OverallReadiness::NotReady => format!(
            "NOT READY ({} Blocker{})",
            r.blocker_count,
            if r.blocker_count == 1 { "" } else { "s" }
        ),
    };
    writeln!(out, "Launch evidence   {}", r.launch_summary(true))?;
    writeln!(out, "Platform checks   {verdict}")?;
    let code_width = r
        .checks
        .iter()
        .filter_map(|item| item.related_code.as_deref())
        .map(|code| code.chars().count())
        .fold(14, usize::max);
    writeln!(
        out,
        "{:<7} | {:<28} | {:<code_width$} | Observed",
        "State", "Check", "Reference code"
    )?;
    for item in &r.checks {
        let status = match item.status {
            ReadinessStatus::Pass => "PASS",
            ReadinessStatus::Fail => "FAIL",
            ReadinessStatus::Warn => "WARN",
            ReadinessStatus::Info => "INFO",
        };
        writeln!(
            out,
            "{status:<7} | {:<28} | {:<code_width$} | {}",
            cell(&item.label, false),
            cell(item.related_code.as_deref().unwrap_or("—"), false),
            cell(&item.observed_value, false)
        )?;
        if let Some(check) = &item.check_location {
            if let Some(guide) = r.guide_for(item, false) {
                writeln!(out, "         Spec    {}", guide.spec)?;
                writeln!(out, "         Causes  {}", guide.causes.join(" · "))?;
            }
            writeln!(out, "         Check   {}", cell(check, false))?;
        }
    }
    let v = &r.vanguard_services;
    writeln!(
        out,
        "vgk = {} / {}    vgc = {} / {}",
        cell(&v.vgk_status, false),
        cell(&v.vgk_start_type, false),
        cell(&v.vgc_status, false),
        cell(&v.vgc_start_type, false)
    )?;
    if let Some(sample) = &r.runtime {
        writeln!(out, "\nLaunch snapshot")?;
        for (label, value) in sample.rows(true) {
            writeln!(out, "{label:<28} | {}", cell(&value, false))?;
        }
        writeln!(
            out,
            "Reference codes describe possible restrictions. No in-game error was read."
        )?;
    }
    if let Some(h) = &r.hvci {
        writeln!(out, "\nHVCI evidence")?;
        for (label, value) in h.rows(false) {
            // Fixed labels contain ASCII, a middle dot and full-width Chinese.
            let cells = label
                .chars()
                .map(|ch| if ch.is_ascii() || ch == '·' { 1 } else { 2 })
                .sum::<usize>();
            let pad = 28usize.saturating_sub(cells);
            writeln!(out, "{label}{:pad$} | {}", "", cell(&value, false))?;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests;
