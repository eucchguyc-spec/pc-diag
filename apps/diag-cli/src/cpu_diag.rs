//! CPU diagnostics never activate the optional driver. A timed load requires
//! an explicit preset. Inventory and worker verification are separate modes.
use super::{Error, output::cell, settings};
use clap::ValueEnum;
use crossbeam_channel::RecvTimeoutError;
use diag_core::{DiagController, DiagEvent, PortablePaths};
use diag_model::*;
use diag_storage::ConsoleStop;
use std::{
    io::Write,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, ValueEnum)]
enum Preset {
    Quick,
    Standard,
    Deep,
    Custom,
}
#[derive(Clone, Copy, ValueEnum)]
enum Policy {
    StopFirst,
    MapAll,
}
#[derive(Clone, Copy, ValueEnum)]
enum Output {
    Table,
    Json,
}
#[derive(Clone, Copy, ValueEnum)]
enum Stage {
    Boost,
    Shader,
    Archive,
    Build,
    Video,
    Jit,
    WinSetup,
}
impl Stage {
    fn kind(self) -> WorkloadKind {
        match self {
            Self::Boost => WorkloadKind::PerCoreBoostSweep,
            Self::Shader => WorkloadKind::ShaderWarmup,
            Self::Archive => WorkloadKind::ArchiveDecompression,
            Self::Build => WorkloadKind::ParallelBuild,
            Self::Video => WorkloadKind::HybridVideoEncode,
            Self::Jit => WorkloadKind::JitTlsBurst,
            Self::WinSetup => WorkloadKind::WindowsSetupSimulation,
        }
    }
}

#[derive(clap::Args)]
pub(super) struct Args {
    /// Explicitly select a test. Use --dry-run for a read-only plan.
    #[arg(long,value_enum,required_unless_present_any=["dry_run","check_workers","stage"])]
    preset: Option<Preset>,
    /// Number of passes (1 to 50), or "continuous" until Ctrl+C.
    #[arg(long,value_parser=parse_loops)]
    loops: Option<u32>,
    /// favored, p-cores, e-cores, all or zero-based physical IDs (0,1,2).
    #[arg(long, value_name = "SELECTION")]
    cores: Option<String>,
    #[arg(long, value_enum)]
    policy: Option<Policy>,
    #[arg(long, value_enum, default_value = "table")]
    format: Output,
    /// Run only this workload. Without --preset, use the configured loops and selection.
    #[arg(long = "only", visible_alias = "stage", value_enum)]
    stage: Option<Stage>,
    /// Override the chosen workload duration, per physical core for boost.
    #[arg(long,requires="stage",value_parser=clap::value_parser!(u32).range(1..=86400))]
    seconds: Option<u32>,
    /// Fixed worker count for the selected non-sweep workload.
    #[arg(long,requires="stage",value_parser=clap::value_parser!(u32).range(1..=4096))]
    threads: Option<u32>,
    #[arg(long, requires = "stage")]
    allow_smt: bool,
    /// Show topology, APIC IDs, microcode and estimated time without a load.
    #[arg(long, conflicts_with = "check_workers")]
    dry_run: bool,
    /// Check one known-answer block per kernel, with no sustained test.
    #[arg(long)]
    check_workers: bool,
}

fn parse_loops(s: &str) -> Result<u32, String> {
    if s.eq_ignore_ascii_case("continuous") {
        Ok(0)
    } else {
        s.parse::<u32>()
            .ok()
            .filter(|n| (1..=50).contains(n))
            .ok_or("Expected 1..50 or continuous".into())
    }
}

impl Args {
    fn config(&self, base: &CpuDegradationConfig) -> Result<CpuDegradationConfig, Error> {
        use DegradationPreset::*;
        let mut c = match self.preset {
            Some(Preset::Quick) => Quick.to_config(),
            Some(Preset::Standard) => Standard.to_config(),
            Some(Preset::Deep) => Deep.to_config(),
            Some(Preset::Custom) | None => base.clone(),
        };
        c.pkg_temp_limit_c = base.pkg_temp_limit_c;
        if matches!(self.preset, Some(Preset::Custom)) {
            c.preset = Custom;
        }
        if let Some(n) = self.loops {
            c.loops = (n > 0).then_some(n);
        }
        if let Some(policy) = self.policy {
            c.failure_policy = match policy {
                Policy::StopFirst => FailurePolicy::StopOnFirstError,
                Policy::MapAll => FailurePolicy::CompletePassAndMapCores,
            };
        }
        if let Some(selection) = &self.cores {
            c.selected_core_indices.clear();
            use CoreSelectionPreset::*;
            c.core_selection = match selection.as_str() {
                "favored" => FavoredPCoresOnly,
                "p-cores" => AllPCores,
                "e-cores" => AllECores,
                "all" => AllMixed,
                ids => {
                    for word in ids.split(',') {
                        let id = word
                            .trim()
                            .parse::<usize>()
                            .map_err(|_| Error::CpuDiag("InvalidCoreSelection".into()))?;
                        if c.selected_core_indices.contains(&id) {
                            return Err(Error::CpuDiag("DuplicateCore".into()));
                        }
                        c.selected_core_indices.push(id);
                    }
                    CustomCores
                }
            };
        }
        if let Some(stage) = self.stage {
            c.preset = Custom;
            c.stages.retain(|s| s.kind == stage.kind());
            let s = c
                .stages
                .first_mut()
                .ok_or_else(|| Error::CpuDiag("StageNotConfigured".into()))?;
            if stage.kind() == WorkloadKind::PerCoreBoostSweep
                && (self.threads.is_some_and(|n| n != 1) || self.allow_smt)
            {
                return Err(Error::CpuDiag("SweepRequiresOneThread".into()));
            }
            s.enabled = true;
            if let Some(secs) = self.seconds {
                s.duration_secs = secs;
            }
            if let Some(n) = self.threads {
                s.thread_allocation = ThreadAllocation::FixedThreads(n);
            }
            if self.allow_smt {
                s.allow_smt = true;
            }
        }
        c.validate().map_err(|e| Error::CpuDiag(e.to_string()))?;
        Ok(c)
    }
}

fn list(ids: impl IntoIterator<Item = usize>) -> String {
    ids.into_iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",")
}
fn apics(ids: &[u32]) -> String {
    ids.iter()
        .map(|&v| {
            if v == u32::MAX {
                "?".into()
            } else {
                v.to_string()
            }
        })
        .collect::<Vec<String>>()
        .join("/")
}

fn header(
    out: &mut dyn Write,
    t: &CpuTopologyMap,
    m: &MicrocodeAssessment,
    c: &CpuDegradationConfig,
) -> std::io::Result<()> {
    writeln!(out, "Processor & Microcode")?;
    writeln!(
        out,
        "{}  {}  {}P + {}E  {} LP",
        cell(&t.processor_name, false),
        t.cpuid_signature,
        t.p_core_count,
        t.e_core_count,
        t.logical_count
    )?;
    writeln!(out, "{}  {:?}", cell(&m.spec_note, false), m.risk_level)?;
    let seconds = c.estimate_secs(t);
    let eta = if c.loops.is_none() {
        "continuous".into()
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    };
    writeln!(
        out,
        "Selected [{}]  {:?}  {:?}  Estimated {eta}",
        list(c.selected(t).into_iter().map(|v| v.core_index)),
        c.preset,
        c.failure_policy
    )
}

fn preview(args: &Args, cfg: &CpuDegradationConfig, out: &mut dyn Write) -> Result<(), Error> {
    let (map, micro) = diag_platform::cpu_topology::detect()?;
    let ids = cfg
        .selected(&map)
        .into_iter()
        .map(|v| v.core_index)
        .collect::<Vec<_>>();
    if cfg.core_selection == CoreSelectionPreset::CustomCores
        && ids.len() != cfg.selected_core_indices.len()
    {
        return Err(Error::CpuDiag("InvalidCoreIndex".into()));
    }
    let mut verified_kernels = 0;
    if args.check_workers {
        let first = cfg
            .stages
            .iter()
            .find(|s| s.runnable())
            .ok_or_else(|| Error::CpuDiag("NoStages".into()))?;
        let target = resolve_stage_affinities(&map, cfg, first)
            .into_iter()
            .next()
            .ok_or_else(|| Error::CpuDiag("NoSelectedCores".into()))?;
        verified_kernels =
            diag_cpu_diag::check_selected_workers(target, args.stage.map(Stage::kind))
                .map_err(|e| Error::CpuDiag(e.to_string()))?;
    }
    match args.format {
        Output::Json => {
            let data = serde_json::json!({"topology":map,"microcode":micro,"config":cfg,
                "selected_core_indices":ids,"estimated_duration_secs":cfg.estimate_secs(&map),
                "verified_kernels":verified_kernels});
            serde_json::to_writer_pretty(&mut *out, &data)?;
            writeln!(out)?;
        }
        Output::Table => {
            header(out, &map, &micro, cfg)?;
            writeln!(
                out,
                "Core | Type | Group | Logical | APIC IDs | Class | Selected"
            )?;
            for row in &map.cores {
                writeln!(
                    out,
                    "{:>4} | {}{}   | {:>5} | {:>7} | {:>8} | {:>5} | {}",
                    row.core_index,
                    if row.is_p_core { "P" } else { "E" },
                    if row.is_favored { "*" } else { " " },
                    row.group,
                    list(row.logical_processor_ids.iter().map(|id| *id as usize)),
                    apics(&row.apic_ids),
                    row.scheduling_class,
                    ids.contains(&row.core_index)
                )?;
            }
            for stage in cfg.stages.iter().filter(|s| s.runnable()) {
                let n = resolve_stage_affinities(&map, cfg, stage).len();
                let load = if stage.kind == WorkloadKind::PerCoreBoostSweep {
                    format!("1T x {n} cores")
                } else {
                    format!("{n}T")
                };
                writeln!(
                    out,
                    "{:<24} {load:<18} {} s",
                    stage.kind.label(),
                    stage.duration_secs
                )?;
            }
            if ids.is_empty() {
                writeln!(out, "No matching cores. No automatic fallback.")?;
            }
            if args.check_workers {
                writeln!(
                    out,
                    "{verified_kernels}/{verified_kernels} kernel checks. One block each. No stability verdict."
                )?;
            } else {
                writeln!(out, "Plan only. No workload started.")?;
            }
        }
    }
    Ok(())
}

fn table(out: &mut dyn Write, r: &CpuDegradationReport) -> std::io::Result<()> {
    header(out, &r.topology, &r.microcode, &r.config)?;
    let result = if r.overall_passed {
        "PASS"
    } else if !r.anomalies.is_empty() {
        "FAIL"
    } else {
        "INCOMPLETE"
    };
    writeln!(
        out,
        "{result}  {}  {:.2} s  Loops {}  WHEA {}",
        r.stop_reason,
        r.actual_duration_secs,
        r.completed_loops,
        if r.whea_available { "active" } else { "N/A" }
    )?;
    writeln!(
        out,
        "Tested [{}]",
        list(
            r.core_results
                .iter()
                .filter(|x| x.verified_blocks > 0
                    || x.checksum_errors > 0
                    || x.exceptions_caught > 0)
                .map(|x| x.core_index)
        )
    )?;
    writeln!(
        out,
        "Core | Type | APIC IDs | Peak Perf / Freq    | Checksum Err | WHEA 19/18 | Except | Verdict"
    )?;
    for row in &r.core_results {
        let pct = row
            .peak_perf_pct
            .map_or("N/A".into(), |v| format!("{v:.1}%"));
        let mhz = row
            .peak_freq_mhz
            .map_or("N/A".into(), |v| format!("{v:.0} MHz"));
        writeln!(
            out,
            "{:>4} | {}{}   | {:>8} | {:>6} / {:>9} | {:>12} | {:>4}/{:<5} | {:>6} | {:?}",
            row.core_index,
            if row.is_p_core { "P" } else { "E" },
            if row.is_favored { "*" } else { " " },
            apics(&row.apic_ids),
            pct,
            mhz,
            row.checksum_errors,
            row.whea_19_count,
            row.whea_18_count,
            row.exceptions_caught,
            row.verdict
        )?;
    }
    for a in &r.anomalies {
        writeln!(
            out,
            "{}  +{} ms  Loop {}  {}  {}  Core={} APIC={} Record={}  {}",
            a.timestamp_utc.to_rfc3339(),
            a.elapsed_ms,
            a.loop_index,
            a.workload.label(),
            a.kind,
            a.physical_core.map_or("?".into(), |n| n.to_string()),
            a.apic_id.map_or("?".into(), |n| n.to_string()),
            a.event_record_id.map_or("-".into(), |n| n.to_string()),
            cell(&a.detail, false)
        )?;
    }
    for warning in &r.warnings {
        writeln!(out, "{}", cell(warning, false))?;
    }
    Ok(())
}

pub(super) fn run(args: Args, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let settings = settings(base)?;
    let config = args.config(&settings.cpu_diag)?;
    if args.dry_run || args.check_workers {
        return preview(&args, &config, out);
    }
    let ctrl = DiagController::new(settings, PortablePaths::new(base));
    let stop = ConsoleStop::install()?;
    let _ = writeln!(
        std::io::stderr().lock(),
        "CPU load. An unstable PC may restart. Package temperature cutoff unavailable in CLI. Ctrl+C stops the test."
    );
    let handle = ctrl
        .start_cpu_degradation_test(config)
        .map_err(|e| Error::CpuDiag(e.to_string()))?;
    let mut last = None::<Instant>;
    let result = loop {
        if stop.requested() {
            handle.cancel();
        }
        match handle.events.recv_timeout(Duration::from_millis(50)) {
            Ok(DiagEvent::CpuReport(r)) => break Ok(r),
            Ok(DiagEvent::CpuProgress(p))
                if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) =>
            {
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "Loop {}  {}  [{}]  {} ms  Errors {}",
                    p.loop_index,
                    p.workload.label(),
                    list(p.active_cores),
                    p.elapsed_ms,
                    p.report.anomalies.len()
                );
                last = Some(Instant::now());
            }
            Ok(DiagEvent::Done) => break Err(Error::CpuDiag("Cancelled".into())),
            Ok(DiagEvent::Failed(reason)) => break Err(Error::CpuDiag(reason)),
            Err(RecvTimeoutError::Disconnected) => {
                break Err(Error::CpuDiag("WorkerStopped".into()));
            }
            _ => {}
        }
    };
    let joined = handle.join();
    let report = result?;
    joined?;
    match args.format {
        Output::Table => table(out, &report)?,
        Output::Json => {
            serde_json::to_writer_pretty(&mut *out, &report)?;
            writeln!(out)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;
    #[test]
    fn only_win_setup_uses_stage_defaults_and_accepts_legacy_alias() {
        for flag in ["--only", "--stage"] {
            let Command::CpuDiag(a) =
                Cli::try_parse_from(["diag-cli", "cpu-diag", flag, "win-setup"])
                    .unwrap()
                    .command
            else {
                panic!()
            };
            let c = a.config(&Default::default()).unwrap();
            assert_eq!(c.stages.len(), 1);
            assert_eq!(c.stages[0].kind, WorkloadKind::WindowsSetupSimulation);
            assert_eq!(c.stages[0].duration_secs, 25);
            assert!(!c.stages[0].allow_smt);
            assert_eq!(c.loops, Some(2));
        }
        let Command::CpuDiag(a) = Cli::try_parse_from([
            "diag-cli",
            "cpu-diag",
            "--only",
            "win-setup",
            "--loops",
            "1",
            "--seconds",
            "3",
            "--threads",
            "1",
        ])
        .unwrap()
        .command
        else {
            panic!()
        };
        let c = a.config(&Default::default()).unwrap();
        assert_eq!(c.stages[0].duration_secs, 3);
        assert_eq!(
            c.stages[0].thread_allocation,
            ThreadAllocation::FixedThreads(1)
        );
    }
    #[test]
    fn only_explicit_requests_can_start_a_timed_workload() {
        assert!(Cli::try_parse_from(["diag-cli", "cpu-diag"]).is_err());
        for args in [
            vec!["--preset", "standard", "--cores", "p-cores"],
            vec!["--preset", "quick", "--cores", "favored"],
            vec!["--dry-run"],
            vec!["--check-workers"],
        ] {
            assert!(Cli::try_parse_from(["diag-cli", "cpu-diag"].into_iter().chain(args)).is_ok());
        }
        let Command::CpuDiag(args) = Cli::try_parse_from([
            "diag-cli",
            "cpu-diag",
            "--preset",
            "custom",
            "--loops",
            "continuous",
            "--cores",
            "2,4",
            "--policy",
            "map-all",
            "--stage",
            "video",
            "--seconds",
            "3",
        ])
        .unwrap()
        .command
        else {
            panic!()
        };
        let cfg = args.config(&Default::default()).unwrap();
        assert!(cfg.loops.is_none());
        assert_eq!(cfg.selected_core_indices, [2, 4]);
        assert_eq!(cfg.failure_policy, FailurePolicy::CompletePassAndMapCores);
        assert_eq!(cfg.stages.len(), 1);
        assert_eq!(cfg.stages[0].duration_secs, 3);
        for invalid in ["0", "51", "-1"] {
            assert!(parse_loops(invalid).is_err());
        }
    }
}
