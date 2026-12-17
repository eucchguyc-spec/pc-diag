use crate::{Error, Format, hardware, output, settings, storage};
use clap::{Args, Subcommand, ValueEnum};
use crossbeam_channel::RecvTimeoutError;
use diag_core::{DiagController, DiagEvent, PortablePaths};
use diag_model::{
    HardwareNodeKind, SensorSourceTier, SessionReport, SystemSnapshot, UnifiedSensorTreeReport,
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Args)]
pub(super) struct Snapshot {
    /// Lookback days for event evidence, otherwise taken from config.toml.
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..))]
    days: Option<u32>,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
    /// Also save the complete JSON under data/snapshots.
    #[arg(long)]
    save: bool,
    /// Send the selected format to an executable-relative path.
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Subcommand)]
pub(super) enum Session {
    /// Record foreground or selected process metrics. Ctrl+C finalizes a partial recording.
    Record(Record),
}

#[derive(Copy, Clone, ValueEnum)]
enum RecordFormat {
    Table,
    Json,
}

#[derive(Args)]
pub(super) struct Record {
    /// Seconds of sampling, default 60.
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..))]
    duration: Option<u32>,
    /// Sampling interval from 100 to 500 ms, default 200.
    #[arg(long,value_parser=clap::value_parser!(u32).range(100..=500))]
    interval_ms: Option<u32>,
    /// Exact executable name. With no target, follow the foreground process.
    #[arg(long,conflicts_with="target_pid",value_parser=clap::builder::NonEmptyStringValueParser::new())]
    target_exe: Option<String>,
    /// Numeric process ID to sample instead of following the foreground.
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..))]
    target_pid: Option<u32>,
    /// Skip ETW trace creation. Keep PDH DPC and interrupt counters.
    #[arg(long)]
    no_etw: bool,
    #[arg(long, value_enum, default_value = "table")]
    format: RecordFormat,
    /// Omit samples from JSON stdout only.
    #[arg(long)]
    compact: bool,
    /// Save all samples, summary and spikes under data/sessions.
    #[arg(long)]
    save: bool,
}

fn save(paths: &PortablePaths, snapshot: &SystemSnapshot) -> Result<(), Error> {
    let (dir, prefix) = if snapshot.session.is_some() {
        (paths.sessions(), "session")
    } else {
        (paths.snapshots(), "snapshot")
    };
    let timestamp = snapshot.captured_at_utc.format("%Y%m%dT%H%M%S%.9fZ");
    let path = dir.join(format!("{prefix}-{timestamp}.json"));
    paths.save(&path, |w| output::write(w, snapshot, Format::Json))?;
    let _ = writeln!(
        std::io::stderr().lock(),
        "Saved={}",
        output::cell(&path.to_string_lossy(), false)
    );
    Ok(())
}

pub(super) fn snapshot(opts: Snapshot, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let paths = PortablePaths::new(base);
    let mut config = settings(base)?;
    if let Some(days) = opts.days {
        config.events.lookback_days = days;
    }
    let data = diag_core::collect_full_snapshot(&config, None)?;
    if opts.save {
        save(&paths, &data)?;
    }
    let render = |w: &mut dyn Write| -> Result<(), Error> {
        match opts.format {
            Format::Json => output::write(w, &data, Format::Json)?,
            Format::Md => diag_core::write_snapshot_markdown(w, &data)?,
            Format::Table => snapshot_table(w, &data)?,
        }
        Ok(())
    };
    match opts.out {
        Some(path) => paths.save(&path, render),
        None => render(out),
    }
}

fn snapshot_table(out: &mut dyn Write, s: &SystemSnapshot) -> Result<(), Error> {
    writeln!(out, "UTC={} Days={}", s.captured_at_utc, s.lookback_days)?;
    output::write(out, s, Format::Table)?;
    if let Some(r) = &s.timeline {
        writeln!(
            out,
            "Timeline   Entries={} Clusters={} ChannelWarnings={}",
            r.entries.len(),
            r.clusters.len(),
            r.channel_warnings.len()
        )?;
    }
    if let Some(r) = s
        .platform
        .as_ref()
        .and_then(|p| p.valorant_readiness.as_ref())
    {
        writeln!(
            out,
            "Valorant   {:?} Blockers={} Warnings={}",
            r.overall, r.blocker_count, r.warning_count
        )?;
    }
    if let Some(drives) = &s.storage {
        storage::display::list(out, drives)?;
    }
    if let Some(gpu) = &s.gpu {
        hardware::graphics(out, gpu)?;
    }
    if let Some(platform) = &s.platform {
        hardware::system(out, platform)?;
    }
    if let Some(devices) = &s.devices_drivers {
        writeln!(
            out,
            "[Devices] Present={} Problems={} Code28={} USB={} USB issues={} RecentEvents={} Complete={}",
            devices.total_devices,
            devices.problem_device_count,
            devices.missing_driver_count,
            devices.usb_device_count,
            devices.usb_error_count,
            devices.recent_usb_events.len(),
            devices.inventory_complete
        )?;
        for d in devices.devices.iter().filter(|d| d.is_abnormal()) {
            let kind = if d.usb_error() && !d.is_problem() {
                "USB issue".to_owned()
            } else {
                d.status_label()
            };
            writeln!(
                out,
                "  {} | {} | {} | {}",
                kind,
                output::cell(&d.friendly_name, false),
                output::cell(&d.instance_id, false),
                output::cell(
                    d.driver_file()
                        .or(d.driver_service.as_deref())
                        .unwrap_or("-"),
                    false
                )
            )?;
        }
    }
    if let Some(tree) = &s.sensor_tree {
        sensor_summary(out, tree)?;
    }
    if let Some(c) = &s.correlations {
        writeln!(
            out,
            "Drive | NVMe129 | Disk153 | Disk7/11/51 | NTFS55/137 | WHEA17 | UnsafeShutdowns | KP41"
        )?;
        for d in &c.drives {
            writeln!(
                out,
                "{} | {} | {} | {} | {} | {} | {} | {}",
                d.device_index,
                d.stornvme_129,
                d.disk_153,
                d.disk_7_11_51,
                d.ntfs_55_137,
                d.whea_17,
                d.smart_unsafe_shutdowns
                    .map_or_else(|| "-".into(), |v| v.to_string()),
                d.system_kp41_count
            )?;
        }
        writeln!(
            out,
            "GPU | VEN:DEV | LKE141/117/193 | Display4101 | DriverErrors | WHEA17"
        )?;
        for g in &c.gpus {
            writeln!(
                out,
                "{} | {:04X}:{:04X} | {} | {} | {} | {}",
                g.adapter_index,
                g.vendor_id,
                g.device_id,
                g.tdr_141_117_193,
                g.display_4101,
                g.driver_errors,
                g.whea_17_matched
            )?;
        }
    }
    for warning in &s.warnings {
        writeln!(out, "Warning={}", output::cell(warning, false))?;
    }
    Ok(())
}

// The full sensor table is available through 'sensors'. A snapshot should
// identify its CPU, coverage and warning rows without repeating all cores.
fn sensor_summary(out: &mut dyn Write, tree: &UnifiedSensorTreeReport) -> std::io::Result<()> {
    let cpu = tree
        .nodes
        .iter()
        .find(|n| n.kind == HardwareNodeKind::Cpu)
        .map(|n| output::cell(&n.name, false))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "-".into());
    let rows = tree
        .nodes
        .iter()
        .flat_map(|n| n.groups.iter().flat_map(|g| &g.rows).map(move |r| (n, r)));
    let total = rows.clone().count();
    let mut measured = 0;
    let mut alerts = Vec::new();
    for (node, row) in rows {
        if row.source_tier == SensorSourceTier::PawnIo && !tree.pawnio_status.is_active() {
            continue;
        }
        if row.value.is_some_and(f64::is_finite) {
            measured += 1;
            if row.is_alert {
                alerts.push((node, row));
            }
        }
    }
    writeln!(
        out,
        "[Sensors] CPU={cpu} | UTC={} | PawnIO={} | Available={measured}/{total} | Alerts={}",
        tree.sampled_at_utc,
        super::sensors::display(&tree.pawnio_status),
        alerts.len()
    )?;
    for (node, row) in alerts {
        writeln!(
            out,
            "  Alert | {} | {} | {}",
            output::cell(&node.name, false),
            output::cell(&row.label, false),
            output::cell(&row.format_value(row.value), false)
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn snapshot_table_shows_pnp_and_sensor_coverage_and_ignores_revoked_rows() {
    use diag_model::{
        DeviceEntry, DeviceHealthStatus, DevicesDriversReport, HardwareSensorNode, SensorGroup,
        SensorRow,
    };
    let mut snap = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, None);
    let mut inventory = DevicesDriversReport {
        devices: vec![DeviceEntry {
            friendly_name: "Input\nDevice".into(),
            status: DeviceHealthStatus::Problem {
                problem_code: 28,
                code_name: "CM_PROB_FAILED_INSTALL".into(),
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    inventory.summarize();
    snap.devices_drivers = Some(inventory);
    snap.sensor_tree = Some(UnifiedSensorTreeReport {
        nodes: vec![HardwareSensorNode {
            name: "Demo|CPU".into(),
            kind: HardwareNodeKind::Cpu,
            groups: vec![SensorGroup {
                rows: vec![
                    SensorRow {
                        label: "Load".into(),
                        value: Some(100.),
                        is_alert: true,
                        unit: "%".into(),
                        ..Default::default()
                    },
                    SensorRow {
                        label: "Package".into(),
                        value: Some(99.),
                        source_tier: SensorSourceTier::PawnIo,
                        is_alert: true,
                        ..Default::default()
                    },
                    SensorRow::default(),
                ],
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    });
    let mut buf = Vec::new();
    snapshot_table(&mut buf, &snap).unwrap();
    let table = String::from_utf8(buf).unwrap();
    for part in [
        "Present=1 Problems=1 Code28=1",
        "Code 28 | Input Device",
        "CPU=Demo¦CPU",
        "Available=1/3 | Alerts=1",
        "Load | 100 %",
    ] {
        assert!(table.contains(part), "{table}");
    }
    assert!(!table.contains("Package"));
}

pub(super) fn record(opts: Record, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let paths = PortablePaths::new(base);
    let settings = settings(base)?;
    let mut config = settings.session.config();
    if let Some(duration) = opts.duration {
        config.duration_secs = duration;
    }
    if let Some(interval) = opts.interval_ms {
        config.interval_ms = interval;
    }
    config.target_pid = opts.target_pid;
    config.target_exe = opts.target_exe;
    if opts.no_etw {
        config.enable_etw_present = false;
        config.enable_etw_dpc = false;
    }
    let controller = DiagController::new(settings, paths);
    let stop = diag_storage::ConsoleStop::install()?;
    let task = controller.start_session_record(config)?;
    let report = loop {
        if stop.requested() {
            task.cancel();
        }
        match task.events.recv_timeout(Duration::from_millis(20)) {
            Ok(DiagEvent::Session(report)) => break Some(*report),
            Err(RecvTimeoutError::Disconnected) | Ok(DiagEvent::Failed(_)) => break None,
            _ => {}
        }
    };
    task.join()?;
    let report = report.ok_or_else(|| std::io::Error::other("Session:NoReport"))?;
    let mut data = SystemSnapshot::new(report.ended_at_utc, 0, None);
    data.session = Some(report);
    if opts.save {
        save(controller.paths(), &data)?;
    }
    if let Some(r) = &mut data.session {
        if matches!(opts.format, RecordFormat::Table) {
            return session_table(out, r);
        }
        if opts.compact {
            r.samples.clear();
        }
    }
    output::write(out, &data, Format::Json)
}

fn session_table(out: &mut dyn Write, r: &SessionReport) -> Result<(), Error> {
    let s = &r.summary;
    let value = |v: Option<f64>| v.map_or_else(|| "-".into(), |v| format!("{v:.2}"));
    writeln!(
        out,
        "UTC={} .. {} Cancelled={} IntervalMs={}",
        r.started_at_utc, r.ended_at_utc, r.cancelled, r.config.interval_ms
    )?;
    let target = r
        .config
        .target_exe
        .clone()
        .or_else(|| r.config.target_pid.map(|pid| pid.to_string()))
        .unwrap_or_else(|| "Foreground".into());
    writeln!(
        out,
        "Target={} MissingSamples={}",
        output::cell(&target, false),
        r.samples.iter().filter(|s| s.target_missing).count()
    )?;
    writeln!(
        out,
        "ETW.Present={} ETW.DPC={} Samples={} Frames={} FPS={} 1%Low={} MaxFrameMs={} Spikes={}",
        r.etw_present_active,
        r.etw_dpc_active,
        s.sample_count,
        s.frame_count,
        value(s.fps_avg),
        value(s.fps_1_percent_low),
        value(s.max_frame_time_ms),
        s.spike_count
    )?;
    writeln!(
        out,
        "SilentTdrEvents={} StorageEvents={} Tags={}",
        s.silent_tdr_events.len(),
        s.session_storage_events.len(),
        serde_json::to_string(&s.tag_counts)?
    )?;
    for reason in &r.degraded_reasons {
        writeln!(out, "Degraded={}", output::cell(reason, false))?;
    }
    writeln!(out, "OffsetMs | UTC | Tags | TriggerMetrics")?;
    for spike in &r.spikes {
        writeln!(
            out,
            "{} | {} | {:?} | {}",
            spike.offset_ms,
            spike.timestamp_utc,
            spike.tags,
            output::cell(&serde_json::to_string(&spike.trigger_metrics)?, false)
        )?;
    }
    Ok(())
}
