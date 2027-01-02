//! Headless DX12 diagnostics. Only the final report goes to stdout.
use super::{Error, output::cell, settings};
use clap::{Args, Subcommand, ValueEnum};
use crossbeam_channel::RecvTimeoutError;
use diag_core::{DiagController, DiagEvent, PortablePaths, TaskHandle};
use diag_model::{
    AiGpuConfig, AiGpuDevice, AiGpuMode as Mode, AiGpuReport, AiGpuTripAction, PcieLinkInfo,
    Severity, TestCompletionVerdict as Verdict,
};
use diag_storage::ConsoleStop;
use std::{
    io::{self, IsTerminal, Write},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(super) enum Format {
    Table,
    Json,
}

#[derive(Clone, Copy, ValueEnum)]
enum Compute {
    Single,
    Pipeline,
    SyncBurst,
}

#[derive(Clone, Copy, ValueEnum)]
enum Trip {
    Abort,
    Cooldown,
}

#[derive(Args)]
pub(super) struct Selection {
    /// GPU numbers from list in pipeline order, e.g. 2,0. Integrated GPUs require explicit selection.
    #[arg(long, value_delimiter = ',', value_name = "N,...")]
    gpus: Vec<u32>,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

#[derive(Args)]
pub(super) struct Run {
    #[command(flatten)]
    selection: Selection,
    /// Single runs independent workloads on all selected GPUs. Defaults to the first discrete GPU.
    #[arg(long, value_enum, default_value = "single")]
    mode: Compute,
    /// Target percent. The allocator always reserves display headroom.
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..=100))]
    vram_pct: Option<u32>,
    /// FP16 workload share, clamped to 0–100. The remainder uses packed Int4.
    #[arg(long, allow_negative_numbers = true)]
    fp16_pct: Option<i64>,
    /// Override saved duration. Continuous operation requires an explicit 0. Ctrl+C stops.
    #[arg(long,value_parser=clap::value_parser!(u64).range(0..=86400))]
    duration_secs: Option<u64>,
    /// Enable core temperature guard (60–100 °C).
    #[arg(long)]
    max_core_temp: Option<f64>,
    /// Enable VRAM and hotspot guard (70–115 °C).
    #[arg(long)]
    max_vram_temp: Option<f64>,
    /// Enable per-GPU power guard (50–800 W).
    #[arg(long)]
    max_gpu_watts: Option<f64>,
    /// Enable aggregate power guard (100–2500 W). Requires readings from all GPUs.
    #[arg(long)]
    max_total_watts: Option<f64>,
    /// Cooldown applies only to temperature limits. Power trips always abort.
    #[arg(long, value_enum)]
    on_trip: Option<Trip>,
}

#[derive(Subcommand)]
pub(super) enum Action {
    /// List DX12 adapters, telemetry and precision support.
    List {
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
    /// Measure host and directional staged GPU copies. Defaults to all discrete GPUs.
    PcieMatrix {
        #[command(flatten)]
        selection: Selection,
        /// Copy size in MiB (1–256, reduced on smaller devices).
        #[arg(long,value_parser=clap::value_parser!(u32).range(1..=256))]
        size_mb: Option<u32>,
    },
    /// Run synthetic prefill and decode. No model files are required.
    Run(Run),
}

impl Run {
    fn apply(&self, c: &mut AiGpuConfig) {
        c.mode = match self.mode {
            Compute::Single => Mode::SingleOrIndependent,
            Compute::Pipeline => Mode::MultiGpuPipeline,
            Compute::SyncBurst => Mode::MultiGpuSyncBurst,
        };
        c.vram_pct = self.vram_pct.unwrap_or(c.vram_pct);
        c.fp16_ratio_pct = self
            .fp16_pct
            .unwrap_or(i64::from(c.fp16_ratio_pct))
            .clamp(0, 100) as u32;
        c.duration_secs = self.duration_secs.unwrap_or_else(|| {
            if c.duration_secs == 0 {
                AiGpuConfig::default().duration_secs
            } else {
                c.duration_secs
            }
        });
        for (input, enabled, limit) in [
            (
                self.max_core_temp,
                &mut c.core_enabled,
                &mut c.max_core_temp_c,
            ),
            (
                self.max_vram_temp,
                &mut c.vram_enabled,
                &mut c.max_vram_or_hotspot_temp_c,
            ),
            (
                self.max_gpu_watts,
                &mut c.per_gpu_enabled,
                &mut c.max_per_gpu_watts,
            ),
            (
                self.max_total_watts,
                &mut c.total_enabled,
                &mut c.max_total_gpu_watts,
            ),
        ] {
            if let Some(input) = input {
                *enabled = true;
                *limit = input;
            }
        }
        if let Some(trip) = self.on_trip {
            c.on_trip = match trip {
                Trip::Abort => AiGpuTripAction::AbortOnTrip,
                Trip::Cooldown => AiGpuTripAction::CooldownPause,
            };
        }
    }
}

fn select(
    mut inventory: Vec<AiGpuDevice>,
    indices: &[u32],
    mode: Mode,
) -> Result<Vec<AiGpuDevice>, Error> {
    let mut devices = Vec::new();
    if indices.is_empty() {
        let count = if mode == Mode::PcieMatrixOnly {
            usize::MAX
        } else {
            1
        };
        devices.extend(inventory.into_iter().filter(|d| d.discrete).take(count));
    } else {
        for &index in indices {
            let at = inventory
                .iter()
                .position(|d| d.gpu_index == index)
                .ok_or_else(|| Error::AiGpu(format!("Missing or duplicate GPU #{index}")))?;
            devices.push(inventory.swap_remove(at));
        }
    }
    if devices.is_empty() {
        return Err(Error::AiGpu(
            "No discrete DX12 GPU. Use ai-gpu list and select a GPU with --gpus".into(),
        ));
    }
    if matches!(mode, Mode::MultiGpuPipeline | Mode::MultiGpuSyncBurst) && devices.len() < 2 {
        return Err(Error::AiGpu(
            "Select at least two distinct GPUs with --gpus".into(),
        ));
    }
    Ok(devices)
}

fn text(s: &str) -> String {
    cell(s, false)
}

fn opt(x: Option<impl std::fmt::Display>) -> String {
    x.map_or_else(|| "-".into(), |n| n.to_string())
}

fn link(l: &PcieLinkInfo) -> String {
    format!(
        "Gen{} x{} (max Gen{} x{})",
        opt(l.current_gen),
        opt(l.current_width),
        opt(l.max_gen),
        opt(l.max_width)
    )
}

fn precision(d: &AiGpuDevice) -> String {
    if d.fp16 {
        text(&d.precision)
    } else {
        "FP32 simulation".into()
    }
}

fn inventory(out: &mut dyn Write, devices: &[AiGpuDevice]) -> io::Result<()> {
    writeln!(
        out,
        "GPU | DX12 adapter | LUID | BDF | Memory | PCIe | FP16 | Telemetry"
    )?;
    for d in devices {
        let t = &d.initial.telemetry;
        let kind = if d.discrete { "dedicated" } else { "shared" };
        writeln!(
            out,
            "#{} | {} | {} | {} | {} MiB {kind} | {} | {} | {:?}",
            d.gpu_index,
            text(&d.name),
            text(&d.luid),
            text(d.bdf.as_deref().unwrap_or("-")),
            d.vram_mib,
            link(&d.initial.link),
            precision(d),
            t.provider
        )?;
        writeln!(
            out,
            "  Core={} C  VRAM={} C  Hotspot={} C  Power={} W  Fan={}%  Clock={} MHz",
            opt(t.core_temp_c),
            opt(t.memory_junction_temp_c),
            opt(t.hotspot_temp_c),
            opt(t.power_watts),
            opt(t.fan_percent),
            opt(t.graphics_clock_mhz)
        )?;
    }
    Ok(())
}

fn table(out: &mut dyn Write, r: &AiGpuReport) -> io::Result<()> {
    let c = &r.config;
    writeln!(
        out,
        "DX12  {:?}  {}  {:.2} s  Errors={}  Warnings={}  WHEA17={}",
        c.mode,
        r.verdict
            .map_or_else(|| "Incomplete".into(), |v| format!("{v:?}")),
        r.elapsed_secs,
        r.error_count,
        r.warning_count,
        opt(r.whea17_delta)
    )?;
    writeln!(out, "{}", text(&r.status))?;
    if c.mode != Mode::PcieMatrixOnly {
        let pct = c.fp16_ratio_pct.min(100);
        writeln!(
            out,
            "Target VRAM={}%  FP16={pct}%  Int4={}%  Compute={:.2} s  Peak total={} W",
            c.vram_pct,
            100 - pct,
            r.compute_secs,
            opt(r.peak_total_watts)
        )?;
        if r.relay_ms.is_some() || r.max_sync_skew_ms.is_some() {
            writeln!(
                out,
                "Relay={} ms  Throughput={} GB/s  Max launch skew={} ms",
                opt(r.relay_ms),
                opt(r.relay_gbps),
                opt(r.max_sync_skew_ms)
            )?;
        }
    }
    for g in &r.gpus {
        writeln!(
            out,
            "#{} {}  {}  {}  {}",
            g.device.gpu_index,
            text(&g.device.name),
            text(&g.device.luid),
            precision(&g.device),
            text(&g.status)
        )?;
        if c.mode != Mode::PcieMatrixOnly {
            writeln!(
                out,
                "  {} MiB  {:.3} TFLOPS  {:.1} simulated tok/s  Rounds={}  FP16={}  Checks={}  SDC={}  Peak={} C / {} W",
                g.allocated_mib,
                g.tflops,
                g.tokens_per_sec,
                g.rounds,
                g.fp16_rounds,
                g.checks,
                g.sdc_error_count,
                opt(g.peak_temp_c),
                opt(g.peak_watts)
            )?;
        }
    }
    let rows = &r.matrix.rows;
    if !rows.is_empty() {
        writeln!(out, "GB/s   diagonal H2D / D2H   peers via host")?;
        write!(out, "From \u{2192} To")?;
        for row in rows {
            write!(out, " | GPU #{}", row.gpu_index)?;
        }
        writeln!(out, " | MiB | PCIe | Status")?;
        for (i, row) in rows.iter().enumerate() {
            write!(out, "GPU #{}", row.gpu_index)?;
            for j in 0..rows.len() {
                write!(out, " | {}", r.matrix.cell(i, j))?;
            }
            let severity = match row.severity {
                Severity::Info if row.h2d.is_some() && row.d2h.is_some() => "OK",
                Severity::Info => "-",
                Severity::Warn => "WARN",
                Severity::Fail => "ERR",
            };
            writeln!(
                out,
                " | {} | {} | {severity} {}",
                row.size_mib,
                link(&row.link),
                text(&row.reasons.join(", "))
            )?;
        }
    }
    for event in &r.events {
        writeln!(
            out,
            "{}  {:?}  GPU={}  {}",
            event.timestamp.to_rfc3339(),
            event.severity,
            opt(event.gpu_index),
            text(&event.message)
        )?;
    }
    Ok(())
}

fn json(out: &mut dyn Write, data: &impl serde::Serialize) -> Result<(), Error> {
    serde_json::to_writer_pretty(&mut *out, data)?;
    writeln!(out)?;
    Ok(())
}

fn finish(out: &mut dyn Write, format: Format, report: &AiGpuReport) -> Result<(), Error> {
    match format {
        Format::Table => table(out, report)?,
        Format::Json => json(out, report)?,
    }
    out.flush()?;
    match report.verdict {
        Some(Verdict::Passed | Verdict::CompletedWithWarnings) => Ok(()),
        Some(other) => Err(Error::AiGpu(format!("{other:?}"))),
        None => Err(Error::AiGpu("Incomplete report".into())),
    }
}

fn wait(task: TaskHandle, stop: &ConsoleStop, format: Format) -> Result<Box<AiGpuReport>, Error> {
    let progress = format == Format::Table && io::stderr().is_terminal();
    let mut last = Instant::now();
    let result = loop {
        if stop.requested() {
            task.cancel();
        }
        match task.events.recv_timeout(Duration::from_millis(50)) {
            Ok(DiagEvent::AiGpuReport(report)) => break Ok(report),
            Ok(DiagEvent::AiGpuProgress(p))
                if progress && last.elapsed() >= Duration::from_secs(5) =>
            {
                let _ = writeln!(
                    io::stderr().lock(),
                    "[{:.0}s] {}  {} W",
                    p.elapsed_secs,
                    text(&p.status),
                    opt(p.total_watts)
                );
                last = Instant::now();
            }
            Ok(DiagEvent::Failed(reason)) => break Err(Error::AiGpu(text(&reason))),
            Ok(DiagEvent::Done) | Err(RecvTimeoutError::Disconnected) => {
                break Err(Error::AiGpu("No final report".into()));
            }
            _ => {}
        }
    };
    let joined = task.join();
    let report = result?;
    joined?;
    Ok(report)
}

pub(super) fn run(action: Action, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let (config, selection) = match action {
        Action::List { format } => {
            let devices = diag_core::ai_gpu::list().map_err(Error::AiGpu)?;
            return match format {
                Format::Table => Ok(inventory(out, &devices)?),
                Format::Json => json(out, &devices),
            };
        }
        Action::Run(args) => {
            let mut config = settings(base)?;
            args.apply(&mut config.ai_gpu_test);
            (config, args.selection)
        }
        Action::PcieMatrix { selection, size_mb } => {
            let mut config = settings(base)?;
            let cfg = &mut config.ai_gpu_test;
            cfg.mode = Mode::PcieMatrixOnly;
            cfg.size_mb = size_mb.unwrap_or(cfg.size_mb);
            (config, selection)
        }
    };
    let cfg = config.ai_gpu_test.clone();
    cfg.validate().map_err(|e| Error::AiGpu(e.to_string()))?;
    let stop = ConsoleStop::install()?;
    let devices = select(
        diag_core::ai_gpu::list().map_err(Error::AiGpu)?,
        &selection.gpus,
        cfg.mode,
    )?;
    if stop.requested() {
        return Err(Error::AiGpu("Cancelled".into()));
    }
    let controller = DiagController::new(config, PortablePaths::new(base));
    let task = controller
        .start_ai_gpu(cfg, devices)
        .map_err(|e| Error::AiGpu(text(&e.to_string())))?;
    let report = wait(task, &stop, selection.format)?;
    finish(out, selection.format, &report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    fn parse(s: &str) -> Action {
        let cli = Cli::try_parse_from(
            ["diag-cli", "ai-gpu"]
                .into_iter()
                .chain(s.split_whitespace()),
        )
        .unwrap();
        let Command::AiGpu { action } = cli.command else {
            panic!("unexpected command")
        };
        action
    }

    #[test]
    fn commands_map_limits_and_bound_saved_continuous_duration() {
        assert!(matches!(
            parse("list --format json"),
            Action::List {
                format: Format::Json
            }
        ));
        assert!(matches!(
            parse("pcie-matrix --size-mb 128 --gpus 2,0"),
            Action::PcieMatrix {
                size_mb: Some(128),
                ..
            }
        ));
        let Action::Run(args) = parse(
            "run --mode sync-burst --gpus 2,0 --vram-pct 75 --fp16-pct -10 --max-core-temp 60 --max-vram-temp 72 --max-gpu-watts 350 --max-total-watts 650 --on-trip cooldown --format json",
        ) else {
            panic!()
        };
        let mut cfg = AiGpuConfig {
            duration_secs: 0,
            ..Default::default()
        };
        args.apply(&mut cfg);
        assert_eq!(cfg.mode, Mode::MultiGpuSyncBurst);
        assert_eq!(
            (cfg.duration_secs, cfg.vram_pct, cfg.fp16_ratio_pct),
            (180, 75, 0)
        );
        assert_eq!(cfg.on_trip, AiGpuTripAction::CooldownPause);
        assert!(cfg.total_enabled && cfg.per_gpu_enabled && cfg.core_enabled && cfg.vram_enabled);
        assert_eq!(
            (
                cfg.max_core_temp_c,
                cfg.max_vram_or_hotspot_temp_c,
                cfg.max_per_gpu_watts,
                cfg.max_total_gpu_watts
            ),
            (60., 72., 350., 650.)
        );
        assert_eq!(args.selection.gpus, [2, 0]);
        let Action::Run(args) =
            parse("run --mode pipeline --fp16-pct 110 --duration-secs 1 --max-core-temp NaN")
        else {
            panic!()
        };
        args.apply(&mut cfg);
        assert_eq!((cfg.duration_secs, cfg.fp16_ratio_pct), (1, 100));
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn explicit_selection_preserves_order_and_rejects_duplicate_or_missing_gpus() {
        let gpus = || {
            (0..3)
                .map(|gpu_index| AiGpuDevice {
                    gpu_index,
                    discrete: gpu_index > 0,
                    ..Default::default()
                })
                .collect()
        };
        let selected = select(gpus(), &[2, 0], Mode::MultiGpuPipeline).unwrap();
        assert_eq!((selected[0].gpu_index, selected[1].gpu_index), (2, 0));
        assert_eq!(
            select(gpus(), &[], Mode::SingleOrIndependent).unwrap()[0].gpu_index,
            1
        );
        assert_eq!(select(gpus(), &[], Mode::PcieMatrixOnly).unwrap().len(), 2);
        for ids in [&[1, 1][..], &[2, 8], &[0], &[]] {
            assert!(select(gpus(), ids, Mode::MultiGpuSyncBurst).is_err());
        }
    }

    #[test]
    fn trip_and_failure_write_valid_final_json_before_failure_exit() {
        for v in [
            Verdict::Passed,
            Verdict::CompletedWithWarnings,
            Verdict::AbortedByGuard,
            Verdict::Failed,
            Verdict::CancelledByUser,
        ] {
            let mut buf = Vec::new();
            let report = AiGpuReport {
                verdict: Some(v),
                ..Default::default()
            };
            let ok = finish(&mut buf, Format::Json, &report).is_ok();
            assert_eq!(
                ok,
                matches!(v, Verdict::Passed | Verdict::CompletedWithWarnings)
            );
            assert_eq!(serde_json::from_slice::<AiGpuReport>(&buf).unwrap(), report);
        }
    }
}
