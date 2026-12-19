//! Explicit sensor sessions. No driver activation in the default configuration.
use super::{Error, output::cell, settings};
use clap::ValueEnum;
use diag_core::{DiagController, PortablePaths};
use diag_model::{PawnioStatus, UnifiedSensorTreeReport};
use diag_storage::ConsoleStop;
use std::{
    io::Write,
    path::Path,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Mode {
    Auto,
    On,
    Off,
}

impl Mode {
    fn enabled(self, startup: bool) -> bool {
        self == Self::On || (self == Self::Auto && startup)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Output {
    Table,
    Json,
}

#[derive(clap::Args)]
pub(super) struct Args {
    /// Verify all portable files without touching services or loading PawnIO.
    #[arg(long, conflicts_with_all=["pawnio","watch"])]
    check_files: bool,
    /// Off by default in the CLI. Auto follows kernel_sensors.auto_enable.
    #[arg(long, value_enum, default_value = "off")]
    pawnio: Mode,
    /// Watch for this many seconds. Ctrl+C closes the session.
    #[arg(long, value_name="SECS",value_parser=clap::value_parser!(u32).range(1..))]
    watch: Option<u32>,
    /// JSON is a single snapshot, or an array when watching.
    #[arg(long, value_enum, default_value = "table")]
    format: Output,
}

pub(super) fn display(status: &PawnioStatus) -> String {
    match status {
        PawnioStatus::BlockedByAntiCheat { detected } => format!(
            "BlockedByAntiCheat ({})",
            cell(&detected.join(" / "), false)
        ),
        PawnioStatus::LoadFailed { reason } => format!("LoadFailed ({})", cell(reason, false)),
        PawnioStatus::SignatureOrTrustError { reason } => {
            format!("SignatureOrTrustError ({})", cell(reason, false))
        }
        PawnioStatus::ActiveAttachedSystem {
            detected_version,
            dll_path,
        } => format!(
            "ActiveAttachedSystem v{detected_version} · {}",
            cell(&dll_path.to_string_lossy(), false)
        ),
        PawnioStatus::ReadyPortableLocal {
            version,
            modules_loaded,
            modules_total,
        } => format!("ReadyPortableLocal v{version} · {modules_loaded}/{modules_total}"),
        PawnioStatus::ReadySystem {
            version,
            modules_loaded,
            modules_total,
        } => format!("ReadySystem v{version} · {modules_loaded}/{modules_total}"),
        PawnioStatus::SystemDriverReadyMissingModules { missing_modules } => format!(
            "SystemDriverReadyMissingModules ({})",
            cell(&missing_modules.join(", "), false)
        ),
        PawnioStatus::MissingPortableModules { missing_modules } => format!(
            "MissingPortableModules ({})",
            cell(&missing_modules.join(", "), false)
        ),
        PawnioStatus::UnlistedModules { modules } => {
            let details = modules
                .iter()
                .map(|m| format!("{} {}", m.name, m.sha256))
                .collect::<Vec<_>>()
                .join(", ");
            format!("CustomModule ({})", cell(&details, false))
        }
        other => format!("{other:?}"),
    }
}

fn emit(
    out: &mut dyn Write,
    format: Output,
    array: bool,
    first: bool,
    report: &UnifiedSensorTreeReport,
) -> Result<(), Error> {
    match format {
        Output::Table => out.write_all(diag_core::sensor_tree_text(report).as_bytes())?,
        Output::Json => {
            if array && !first {
                out.write_all(b",")?;
            }
            serde_json::to_writer(&mut *out, report)?;
            writeln!(out)?;
        }
    }
    out.flush()?;
    Ok(())
}

fn collect(
    args: &Args,
    interval: Duration,
    ctrl: &DiagController,
    stop: &ConsoleStop,
    out: &mut dyn Write,
) -> Result<(), Error> {
    let budget = args.watch.map(|t| Duration::from_secs(t.into()));
    let mut first = true;
    let mut start = None;
    let mut next = Duration::ZERO;
    loop {
        let report = ctrl.poll_sensor_tree_now()?;
        // Initial device discovery and PDH priming precede the watch window.
        let origin = *start.get_or_insert_with(Instant::now);
        emit(out, args.format, budget.is_some(), first, &report)?;
        first = false;
        let Some(limit) = budget else {
            break;
        };
        next += interval;
        let elapsed = origin.elapsed();
        if next <= elapsed {
            next = elapsed + interval;
        }
        let until = next.min(limit);
        while !stop.requested() && origin.elapsed() < until {
            thread::sleep(
                until
                    .saturating_sub(origin.elapsed())
                    .min(Duration::from_millis(40)),
            );
        }
        if stop.requested() || origin.elapsed() >= limit {
            break;
        }
    }
    Ok(())
}

fn check_files(base: &Path, out: &mut dyn Write, format: Output) -> Result<(), Error> {
    use diag_platform::kernel_sensors::{PORTABLE_FILES, check_portable_files};
    let root = base.join("drivers/pawnio");
    let result = check_portable_files(base);
    let state = result.as_ref().map_or_else(display, |()| "Verified".into());
    let files = PORTABLE_FILES.map(|file| (file, root.join(file).is_file()));
    match format {
        Output::Table => {
            writeln!(out, "drivers/pawnio  {state}")?;
            for (name, found) in files {
                writeln!(
                    out,
                    "{name:<24} {}",
                    if !found {
                        "Missing"
                    } else if result.is_ok() {
                        "Verified"
                    } else {
                        "Present"
                    }
                )?;
            }
        }
        Output::Json => {
            let data = serde_json::json!({"status":state,"files":files.into_iter().collect::<std::collections::BTreeMap<_,_>>()});
            serde_json::to_writer(&mut *out, &data)?;
            writeln!(out)?;
        }
    }
    out.flush()?;
    if result.is_err() {
        return Err(Error::Sensors(state));
    }
    Ok(())
}

pub(super) fn run(args: Args, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    if args.check_files {
        return check_files(base, out, args.format);
    }
    let config = match settings(base) {
        Ok(c) => c,
        Err(_) if args.pawnio == Mode::Off => Default::default(),
        Err(e) => return Err(e),
    };
    let enabled = args.pawnio.enabled(config.kernel_sensors.auto_enable);
    let interval = Duration::from_millis(config.sensors.poll_interval_ms);
    let stop = ConsoleStop::install()?;
    let ctrl = DiagController::new(config, PortablePaths::new(base));
    let watch_json = args.format == Output::Json && args.watch.is_some();
    stream(out, watch_json, |out| {
        // Start only after output framing succeeded. A denied request is
        // diagnostic data and leaves user-mode measurements available.
        let active = enabled && ctrl.set_pawnio_enabled(true)?.is_active();
        if !active {
            return collect(&args, interval, &ctrl, &stop, out);
        }
        // A slow disk query or a blocked pipe must not prevent Ctrl+C from
        // requesting native teardown. Only the sensor owner touches SCM.
        thread::scope(|scope| -> Result<(), Error> {
            let (done, rx) = crossbeam_channel::bounded::<()>(1);
            let (controller, signal) = (&ctrl, &stop);
            let cleanup = thread::Builder::new()
                .name("diag-sensors-stop".into())
                .spawn_scoped(scope, move || {
                    while !signal.requested()
                        && matches!(
                            rx.recv_timeout(Duration::from_millis(40)),
                            Err(crossbeam_channel::RecvTimeoutError::Timeout)
                        )
                    {}
                    controller
                        .set_pawnio_enabled(false)
                        .map(|_| ())
                        .map_err(|e| Error::Sensors(e.to_string()))
                })?;
            let result = collect(&args, interval, &ctrl, &stop, out);
            drop(done);
            let closed = cleanup
                .join()
                .map_err(|_| Error::Sensors("ShutdownWorker".into()))?;
            closed.and(result)
        })
    })
}

// A collection or teardown error belongs on stderr. Close the JSON stream
// even when the first or a subsequent poll fails between complete samples.
fn stream(
    out: &mut dyn Write,
    array: bool,
    collect: impl FnOnce(&mut dyn Write) -> Result<(), Error>,
) -> Result<(), Error> {
    if !array {
        return collect(out);
    }
    out.write_all(b"[")?;
    let result = collect(out);
    let end = writeln!(out, "]").and_then(|()| out.flush());
    result.and(end.map_err(Error::Io))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;
    #[test]
    fn collection_and_cleanup_errors_keep_watched_json_parseable() {
        let report = UnifiedSensorTreeReport {
            pawnio_status: PawnioStatus::DriverFilesMissing,
            ..Default::default()
        };
        for n in 0..=2 {
            let mut out = vec![];
            let result = stream(&mut out, true, |out| {
                for i in 0..n {
                    emit(out, Output::Json, true, i == 0, &report)?;
                }
                Err(Error::Sensors("sample or stop failed".into()))
            });
            assert!(result.is_err());
            let rows = serde_json::from_slice::<Vec<UnifiedSensorTreeReport>>(&out).unwrap();
            assert_eq!(rows, vec![report.clone(); n]);
        }
        let mut out = vec![];
        stream(&mut out, false, |out| {
            emit(out, Output::Json, false, true, &report)
        })
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<UnifiedSensorTreeReport>(&out).unwrap(),
            report
        );
    }
    #[test]
    fn offline_file_check_is_mutually_exclusive_with_driver_controls() {
        assert!(Cli::try_parse_from(["diag-cli", "sensors", "--check-files"]).is_ok());
        assert!(
            Cli::try_parse_from(["diag-cli", "sensors", "--check-files", "--pawnio", "on"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from(["diag-cli", "sensors", "--check-files", "--watch", "5"]).is_err()
        );
    }
    #[test]
    fn explicit_off_never_opens_a_session_even_if_startup_enabled() {
        assert!(!Mode::Off.enabled(true));
        assert!(!Mode::Auto.enabled(false));
        assert!(Mode::Auto.enabled(true));
        assert!(Mode::On.enabled(false));
        let opts = Cli::try_parse_from([
            "diag-cli", "sensors", "--pawnio", "off", "--watch", "5", "--format", "json",
        ])
        .unwrap();
        let Command::Sensors(args) = opts.command else {
            panic!()
        };
        assert_eq!(args.pawnio, Mode::Off);
        assert_eq!(args.watch, Some(5));
        assert!(Cli::try_parse_from(["diag-cli", "sensors", "--watch", "0"]).is_err());
    }
    #[test]
    fn tree_table_includes_units_and_does_not_invent_missing_values() {
        use diag_model::{HardwareSensorNode, SensorGroup, SensorRow, SensorSourceTier};
        let tree = UnifiedSensorTreeReport {
            nodes: vec![HardwareSensorNode {
                name: "Test board".into(),
                groups: vec![SensorGroup {
                    rows: vec![
                        SensorRow {
                            label: "Fan #1".into(),
                            value: Some(912.),
                            min: Some(822.),
                            max: Some(1210.),
                            unit: "RPM".into(),
                            ..Default::default()
                        },
                        SensorRow {
                            label: "CPU Vcore".into(),
                            unit: "V".into(),
                            decimals: 3,
                            source_tier: SensorSourceTier::PawnIo,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = diag_core::sensor_tree_text(&tree);
        for part in [
            "Test board",
            "912 RPM",
            "822 RPM",
            "1210 RPM",
            "N/A (needs PawnIO)",
            "Min",
            "Max",
        ] {
            assert!(text.contains(part), "{text}");
        }
        assert!(!text.contains("0.000 V"));
        let line = text.lines().find(|line| line.contains("Fan #1")).unwrap();
        let header = text.lines().nth(1).unwrap();
        let bars = |v: &str| v.match_indices('|').map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!(bars(line), bars(header));
    }
}
