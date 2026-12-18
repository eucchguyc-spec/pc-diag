//! Explicit Windows user-mode memory test and offline UEFI report reader.
use super::{Error, output::cell, settings};
use clap::ValueEnum;
use crossbeam_channel::RecvTimeoutError;
use diag_core::{
    DiagController, DiagEvent, PortablePaths,
    ram_export::{export_ram_report_html, export_ram_report_xml},
};
use diag_model::{
    CacheBypassMode, CpuSchedulingMode, ImportedMemtest86Report, RamPatternId, RamSuitePreset,
    RamTestConfig, RamTestReport, RamTestResult,
};
use diag_storage::ConsoleStop;
use std::{
    io::{IsTerminal, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Table,
    Json,
}

#[derive(Clone, Copy, ValueEnum)]
enum Suite {
    Quick,
    Standard,
    Extended,
}
#[derive(Clone, Copy, ValueEnum)]
enum Cache {
    Auto,
    FlushAll,
    Off,
}

#[derive(clap::Args)]
pub(super) struct Args {
    /// Requested MiB. Default reserves 2048 MiB and uses at most 80% of free memory.
    #[arg(long,value_parser=clap::value_parser!(u64).range(1..))]
    mib: Option<u64>,
    #[arg(long, value_enum, default_value = "standard")]
    suite: Suite,
    #[arg(long,default_value_t=3,value_parser=clap::value_parser!(u32).range(1..=999))]
    passes: u32,
    /// Explicit worker count. The default selects workers automatically.
    #[arg(long,conflicts_with="p_cores_only",value_parser=clap::value_parser!(u32).range(1..))]
    threads: Option<u32>,
    /// Prefer performance cores on a hybrid processor.
    #[arg(long)]
    p_cores_only: bool,
    #[arg(long)]
    no_large_pages: bool,
    #[arg(long, value_enum, default_value = "auto")]
    cache_bypass: Cache,
    /// Seconds per idle interval of the extended BitFade test.
    #[arg(long, value_name = "SECONDS", default_value_t = 30)]
    bit_fade_wait: u64,
    /// Include a best-effort virtual-address simulation (non-bare-metal).
    #[arg(long)]
    enable_row_hammer: bool,
    /// Portable, atomically refreshed JSON summary relative to the EXE.
    #[arg(long, value_name = "FILE.json")]
    checkpoint: Option<PathBuf>,
    /// Self-contained HTML under the executable directory.
    #[arg(long, value_name = "FILE.html")]
    export_html: Option<PathBuf>,
    /// UTF-8 pc-diag XML under the executable directory.
    #[arg(long, value_name = "FILE.xml")]
    export_xml: Option<PathBuf>,
    /// Show the selected plan only. No allocation, test or report files.
    #[arg(long)]
    dry_run: bool,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

#[derive(clap::Args)]
pub(super) struct ImportArgs {
    /// Existing MemTest86 XML file, absolute or relative to the executable.
    #[arg(value_name = "XML_PATH")]
    xml_path: PathBuf,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

impl Args {
    fn config(&self) -> Result<RamTestConfig, Error> {
        let cfg = RamTestConfig {
            requested_mib: self.mib,
            suite: match self.suite {
                Suite::Quick => RamSuitePreset::Quick,
                Suite::Standard => RamSuitePreset::Standard,
                Suite::Extended => RamSuitePreset::Extended,
            },
            passes: self.passes,
            scheduling: match self.threads {
                Some(n) => CpuSchedulingMode::CustomCount(n),
                None if self.p_cores_only => CpuSchedulingMode::PCoresOnly,
                None => CpuSchedulingMode::AllCores,
            },
            cache_bypass_mode: match self.cache_bypass {
                Cache::Auto => CacheBypassMode::Auto,
                Cache::FlushAll => CacheBypassMode::FlushAll,
                Cache::Off => CacheBypassMode::Off,
            },
            try_large_pages: !self.no_large_pages,
            bit_fade_wait_secs: self.bit_fade_wait,
            enable_row_hammer: self.enable_row_hammer,
            checkpoint_path: self.checkpoint.clone(),
            ..Default::default()
        };
        cfg.validate().map_err(|e| Error::Ram(e.to_string()))?;
        for (path, extension) in [
            (self.export_html.as_deref(), "html"),
            (self.export_xml.as_deref(), "xml"),
            (self.checkpoint.as_deref(), "json"),
        ] {
            if let Some(path) = path
                && (!path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
                    || path.components().any(|part| part == Component::ParentDir))
            {
                return Err(Error::Path);
            }
        }
        Ok(cfg)
    }
}

fn printable(s: &str) -> String {
    cell(s, false)
}
fn val(n: Option<impl std::fmt::Display>) -> String {
    n.map_or_else(|| "-".to_owned(), |v| printable(&v.to_string()))
}

fn preview(out: &mut dyn Write, cfg: &RamTestConfig, format: Format) -> Result<(), Error> {
    let patterns = cfg.patterns();
    let caps = diag_core::cache_ops::CacheCaps::detect();
    match format {
        Format::Json => {
            serde_json::to_writer_pretty(
                &mut *out,
                &serde_json::json!({
                    "dry_run":true,"config":cfg,"patterns":patterns,
                    "cache_caps":{"line_size":caps.line_size,"has_flush":caps.has_flush,
                      "has_sse2":caps.has_sse2,"has_avx":caps.has_avx,"has_clflushopt":caps.has_clflushopt}
                }),
            )?;
            writeln!(out)?;
        }
        Format::Table => {
            writeln!(
                out,
                "RAM plan only  {:?}  Passes={}  RequestedMiB={}  CPU={:?}  Cache={:?}",
                cfg.suite,
                cfg.passes,
                cfg.requested_mib.map_or("auto".into(), |n| n.to_string()),
                cfg.scheduling,
                cfg.cache_bypass_mode
            )?;
            writeln!(
                out,
                "{} patterns  {}",
                patterns.len(),
                patterns
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
            writeln!(
                out,
                "Cache line={} B  AVX={}  SSE2={}  CLFLUSH={}  usable CLFLUSHOPT={}",
                caps.line_size, caps.has_avx, caps.has_sse2, caps.has_flush, caps.has_clflushopt
            )?;
            if cfg.enable_row_hammer {
                writeln!(
                    out,
                    "Best-effort virtual-address simulation (non-bare-metal)"
                )?;
            }
        }
    }
    Ok(())
}

fn table(out: &mut dyn Write, report: &RamTestReport) -> Result<(), Error> {
    let r = report;
    writeln!(
        out,
        "RAM {}  Passes={}/{}  Errors={}  Allocated={} MiB  {}  Locked={} MiB",
        r.result.as_str(),
        r.passes_completed,
        r.config.passes,
        r.total_errors,
        r.allocated_mib,
        r.allocation_mode,
        r.virtual_locked_mib
    )?;
    writeln!(
        out,
        "Started={}  Ended={}  CPU={:?}  Workers={}  {}",
        r.started_at_utc,
        val(r.ended_at_utc),
        r.scheduling_used,
        r.threads_used,
        r.core_types.join(", ")
    )?;
    writeln!(
        out,
        "Cache={:?}  {}  {}  {} B  Flush={:.3} s (sum across workers)",
        r.cache_bypass_used,
        r.write_primitive_used,
        r.flush_primitive_used,
        r.cache_line_size_bytes,
        r.total_flush_secs
    )?;
    if let Some(m) = &r.smbios_snapshot {
        writeln!(
            out,
            "SMBIOS  Slots={}  TotalMiB={}",
            m.slot_count,
            val(m.total_capacity_mib)
        )?;
        for slot in &m.sticks {
            writeln!(
                out,
                "  {}  {} MiB  {} MT/s  {} mV  {}  {}",
                val(slot.device_locator.as_deref()),
                val(slot.capacity_mib),
                val(slot.configured_speed_mts),
                val(slot.configured_voltage_mv),
                val(slot.manufacturer.as_deref()),
                val(slot.part_number.as_deref())
            )?;
        }
    }
    writeln!(
        out,
        "Bits in Error Mask={}  0->1={}  1->0={}",
        r.bits_in_error_mask_hex, r.flip_0_to_1_count, r.flip_1_to_0_count
    )?;
    writeln!(
        out,
        "Byte lanes 0..7={:?}  L1 failures={}  WHEA 19 delta={}  Suspected CPU/IMC={}",
        r.byte_lane_error_counts,
        r.l1_self_check_failures,
        val(r.whea19_delta_count),
        r.suspected_cpu_or_imc_flag
    )?;
    writeln!(
        out,
        "Pattern | Runs | GB/s | Time s | Flush sum s | Errors | Note"
    )?;
    for p in &r.per_pattern_stats {
        let note = match p.pattern_id {
            RamPatternId::CacheCoherencyContention if p.note.is_empty() => {
                "Kept Cached (By Design)"
            }
            RamPatternId::RowHammerBestEffort if p.note.is_empty() => {
                "Best-effort virtual-address simulation (non-bare-metal)"
            }
            _ => &p.note,
        };
        writeln!(
            out,
            "{} | {} | {:.3} | {:.3} | {:.3} | {} | {}",
            p.pattern_id.as_str(),
            p.runs,
            p.bandwidth_gbps,
            p.duration_secs,
            p.flush_secs,
            p.errors,
            printable(note)
        )?;
    }
    for e in &r.error_samples {
        writeln!(
            out,
            "Pass={} {} Offset={:#X} Delta={} G{}:CPU{} Expected={} Actual={} Reread={} {:?} L1={}",
            e.pass,
            e.pattern_id.as_str(),
            e.byte_offset,
            val(e.offset_delta_from_prev),
            e.processor_group,
            e.logical_processor,
            e.expected_hex,
            e.actual_hex,
            val(e.reread_hex.as_deref()),
            e.reread_class,
            val(e.l1_self_check_passed)
        )?;
    }
    for t in &r.thermal_warnings {
        writeln!(
            out,
            "Thermal warning  {} {} {:.1} C  {}",
            t.timestamp_utc,
            printable(&t.sensor_name),
            t.temp_c,
            printable(&t.message)
        )?;
    }
    for v in r.watchdog_events.iter().chain(&r.warnings) {
        writeln!(out, "Warning  {}", printable(v))?;
    }
    writeln!(
        out,
        "Only allocated virtual memory is tested. DDR5 on-die ECC can hide corrected internal faults."
    )?;
    Ok(())
}

fn ensure_pass(r: &RamTestReport) -> Result<(), Error> {
    if r.result == RamTestResult::Pass && r.total_errors == 0 {
        Ok(())
    } else if r.result == RamTestResult::Pass {
        Err(Error::Ram("InconsistentResult".into()))
    } else {
        Err(Error::Ram(r.result.as_str().to_owned()))
    }
}

pub(super) fn test(args: Args, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let cfg = args.config()?;
    if args.dry_run {
        return preview(out, &cfg, args.format);
    }
    let paths = PortablePaths::new(base);
    // Fail before starting a load if any requested output would escape the
    // portable folder or target a reserved path. Save revalidates at write time.
    for p in [&args.checkpoint, &args.export_html, &args.export_xml]
        .into_iter()
        .flatten()
    {
        paths.output_path(p)?;
    }
    let controller = DiagController::new(settings(base)?, paths);
    let stop = ConsoleStop::install()?;
    let mut last = None::<Instant>;
    let mut err = std::io::stderr();
    let terminal = err.is_terminal();
    if terminal {
        let _ = writeln!(err, "RAM test. Save open work. Ctrl+C stops the test.");
    }
    let handle = controller
        .start_ram_test(cfg)
        .map_err(|e| Error::Ram(e.to_string()))?;
    let result = loop {
        if stop.requested() {
            handle.cancel();
        }
        match handle.events.recv_timeout(Duration::from_millis(50)) {
            Ok(DiagEvent::RamProgress(p))
                if terminal && last.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) =>
            {
                let _ = writeln!(
                    err,
                    "Pass {}/{}  {}  {}  {:.1}%  {} MiB  errors={}",
                    p.pass,
                    p.report.config.passes,
                    p.pattern_id.as_str(),
                    p.phase,
                    p.fraction * 100.,
                    p.report.allocated_mib,
                    p.report.total_errors
                );
                last = Some(Instant::now());
            }
            Ok(DiagEvent::RamReport(r)) => break Ok(r),
            Ok(DiagEvent::Failed(reason)) => break Err(Error::Ram(printable(&reason))),
            Ok(DiagEvent::Done) => break Err(Error::Ram("Cancelled".into())),
            Err(RecvTimeoutError::Disconnected) => break Err(Error::Ram("WorkerStopped".into())),
            _ => {}
        }
    };
    let joined = handle.join();
    let report = result?;
    joined?;
    // Attempt both exports even if one location is unavailable.
    let html = args
        .export_html
        .as_deref()
        .map(|p| export_ram_report_html(&report, p))
        .transpose();
    let xml = args
        .export_xml
        .as_deref()
        .map(|p| export_ram_report_xml(&report, p))
        .transpose();
    match args.format {
        Format::Table => table(out, &report)?,
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, report.as_ref())?;
            writeln!(out)?;
        }
    }
    out.flush()?;
    html?;
    xml?;
    ensure_pass(&report)
}

fn imported_table(out: &mut dyn Write, r: &ImportedMemtest86Report) -> Result<(), Error> {
    writeln!(
        out,
        "MemTest86  {}  {}  {}  {}",
        val(r.tool_version.as_deref()),
        val(r.edition.as_deref()),
        val(r.result_status.as_deref()),
        printable(&r.source_filename)
    )?;
    writeln!(
        out,
        "Passes={}  Errors={}  ECC corrected={}  ECC uncorrected={}",
        val(r.passes_completed),
        val(r.total_errors),
        val(r.ecc_corrected),
        val(r.ecc_uncorrected)
    )?;
    writeln!(
        out,
        "Bits in Error Mask={}  Lowest={}  Highest={}",
        val(r.bits_in_error_mask_hex.as_deref()),
        val(r.lowest_error_addr.as_deref()),
        val(r.highest_error_addr.as_deref())
    )?;
    for (name, n) in &r.per_test_errors {
        writeln!(out, "{} | {n}", printable(name))?;
    }
    for item in &r.failing_dimms {
        writeln!(out, "DIMM  {}", printable(item))?;
    }
    for item in &r.recent_error_samples {
        writeln!(out, "Error sample  {}", printable(item))?;
    }
    Ok(())
}

pub(super) fn import(args: ImportArgs, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let controller = DiagController::new(Default::default(), PortablePaths::new(base));
    let task = controller.import_memtest86_report(base.join(args.xml_path))?;
    let result = task.events.recv();
    let joined = task.join();
    let report = match result {
        Ok(DiagEvent::ImportedMemtest86(r)) => r,
        Ok(DiagEvent::Failed(reason)) => return Err(Error::Ram(printable(&reason))),
        _ => return Err(Error::Ram("ImportInterrupted".into())),
    };
    joined?;
    match args.format {
        Format::Table => imported_table(out, &report)?,
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, report.as_ref())?;
            writeln!(out)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
