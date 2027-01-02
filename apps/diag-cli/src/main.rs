//! Portable front end for Windows diagnostics.

#![forbid(unsafe_code)]

mod activity;
#[cfg(windows)]
mod ai_gpu;
#[cfg(windows)]
mod cpu_diag;
#[cfg(windows)]
mod devices;
mod diff;
#[cfg(windows)]
mod hardware;
#[cfg(windows)]
mod network_ping;
#[cfg(windows)]
mod open_event;
mod output;
mod paths;
#[cfg(windows)]
mod pawnio;
#[cfg(windows)]
mod ram;
#[cfg(windows)]
mod rma;
mod rules;
#[cfg(windows)]
mod sensors;
#[cfg(windows)]
mod storage;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod unified;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod wireless;

use std::{
    env, fs,
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand, ValueEnum};
use diag_core::{AppConfig, PortablePaths};
use diag_model::{SCHEMA_VERSION, SystemSnapshot};
use thiserror::Error;

#[derive(Parser)]
#[command(name = "diag-cli", version)]
struct Cli {
    /// Request Windows consent for an interactive session in a separate window.
    #[arg(long, global = true, conflicts_with = "no_elevate")]
    elevate: bool,
    /// Run with the current token, including in automated scripts.
    #[arg(long, global = true)]
    no_elevate: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run local DirectX 12 inference simulations or measure PCIe throughput.
    #[cfg(windows)]
    AiGpu {
        #[command(subcommand)]
        action: ai_gpu::Action,
    },
    /// Inspect RMA disk eligibility, capture a Windows image or migrate a system.
    #[cfg(windows)]
    Rma {
        #[command(subcommand)]
        action: rma::Action,
    },
    /// Check, install or maintain the independent known-errors database.
    Rules {
        #[command(subcommand)]
        action: rules::Action,
    },
    /// Test a private Windows memory allocation with deterministic patterns.
    #[cfg(windows)]
    RamTest(ram::Args),
    /// Read an existing MemTest86 XML report offline.
    #[cfg(windows)]
    RamImport(ram::ImportArgs),
    /// Check, install or sign a portable release.
    #[cfg(windows)]
    Update {
        #[command(subcommand)]
        action: update::Action,
    },
    /// Present PnP devices, driver packages and seven days of USB/PnP evidence.
    #[cfg(windows)]
    Devices(devices::Args),
    /// Read-only Ethernet, Wi-Fi and Bluetooth diagnostics and IPv4 latency tests.
    #[cfg(windows)]
    #[command(visible_alias = "network")]
    Wireless {
        #[command(subcommand)]
        action: wireless::Action,
    },
    /// Pinned CPU diagnostics and live WHEA 19/18. Use --dry-run for a plan only.
    #[cfg(windows)]
    CpuDiag(cpu_diag::Args),
    /// Live CPU, memory, GPU and storage telemetry. PawnIO is optional.
    #[cfg(windows)]
    Sensors(sensors::Args),
    /// Inspect a system or portable PawnIO installation, or import modules offline.
    #[cfg(windows)]
    Pawnio {
        #[command(subcommand)]
        action: pawnio::Action,
    },
    /// Open a live Windows Event Viewer channel or a precise portable EVTX slice.
    #[cfg(windows)]
    OpenEvent(open_event::Args),
    /// Merge Windows activity and error evidence in UTC order.
    #[cfg(windows)]
    Timeline(activity::TimelineArgs),
    /// Search the offline code reference. Quote codes that include spaces.
    Lookup(activity::LookupArgs),
    /// Read-only platform and Vanguard service checks.
    #[cfg(windows)]
    Valorant(activity::ReadinessArgs),
    /// Capture events, hardware, PnP drivers, sensors and correlations.
    #[cfg(windows)]
    Snapshot(unified::Snapshot),
    /// Record a timed series of performance samples.
    #[cfg(windows)]
    Session {
        #[command(subcommand)]
        action: unified::Session,
    },
    /// Inspect graphics adapters and active display paths.
    #[cfg(windows)]
    Gpu(hardware::Output),
    /// Inspect firmware, memory, platform settings and PnP health.
    #[cfg(windows)]
    Platform {
        #[command(flatten)]
        output: hardware::Output,
        /// Include manually disabled devices (CM_PROB_DISABLED).
        #[arg(long)]
        include_disabled: bool,
        /// Also capture GPU telemetry and displays in the same snapshot.
        #[arg(long)]
        with_gpu: bool,
    },
    /// SMART, read-only surface scan, speed benchmark and short self-test.
    #[cfg(windows)]
    Storage {
        #[command(subcommand)]
        action: storage::Action,
    },
    /// Scan System, Minidump, LiveKernelReports and WER ReportArchive.
    Events {
        /// Lookback in whole days. Default 14 unless set in config.toml.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        days: Option<u32>,
        /// Output format. Default table unless set in config.toml.
        #[arg(long, value_enum)]
        format: Option<Format>,
        /// Retain the source XML in JSON records.
        #[arg(long)]
        include_raw_xml: bool,
        /// Output file under the executable directory. Defaults to stdout.
        #[arg(long, value_name = "PATH")]
        out: Option<PathBuf>,
    },
    /// Compare two JSON snapshots. Relative paths start at the executable directory.
    Diff {
        #[arg(value_name = "OLD.JSON")]
        old: PathBuf,
        #[arg(value_name = "NEW.JSON")]
        new: PathBuf,
        #[arg(long, value_enum, default_value = "json")]
        format: Format,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Format {
    Table,
    Json,
    Md,
}

fn settings(base: &Path) -> Result<AppConfig, Error> {
    AppConfig::load(&PortablePaths::new(base), false).map_err(|err| match err.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => config_error(&err),
        _ => Error::Io(err),
    })
}

fn config_error(err: &io::Error) -> Error {
    Error::Config(diag_core::config_error_detail(err))
}

#[derive(Debug, Error)]
enum Error {
    #[cfg(windows)]
    #[error("AiGpu={0}")]
    AiGpu(String),
    #[cfg(windows)]
    #[error("Ping={0}")]
    Ping(String),
    #[cfg(windows)]
    #[error("RMA={0}")]
    Rma(String),
    #[error("Rules={0}")]
    Rules(String),
    #[error("RAM={0}")]
    Ram(String),
    #[error("Update={0}")]
    Update(String),
    #[error("Io={:?} OsCode={:?}", .0.kind(), .0.raw_os_error())]
    Io(#[from] io::Error),
    #[error("AnchorNotFound")]
    Anchor,
    #[error("InvalidPath")]
    Path,
    #[error("InvalidConfig=config.toml{0}")]
    Config(String),
    #[error("Json={:?} Line={} Column={}", .0.classify(), .0.line(), .0.column())]
    Json(#[from] serde_json::Error),
    #[error("UnsupportedSchemaVersion={0}")]
    Schema(u32),
    #[error("InvalidUtf16Le")]
    Utf16,
    #[error(transparent)]
    Scan(#[from] diag_events::ScanError),
    #[cfg(windows)]
    #[error(transparent)]
    Jump(#[from] diag_core::native_jump::JumpError),
    #[cfg(windows)]
    #[error("Event export failed ({0})")]
    EventExport(#[from] diag_events::EventSliceError),
    #[cfg(windows)]
    #[error("Storage={0}")]
    Storage(String),
    #[cfg(windows)]
    #[error("Sensors={0}")]
    Sensors(String),
    #[cfg(windows)]
    #[error("CpuDiag={0}")]
    CpuDiag(String),
    #[cfg(windows)]
    #[error("{0}")]
    StorageJson(serde_json::Value),
}

fn read_snapshot(path: &Path) -> Result<SystemSnapshot, Error> {
    const LIMIT: u64 = 128 << 20;
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > LIMIT {
        return Err(Error::Path);
    }
    let mut input = BufReader::new(file.take(LIMIT + 1));
    // --out uses UTF-8. Windows PowerShell redirection may add a BOM
    // or write UTF-16LE. Keep normal UTF-8 captures streaming.
    let snapshot: SystemSnapshot = match input.fill_buf()? {
        [0xff, 0xfe, ..] => {
            input.consume(2);
            let mut bytes = Vec::new();
            input.read_to_end(&mut bytes)?;
            if bytes.len() as u64 + 2 > LIMIT {
                return Err(Error::Path);
            }
            let (words, tail) = bytes.as_chunks::<2>();
            if !tail.is_empty() {
                return Err(Error::Utf16);
            }
            let text = char::decode_utf16(words.iter().copied().map(u16::from_le_bytes))
                .collect::<Result<String, _>>()
                .map_err(|_| Error::Utf16)?;
            drop(bytes);
            serde_json::from_str(&text)?
        }
        bytes => {
            if bytes.starts_with(b"\xef\xbb\xbf") {
                input.consume(3);
            }
            let parsed = serde_json::from_reader(&mut input)?;
            if input.get_ref().limit() == 0 {
                return Err(Error::Path);
            }
            parsed
        }
    };
    if snapshot.schema_version != SCHEMA_VERSION {
        return Err(Error::Schema(snapshot.schema_version));
    }
    Ok(snapshot)
}

fn run(command: Command, base: &Path, stdout: &mut dyn Write) -> Result<(), Error> {
    match command {
        #[cfg(windows)]
        Command::AiGpu { action } => ai_gpu::run(action, base, stdout)?,
        #[cfg(windows)]
        Command::Rma { action } => rma::run(action, base, stdout)?,
        Command::Rules { action } => rules::run(action, base, stdout)?,
        #[cfg(windows)]
        Command::RamTest(args) => ram::test(args, base, stdout)?,
        #[cfg(windows)]
        Command::RamImport(args) => ram::import(args, base, stdout)?,
        #[cfg(windows)]
        Command::Update { action } => update::run(action, base, stdout)?,
        #[cfg(windows)]
        Command::Devices(opts) => devices::run(opts, base, stdout)?,
        #[cfg(windows)]
        Command::Wireless { action } => wireless::run(action, base, stdout)?,
        #[cfg(windows)]
        Command::CpuDiag(opts) => cpu_diag::run(opts, base, stdout)?,
        #[cfg(windows)]
        Command::Sensors(opts) => sensors::run(opts, base, stdout)?,
        #[cfg(windows)]
        Command::Pawnio { action } => pawnio::run(action, base, stdout)?,
        #[cfg(windows)]
        Command::OpenEvent(opts) => open_event::run(opts, stdout)?,
        Command::Lookup(opts) => activity::lookup(opts, base, stdout)?,
        #[cfg(windows)]
        Command::Timeline(opts) => activity::timeline(opts, base, stdout)?,
        #[cfg(windows)]
        Command::Valorant(opts) => activity::readiness(opts, stdout)?,
        #[cfg(windows)]
        Command::Snapshot(opts) => unified::snapshot(opts, base, stdout)?,
        #[cfg(windows)]
        Command::Session {
            action: unified::Session::Record(opts),
        } => unified::record(opts, base, stdout)?,
        #[cfg(windows)]
        Command::Gpu(output) => output.emit(base, stdout, &hardware::capture(None, true))?,
        #[cfg(windows)]
        Command::Platform {
            output,
            include_disabled,
            with_gpu,
        } => output.emit(
            base,
            stdout,
            &hardware::capture(Some(include_disabled), with_gpu),
        )?,
        #[cfg(windows)]
        Command::Storage { action } => storage::run(action, base, stdout)?,
        Command::Events {
            days,
            format,
            include_raw_xml,
            out,
        } => {
            let config = settings(base)?.events;
            let days = days.unwrap_or(config.lookback_days);
            let format = format
                .or_else(|| Format::from_str(config.format.as_deref()?, false).ok())
                .unwrap_or(Format::Table);
            let snapshot = diag_events::scan(days, include_raw_xml && format == Format::Json)?;
            if let Some(path) = out {
                paths::save(base, &path, |file| output::write(file, &snapshot, format))?;
            } else {
                output::write(stdout, &snapshot, format)?;
            }
        }
        Command::Diff { old, new, format } => {
            let old = read_snapshot(&base.join(old))?;
            let new = read_snapshot(&base.join(new))?;
            diff::write(stdout, &diag_core::diff_snapshots(&old, &new), format)?;
        }
    }
    stdout.flush()?;
    Ok(())
}

fn main() -> ExitCode {
    #[cfg(windows)]
    diag_core::worker_entry();
    if env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--post-update-cleanup")])
    {
        if let Ok(exe) = env::current_exe()
            && let Some(base) = exe.parent()
        {
            diag_updater::startup(base);
        }
        return ExitCode::SUCCESS;
    }
    let cli = Cli::parse();
    // Offline inspection and import must not touch executable update artifacts.
    let cleanup = match &cli.command {
        Command::Rules { .. } => false,
        #[cfg(windows)]
        Command::Pawnio { .. }
        | Command::AiGpu { .. }
        | Command::Valorant(_)
        | Command::Wireless { .. }
        | Command::Rma { .. } => false,
        _ => true,
    };
    if cleanup
        && let Ok(exe) = env::current_exe()
        && let Some(base) = exe.parent()
    {
        diag_updater::startup(base);
    }
    #[cfg(windows)]
    if cli.elevate && !cli.no_elevate && !diag_core::security::is_elevated() {
        use std::io::IsTerminal;
        if cfg!(test)
            || diag_core::security::automated()
            || !io::stdin().is_terminal()
            || !io::stdout().is_terminal()
        {
            eprintln!("Elevation=NonInteractive");
            return ExitCode::FAILURE;
        }
        let args: Vec<_> = env::args_os()
            .skip(1)
            .map(|arg| {
                if arg == "--elevate" {
                    "--no-elevate".into()
                } else {
                    arg
                }
            })
            .collect();
        return match diag_core::security::relaunch_elevated(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("Elevation={e}");
                ExitCode::FAILURE
            }
        };
    }
    let result = env::current_exe().map_err(Error::from).and_then(|exe| {
        let base = exe.parent().ok_or(Error::Path)?;
        run(cli.command, base, &mut BufWriter::new(io::stdout().lock()))
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(Error::Json(e)) if e.io_error_kind() == Some(io::ErrorKind::BrokenPipe) => {
            ExitCode::SUCCESS
        }
        Err(e) => {
            let _ = writeln!(io::stderr().lock(), "{e}");
            ExitCode::FAILURE
        }
    }
}
