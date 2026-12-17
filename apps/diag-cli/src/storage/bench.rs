use super::{ConsoleStop, Error, Format, json, settings};
use crate::output::cell;
use clap::ValueEnum;
use crossbeam_channel::RecvTimeoutError;
use diag_core::{DiagController, DiagEvent, PortablePaths};
use diag_model::{
    BenchConfig, BenchDataPattern, BenchMetric, BenchMode, BenchPreset, BenchProfileKind,
    DriveBenchmarkReport,
};
use std::{
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Ro,
    Rw,
}
#[derive(Clone, Copy, ValueEnum)]
enum Pattern {
    Random,
    Zero,
}
#[derive(Clone, Copy, ValueEnum)]
enum Preset {
    Default,
    Realworld,
}

fn profile(s: &str) -> Result<BenchProfileKind, String> {
    use BenchProfileKind::*;
    match s.to_ascii_lowercase().as_str() {
        "seq1mq8t1" => Ok(Seq1MQ8T1),
        "seq128kq32t1" => Ok(Seq128KQ32T1),
        "rnd4kq32t16" => Ok(Rnd4KQ32T16),
        "rnd4kq1t1" => Ok(Rnd4KQ1T1),
        "seq1mq1t1" => Ok(Seq1MQ1T1),
        _ => Err("expected seq1mq8t1, seq128kq32t1, rnd4kq32t16, rnd4kq1t1 or seq1mq1t1".into()),
    }
}

#[derive(clap::Args)]
pub(crate) struct Args {
    #[arg(long)]
    drive: u32,
    #[arg(long, value_enum, default_value = "ro")]
    mode: Mode,
    /// Mount root on the selected disk. Write tests use a new temporary file here.
    #[arg(long, required_if_eq("mode", "rw"), value_name = "ROOT")]
    volume: Option<String>,
    /// 256, 1024, 4096 or 8192 MiB per pass and direction.
    #[arg(long, default_value_t = 1024)]
    size_mib: u32,
    /// 1, 3 or 5 passes. Retain the fastest complete pass.
    #[arg(long, default_value_t = 5)]
    passes: u32,
    #[arg(long, value_enum, default_value = "default")]
    preset: Preset,
    /// Run only seq1mq8t1, seq128kq32t1, rnd4kq32t16, rnd4kq1t1 or realworld's seq1mq1t1.
    #[arg(long,value_parser=profile)]
    profile: Option<BenchProfileKind>,
    /// Write test data only. Raw reads never create a file.
    #[arg(long, value_enum, default_value = "random")]
    pattern: Pattern,
    #[arg(long, value_enum, default_value = "table")]
    pub(super) format: Format,
}

impl Args {
    pub(super) fn config(&self) -> Result<BenchConfig, Error> {
        let mode = match self.mode {
            Mode::Ro => BenchMode::ReadOnlyRaw,
            Mode::Rw => BenchMode::ReadWrite,
        };
        if mode == BenchMode::ReadOnlyRaw && self.volume.is_some() {
            return Err(Error::Storage("Bench:VolumeRequiresReadWrite".into()));
        }
        let cfg = BenchConfig {
            drive_index: self.drive,
            volume_root: self.volume.clone(),
            mode,
            data_pattern: match self.pattern {
                Pattern::Random => BenchDataPattern::RandomIncompressible,
                Pattern::Zero => BenchDataPattern::ZeroFill,
            },
            preset: match self.preset {
                Preset::Default => BenchPreset::DefaultCdm8,
                Preset::Realworld => BenchPreset::RealWorld,
            },
            test_size_mib: self.size_mib,
            passes: self.passes,
            single_profile: self.profile,
            temp_limit_c: None,
        };
        cfg.validate().map_err(|e| Error::Storage(e.to_string()))?;
        Ok(cfg)
    }
}

fn metric(data: Option<&BenchMetric>) -> String {
    data.map_or_else(
        || "—".into(),
        |m| {
            format!(
                "{:.2} ({:.0} / {:.2})",
                m.mb_per_sec, m.iops, m.latency_avg_us
            )
        },
    )
}

fn number(n: Option<impl std::fmt::Display>) -> String {
    n.map_or_else(|| "—".into(), |x| x.to_string())
}

pub(super) fn table(out: &mut dyn Write, r: &DriveBenchmarkReport) -> io::Result<()> {
    let cfg = &r.config;
    writeln!(
        out,
        "PhysicalDrive{}  {}  {:?}  {} MiB × {}  {:?}",
        cfg.drive_index,
        cell(&r.drive_model, false),
        cfg.mode,
        cfg.test_size_mib,
        cfg.passes,
        cfg.preset
    )?;
    if cfg.mode == BenchMode::ReadWrite {
        writeln!(
            out,
            "{}  {:?}",
            cell(cfg.volume_root.as_deref().unwrap_or_default(), false),
            cfg.data_pattern
        )?;
    }
    writeln!(
        out,
        "{:<18} | {:>32} | {:>32}",
        "Profile", "Read MB/s (IOPS / Avg µs)", "Write MB/s (IOPS / Avg µs)"
    )?;
    for row in &r.profiles {
        let profile = if row.actual_threads != row.profile.threads() {
            format!("{} T{}", row.profile.label(), row.actual_threads)
        } else {
            row.profile.label().to_owned()
        };
        writeln!(
            out,
            "{profile:<18} | {:>32} | {:>32}",
            metric(row.read.as_ref()),
            metric(row.write.as_ref())
        )?;
    }
    writeln!(
        out,
        "Temp: {} -> {} °C  Pauses: {}",
        number(r.start_temp_c),
        number(r.peak_temp_c),
        r.thermal_paused_count
    )?;
    if let Some(link) = &r.pcie_link {
        writeln!(
            out,
            "PCIe Link: Gen{} x{} / Gen{} x{}",
            number(link.current_gen),
            number(link.current_width),
            number(link.max_gen),
            number(link.max_width)
        )
    } else {
        writeln!(out, "PCIe Link: —")
    }
}

pub(super) fn run(args: Args, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let config = args.config()?;
    let controller = DiagController::new(settings(base)?, PortablePaths::new(base));
    let stop = ConsoleStop::install()?;
    let task = controller
        .start_drive_benchmark(config)
        .map_err(|e| Error::Storage(e.to_string()))?;
    let mut previous = None::<Instant>;
    let result = loop {
        if stop.requested() {
            task.cancel();
        }
        match task.events.recv_timeout(Duration::from_millis(50)) {
            Ok(DiagEvent::BenchProgress(p)) => {
                if previous.is_none_or(|t| t.elapsed() >= Duration::from_millis(300))
                    || p.progress_pct >= 100.
                {
                    let phase = p.profile.map_or("Prefill", BenchProfileKind::label);
                    let op = if p.cooling {
                        "Cooling"
                    } else if p.writing {
                        "Write"
                    } else {
                        "Read"
                    };
                    let _ = writeln!(
                        io::stderr().lock(),
                        "{phase} {op}  Pass {}/{}  {:.1}%  {:.2} MB/s  {} °C",
                        p.pass,
                        p.passes,
                        p.progress_pct,
                        p.mb_per_sec,
                        number(p.temperature_c)
                    );
                    previous = Some(Instant::now());
                }
            }
            Ok(DiagEvent::Benchmark(r)) => break Ok(r),
            Ok(DiagEvent::Failed(e)) => break Err(Error::Storage(cell(&e, false))),
            Ok(DiagEvent::Done) => break Err(Error::Storage("Bench:Cancelled".into())),
            Err(RecvTimeoutError::Disconnected) => {
                break Err(Error::Storage("Bench:WorkerStopped".into()));
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
        }
    };
    let joined = task.join();
    let report = result?;
    joined.map_err(|e| Error::Storage(e.to_string()))?;
    match args.format {
        Format::Table => table(out, &report)?,
        Format::Json => json(out, &report)?,
    }
    Ok(())
}
