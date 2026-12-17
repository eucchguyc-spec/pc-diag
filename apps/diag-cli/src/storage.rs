//! All progress goes to stderr. Stdout always contains one complete result.
mod bench;
pub(super) mod display;
mod report;

use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use clap::{Subcommand, ValueEnum};
use diag_model::{ScanMode, SelfTestRecord};
use diag_storage::{Checkpoint, ConsoleStop};
use serde::Serialize;

use crate::{Error, paths, settings};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Format {
    Table,
    Json,
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Mode {
    Full,
    Allocated,
}

#[derive(Subcommand)]
pub(super) enum Action {
    /// Direct I/O speed test. Read-only unless --mode rw and --volume are set.
    Bench(bench::Args),
    /// Export an offline HTML snapshot. A .bin input skips device discovery.
    Report {
        #[arg(long, value_name = "SCAN.BIN")]
        checkpoint: Option<std::path::PathBuf>,
        /// Output beneath the executable directory (default: data/snapshots/).
        #[arg(long, value_name = "REPORT.HTML")]
        out: Option<std::path::PathBuf>,
    },
    /// Physical drives, negotiated PCIe link, SMART and health.
    List {
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
    /// Detailed SMART counters and error log for a PhysicalDrive index.
    Smart {
        #[arg(long)]
        drive: u32,
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
    /// Read-only surface scan. Ctrl+C checkpoints at a safe boundary.
    Scan {
        #[arg(long)]
        drive: u32,
        #[arg(long, value_enum)]
        mode: Mode,
        #[arg(long)]
        resume: bool,
        #[arg(long, value_name = "C", value_parser = clap::value_parser!(i32).range(1..=125))]
        temp_limit: Option<i32>,
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
    /// Read self-test status or explicitly start a short diagnostic.
    Selftest {
        #[arg(long)]
        drive: u32,
        #[arg(long)]
        start: bool,
        /// Poll every five seconds. Ctrl+C stops polling only.
        #[arg(long)]
        poll: bool,
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
}

fn json(out: &mut dyn Write, data: &impl Serialize) -> Result<(), Error> {
    serde_json::to_writer_pretty(&mut *out, data)?;
    writeln!(out)?;
    Ok(())
}

fn storage_error(err: io::Error) -> Error {
    if err.raw_os_error().is_none()
        && let Some(inner) = err.get_ref()
    {
        let tag = inner.to_string();
        // Failed self-test log queries carry both device and adapter error
        // codes. Retain those tags without passing through paths or free text.
        let log_error = tag.starts_with("NVMe:06:");
        if !tag.is_empty()
            && tag.chars().all(|ch| {
                ch.is_ascii_alphanumeric()
                    || matches!(ch, '_' | '-')
                    || (log_error && matches!(ch, ':' | ','))
            })
        {
            return Error::Storage(tag);
        }
    }
    Error::Io(err)
}

fn error_json(err: &Error) -> serde_json::Value {
    match err {
        Error::Io(e) => {
            serde_json::json!({"error":format!("{:?}", e.kind()),"os_code": e.raw_os_error()})
        }
        Error::Storage(tag) => serde_json::json!({"error":tag}),
        _ => serde_json::json!({"error":err.to_string()}),
    }
}

fn progress(state: &Checkpoint, temp: Option<i32>) {
    let percent = 100.0 * state.bytes_processed as f64 / state.bytes_total.max(1) as f64;
    let speed = state.bytes_scanned as f64 / 1_048_576.0 * 1000.0 / state.elapsed_ms.max(1) as f64;
    let pending = state
        .cells
        .iter()
        .filter(|&&cell| cell == diag_model::CellGrade::Suspect)
        .count();
    let _ = writeln!(
        io::stderr().lock(),
        "Status={:?} Main={percent:.2}% Scanned={} MiB/s={speed:.1} Pending={pending} TempC={} ThermalEvents={}",
        state.status,
        state.bytes_scanned,
        display::number(temp),
        state.thermal_events
    );
}

fn resolve_test(
    inspected: Option<SelfTestRecord>,
    start: bool,
    query: impl FnOnce(bool) -> io::Result<SelfTestRecord>,
) -> Result<SelfTestRecord, Error> {
    // A fresh inspection already contains both log status and error provenance.
    // Only the guarded device path may decide whether to issue a start.
    match (start, inspected) {
        (false, Some(status)) => Ok(status),
        _ => query(start).map_err(storage_error),
    }
}

fn self_test(index: u32, start: bool, poll: bool) -> Result<SelfTestRecord, Error> {
    let drive = diag_storage::inspect(index).map_err(storage_error)?;
    let interrupt = poll.then(ConsoleStop::install).transpose()?;
    let query = |start| {
        if start {
            let _lease = diag_core::DiagController::acquire_drive(drive.device_index)?;
            diag_storage::start_short_test(&drive)
        } else {
            diag_storage::self_test(index, drive.media_kind, false)
        }
    };
    let mut record = resolve_test(drive.self_test.clone(), start, query)?;
    if let Some(stop) = interrupt {
        while record.supported && record.in_progress && !stop.requested() {
            let _ = writeln!(
                io::stderr().lock(),
                "Drive={index} InProgress=true ProgressPct={}",
                display::number(record.progress_pct)
            );
            let since = Instant::now();
            while since.elapsed() < Duration::from_secs(5) {
                if stop.requested() {
                    return Ok(record);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            // Device numbers can be reused after removal. Never report a
            // replacement drive's result, or resend the start request.
            let current = diag_storage::inspect(index).map_err(storage_error)?;
            if current.serial != drive.serial
                || current.model != drive.model
                || current.capacity_bytes != drive.capacity_bytes
                || current.media_kind != drive.media_kind
                || current.sector_size != drive.sector_size
            {
                return Err(Error::Storage("DriveChanged".into()));
            }
            record = resolve_test(current.self_test, false, query)?;
        }
    }
    Ok(record)
}

pub(super) fn run(action: Action, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let format = match action {
        Action::Bench(ref args) => args.format,
        Action::Report { .. } => Format::Table,
        Action::List { format }
        | Action::Smart { format, .. }
        | Action::Scan { format, .. }
        | Action::Selftest { format, .. } => format,
    };
    let result = execute(action, base, out);
    if let Err(ref err) = result
        && matches!(format, Format::Json)
        && !matches!(err, Error::Io(e) if e.kind() == io::ErrorKind::BrokenPipe)
        && !matches!(err, Error::Json(_))
    {
        // Errors use stderr, with a nonzero exit status and no fabricated drive.
        return Err(Error::StorageJson(error_json(err)));
    }
    result
}

fn execute(action: Action, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    match action {
        Action::Bench(args) => bench::run(args, base, out)?,
        Action::Report {
            checkpoint,
            out: path,
        } => {
            report::export(base, checkpoint.as_deref(), path.as_deref(), out)?;
        }
        Action::List { format } => {
            let drives = diag_storage::list().map_err(storage_error)?;
            match format {
                Format::Json => json(out, &drives)?,
                Format::Table => display::list(out, &drives)?,
            }
        }
        Action::Smart { drive, format } => {
            let report = diag_storage::inspect(drive).map_err(storage_error)?;
            match format {
                Format::Json => json(out, &report)?,
                Format::Table => display::details(out, &report)?,
            }
        }
        Action::Scan {
            drive,
            mode,
            resume,
            temp_limit,
            format,
        } => {
            let mode = match mode {
                Mode::Full => ScanMode::Full,
                Mode::Allocated => ScanMode::AllocatedOnly,
            };
            let settings = settings(base)?.storage;
            let _lease = diag_core::DiagController::acquire_drive(drive)
                .map_err(|e| Error::Storage(e.to_string()))?;
            let file = paths::output_path(base, Path::new("data/scans/scan.bin"))?;
            let directory = file.parent().ok_or(Error::Path)?;
            let stop = ConsoleStop::install()?;
            let mut warning_count = 0;
            let report = diag_storage::scan_selected(
                diag_storage::ScanRequest {
                    index: drive,
                    expected: None,
                    mode,
                    resume,
                    timeout_ms: settings.block_timeout_ms,
                    cancelled: stop.flag(),
                },
                directory,
                |kind| Some(temp_limit.unwrap_or_else(|| settings.limit(kind))),
                |state, temp| {
                    for warning in state.warnings.iter().skip(warning_count) {
                        let _ = writeln!(
                            io::stderr().lock(),
                            "Warning={}",
                            crate::output::cell(warning, false)
                        );
                    }
                    warning_count = state.warnings.len();
                    progress(state, temp);
                    !stop.requested()
                },
            )
            .map_err(storage_error)?;
            match format {
                Format::Json => json(out, &report)?,
                Format::Table => display::details(out, &report)?,
            }
        }
        Action::Selftest {
            drive,
            start,
            poll,
            format,
        } => {
            let test = self_test(drive, start, poll)?;
            match format {
                Format::Json => json(out, &test)?,
                Format::Table => display::self_test(out, &test)?,
            }
        }
    }
    Ok(())
}
