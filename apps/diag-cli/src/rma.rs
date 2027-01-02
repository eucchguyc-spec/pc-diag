//! Shared RMA workers, with an extra disk-number cross-check at the CLI boundary.
//! Standard input is never treated as consent when redirected.
use super::{Error, output::cell};
use clap::{Args, Subcommand, ValueEnum};
use crossbeam_channel::RecvTimeoutError;
use diag_core::{
    AppConfig, DiagController, DiagEvent, PortablePaths, TaskHandle,
    rma_clone::safety::{matches_confirmation, target_denial},
};
use diag_model::{
    RmaCloneOptions, RmaCloneReport as Report, RmaCloneRequest as Request,
    RmaCloneSource as Source, RmaDiskInfo as Disk, RmaTargetMode as Mode,
};
use diag_storage::ConsoleStop;
use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Format {
    Table,
    Json,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TargetMode {
    ExternalUsb,
    InternalMigration,
}

#[derive(Subcommand)]
pub(super) enum Action {
    /// Read-only physical disks and eligibility before source selection.
    Disks {
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
    /// DANGER: erases the selected physical disk unless --dry-run or --capture-only.
    Clone(CloneArgs),
}

#[derive(Args)]
pub(super) struct CloneArgs {
    /// live or C: (VSS), offline Windows volume D:, or an absolute .wim path.
    #[arg(long, value_name = "SOURCE")]
    source: String,
    /// One-based image index for an existing WIM.
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..))]
    index: u32,
    /// Destination physical disk. Never inferred from a drive letter or confirmation.
    #[arg(long, value_name = "N", required_unless_present = "capture_only")]
    target_disk: Option<u32>,
    #[arg(long, value_enum, default_value = "external-usb")]
    mode: TargetMode,
    /// Required for internal-migration. System and source disks stay protected.
    #[arg(long)]
    allow_internal_target: bool,
    /// Repeat the target number independently. This does not grant consent by itself.
    #[arg(long, value_name = "N")]
    confirm_wipe_disk: Option<u32>,
    /// Type the exact phrase "WIPE DISK N". Omit to enter it at a terminal.
    #[arg(long, value_name = "PHRASE")]
    confirm: Option<String>,
    /// Existing local scratch folder. Defaults to the application directory.
    #[arg(long, value_name = "DIR")]
    scratch_dir: Option<PathBuf>,
    /// Save a newly captured WIM to this new file.
    #[arg(long, value_name = "FILE.wim")]
    keep_wim: Option<PathBuf>,
    /// Capture only. Requires --keep-wim. No disk will be erased.
    #[arg(long,requires="keep_wim",conflicts_with_all=["target_disk","confirm_wipe_disk","confirm","allow_internal_target","sync_pc_diag_tools","restore_internal_san_policy","no_offline_internal"])]
    capture_only: bool,
    /// External USB mode only. Omit the OfflineInternal SAN policy patch.
    #[arg(long)]
    no_offline_internal: bool,
    /// Internal migration only. Explicitly restore SanPolicy=1.
    #[arg(long)]
    restore_internal_san_policy: bool,
    /// Copy this application, its configuration, data and available PawnIO files.
    #[arg(long)]
    sync_pc_diag_tools: bool,
    #[arg(long, default_value = "RMA-WIN")]
    volume_label: String,
    /// Show preflight results and registry plan without applying changes.
    #[arg(long)]
    dry_run: bool,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}

fn text(s: &str) -> String {
    if s.trim().is_empty() {
        "—".into()
    } else {
        cell(s, false)
    }
}
fn capacity(bytes: u64) -> String {
    format!("{:.2} GiB", bytes as f64 / 1_073_741_824.)
}
fn invalid(message: &str) -> Error {
    Error::Rma(message.to_owned())
}

fn source(value: &str, index: u32, disks: &[Disk]) -> Result<Source, Error> {
    let bytes = value.as_bytes();
    if value.eq_ignore_ascii_case("live")
        || (matches!(bytes, [_, b':'] | [_, b':', b'\\' | b'/']) && bytes[0].is_ascii_alphabetic())
    {
        if index != 1 {
            return Err(invalid("--index applies only to WIM files"));
        }
        if value.eq_ignore_ascii_case("live") || bytes[0].eq_ignore_ascii_case(&b'C') {
            return Ok(Source::LiveSystemC);
        }
        let letter = char::from(bytes[0]).to_ascii_uppercase();
        let mut hosts = disks.iter().filter(|d| {
            d.volumes.iter().any(|v| {
                v.drive_letter
                    .is_some_and(|c| c.eq_ignore_ascii_case(&letter))
            })
        });
        let Some(disk) = hosts.next() else {
            return Err(invalid("Source volume not found"));
        };
        if hosts.next().is_some() {
            return Err(invalid("Ambiguous source volume"));
        }
        return Ok(Source::OfflinePartition {
            drive_letter: letter,
            disk_number: disk.disk_number,
        });
    }
    let path = Path::new(value);
    if index == 0
        || !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wim"))
    {
        return Err(invalid(
            "Expected live, a drive letter followed by ':', or an absolute .wim path",
        ));
    }
    Ok(Source::WimFile {
        path: path.to_owned(),
        image_index: index,
    })
}

fn prompt(d: &Disk, source: &str) -> Result<String, Error> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() || cfg!(test) {
        return Err(invalid(
            "Explicit --confirm required without an interactive terminal",
        ));
    }
    write_prompt(&mut io::stderr().lock(), d, source)?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(answer)
}

fn write_prompt(err: &mut dyn Write, d: &Disk, source: &str) -> io::Result<()> {
    writeln!(
        err,
        "{} -> ERASE Disk {} | {} | {} | {} | Serial {}",
        text(source),
        d.disk_number,
        text(&d.model),
        text(&d.bus_type),
        capacity(d.size_bytes),
        text(&d.serial)
    )?;
    writeln!(
        err,
        "All partitions will be erased, including volumes without drive letters."
    )?;
    if d.volumes.is_empty() {
        writeln!(
            err,
            "No detected volumes. Unmounted partitions may still exist."
        )?;
    }
    for v in &d.volumes {
        let letter = v
            .drive_letter
            .map_or_else(|| "No drive letter".to_owned(), |c| format!("{c}:"));
        let size = if v.size_bytes > 0 {
            capacity(v.size_bytes)
        } else {
            "—".to_owned()
        };
        writeln!(
            err,
            "  {letter} | {} | {} | {size}",
            text(&v.label),
            text(&v.file_system)
        )?;
    }
    write!(err, "Type WIPE DISK {} to continue: ", d.disk_number)?;
    err.flush()
}

impl CloneArgs {
    fn target_mode(&self) -> Mode {
        match self.mode {
            TargetMode::InternalMigration => Mode::InternalMigration,
            TargetMode::ExternalUsb => Mode::ExternalUsb,
        }
    }

    /// Only used before a worker starts, when no target writes are possible.
    fn blocked(&self, out: &mut dyn Write, error: Error) -> Result<(), Error> {
        let report = Report {
            dry_run: self.dry_run,
            cancelled: matches!(&error, Error::Rma(reason) if reason == "Cancelled"),
            target_mode: self.target_mode(),
            target_disk_number: self.target_disk,
            message: "Request blocked before execution".into(),
            blockers: vec![text(&error.to_string())],
            ..Default::default()
        };
        print_report(out, self.format, &report)?;
        Err(error)
    }

    fn prepare(
        &self,
        base: &Path,
        disks: &[Disk],
        ask: impl FnOnce(&Disk, &str) -> Result<String, Error>,
    ) -> Result<Request, Error> {
        let source = source(&self.source, self.index, disks)?;
        let internal = self.mode == TargetMode::InternalMigration;
        let target_mode = self.target_mode();
        if (internal && self.no_offline_internal)
            || (!internal && (self.allow_internal_target || self.restore_internal_san_policy))
        {
            return Err(invalid("Target mode and policy flags are incompatible"));
        }
        if matches!(source, Source::WimFile { .. })
            && (self.capture_only || self.keep_wim.is_some())
        {
            return Err(invalid("Existing WIM files cannot be captured again"));
        }
        let mut consent = String::new();
        let target = if self.capture_only {
            if internal
                || self.keep_wim.is_none()
                || self.target_disk.is_some()
                || self.confirm_wipe_disk.is_some()
                || self.confirm.is_some()
            {
                return Err(invalid(
                    "Capture-only requires a new --keep-wim file and no target",
                ));
            }
            None
        } else {
            let n = self
                .target_disk
                .ok_or_else(|| invalid("--target-disk is required"))?;
            let mut rows = disks.iter().filter(|d| d.disk_number == n);
            let d = rows
                .next()
                .ok_or_else(|| invalid("Target disk not found"))?;
            if rows.next().is_some() {
                return Err(invalid("Ambiguous target disk number"));
            }
            // A dry-run deliberately submits missing or incorrect consent to
            // core so the report includes all blockers and capacity checks.
            if self.confirm_wipe_disk == Some(n) {
                if let Some(explicit) = &self.confirm {
                    consent.clone_from(explicit)
                } else if !self.dry_run {
                    let source_disk = match &source {
                        Source::OfflinePartition { disk_number, .. } => Some(*disk_number),
                        _ => None,
                    };
                    if let Some(reason) =
                        target_denial(d, source_disk, target_mode, self.allow_internal_target)
                    {
                        return Err(invalid(reason));
                    }
                    consent = ask(d, &self.source)?;
                }
            } else if !self.dry_run {
                return Err(invalid("--confirm-wipe-disk must equal --target-disk"));
            }
            if !self.dry_run && !matches_confirmation(n, &consent) {
                return Err(invalid("Wipe confirmation did not match the selected disk"));
            }
            Some(d.clone())
        };
        Ok(Request {
            source,
            target,
            target_mode,
            options: RmaCloneOptions {
                keep_wim_path: self.keep_wim.clone(),
                scratch_dir: self.scratch_dir.clone().unwrap_or_else(|| base.to_owned()),
                offline_internal_san_policy: !self.capture_only
                    && !internal
                    && !self.no_offline_internal,
                restore_internal_san_policy: internal && self.restore_internal_san_policy,
                sync_pc_diag_tools: self.sync_pc_diag_tools,
                volume_label: self.volume_label.clone(),
                allow_internal_target: internal && self.allow_internal_target,
            },
            confirmation: consent,
            dry_run: self.dry_run,
        })
    }
}

fn list(out: &mut dyn Write, format: Format, disks: &[Disk]) -> Result<(), Error> {
    let mut rows = Vec::new();
    for d in disks {
        let usb = target_denial(d, None, Mode::ExternalUsb, false);
        let internal = target_denial(d, None, Mode::InternalMigration, true);
        if matches!(format, Format::Json) {
            let mut row = serde_json::to_value(d)?;
            row["external_usb_eligible"] = usb.is_none().into();
            row["external_usb_denial"] = serde_json::json!(usb);
            row["internal_migration_eligible"] = internal.is_none().into();
            row["internal_migration_denial"] = serde_json::json!(internal);
            row["internal_requires_explicit_consent"] = true.into();
            rows.push(row);
        } else {
            writeln!(
                out,
                "Disk {} | {} | {} | {} | Serial {}",
                d.disk_number,
                text(&d.model),
                text(&d.bus_type),
                capacity(d.size_bytes),
                text(&d.serial)
            )?;
            writeln!(
                out,
                "  System={} Boot={} Pagefile={} Crashdump={} ProtectionUnknown={} ReadOnly={} Offline={} ProgramDisk={}",
                d.is_system_disk,
                d.is_boot_disk,
                d.has_pagefile,
                d.has_crashdump,
                d.protection_unknown,
                d.is_read_only,
                d.is_offline,
                d.is_program_disk
            )?;
            writeln!(
                out,
                "  ExternalUsb={} | InternalMigration={}",
                usb.unwrap_or("Eligible"),
                internal.unwrap_or("Eligible with explicit permission")
            )?;
            for note in &d.protection_notes {
                writeln!(out, "  Protection | {}", text(note))?;
            }
            for v in &d.volumes {
                let letter = v
                    .drive_letter
                    .map_or_else(|| "-".into(), |c| format!("{c}:"));
                writeln!(
                    out,
                    "  {letter} {} | {} | Windows={} Accessible={} Used={}",
                    text(&v.label),
                    text(&v.file_system),
                    v.is_windows,
                    v.accessible,
                    if v.accessible {
                        capacity(v.used_bytes)
                    } else {
                        "—".into()
                    }
                )?;
            }
        }
    }
    if matches!(format, Format::Json) {
        serde_json::to_writer_pretty(&mut *out, &rows)?;
        writeln!(out)?;
    } else if disks.is_empty() {
        writeln!(out, "No disks found")?;
    }
    Ok(())
}

fn print_report(out: &mut dyn Write, format: Format, r: &Report) -> Result<(), Error> {
    if matches!(format, Format::Json) {
        serde_json::to_writer_pretty(&mut *out, r)?;
        writeln!(out)?;
    } else {
        let size = |n: Option<u64>| n.map_or_else(|| "—".into(), capacity);
        writeln!(
            out,
            "RMA {} | Success={} Cancelled={} TargetModified={} Elapsed={}s",
            if r.dry_run { "DRY RUN" } else { "RESULT" },
            r.success,
            r.cancelled,
            r.target_modified,
            r.elapsed_secs
        )?;
        let disk = |v: Option<u32>| v.map_or_else(|| "—".into(), |n| n.to_string());
        let mode = if r.target_disk_number.is_none() {
            "Capture only"
        } else {
            match r.target_mode {
                Mode::ExternalUsb => "ExternalUsb",
                Mode::InternalMigration => "InternalMigration",
            }
        };
        writeln!(
            out,
            "SourceDisk={} TargetDisk={} Mode={} | {}",
            disk(r.source_disk_number),
            disk(r.target_disk_number),
            mode,
            text(&r.message)
        )?;
        writeln!(
            out,
            "SourceUsed={} TargetRequired={} ScratchRequired={} ScratchFree={}",
            size(r.source_used_bytes),
            size(r.target_required_bytes),
            size(r.scratch_required_bytes),
            size(r.scratch_free_bytes)
        )?;
        if let Some(path) = &r.wim_path {
            writeln!(out, "WIM={}", text(&path.display().to_string()))?;
        }
        if !r.temporary_letters.is_empty() {
            writeln!(
                out,
                "TemporaryLetters={}",
                r.temporary_letters
                    .iter()
                    .map(|c| format!("{c}:"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )?;
        }
        for reason in &r.blockers {
            writeln!(out, "Blocked | {}", text(reason))?;
        }
        for patch in &r.registry_plan {
            writeln!(
                out,
                "Plan | {}\\{} = {}",
                text(&patch.key),
                text(&patch.name),
                patch.value
            )?;
        }
        if !r.dry_run {
            writeln!(
                out,
                "CompletedStages={:?} KernelVerified={} BcdVerified={} HiveUnloaded={} VssReleased={} EfiUnmounted={}",
                r.completed_stages,
                r.kernel_verified,
                r.bcd_verified,
                r.hive_unloaded,
                r.vss_released,
                r.efi_unmounted
            )?;
        }
    }
    out.flush()?;
    Ok(())
}

// Ctrl+C only asks the owning worker to stop. Always join it, including when
// rendering or receiving progress fails, so it can release snapshots and hives.
fn wait(task: TaskHandle, stop: &ConsoleStop) -> Result<DiagEvent, Error> {
    let mut err = io::stderr().lock();
    let terminal = err.is_terminal();
    let result = loop {
        if stop.requested() {
            task.cancel();
        }
        match task.events.recv_timeout(Duration::from_millis(50)) {
            Ok(e @ (DiagEvent::RmaDisks(_) | DiagEvent::RmaReport(_))) => break Ok(e),
            Ok(DiagEvent::RmaProgress(p)) if terminal => {
                let _ = writeln!(
                    err,
                    "[{} / 7] {} {:.1}% {}s  {}",
                    p.stage,
                    text(&p.stage_name),
                    p.percent,
                    p.elapsed_secs,
                    text(&p.log_line)
                );
            }
            Ok(DiagEvent::Failed(reason)) => break Err(invalid(&text(&reason))),
            Ok(DiagEvent::Done) => break Err(invalid("Cancelled")),
            Err(RecvTimeoutError::Disconnected) => {
                break Err(invalid("Worker stopped without a report"));
            }
            _ => {}
        }
    };
    let joined = task.join();
    let result = result?;
    joined?;
    Ok(result)
}

fn inventory(controller: &DiagController) -> Result<Vec<Disk>, Error> {
    let stop = ConsoleStop::install()?;
    let DiagEvent::RmaDisks(disks) = wait(controller.list_rma_disks()?, &stop)? else {
        return Err(invalid("Missing inventory"));
    };
    if stop.requested() {
        return Err(invalid("Cancelled"));
    }
    Ok(disks)
}

pub(super) fn run(action: Action, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let controller = DiagController::new(AppConfig::default(), PortablePaths::new(base));
    match action {
        Action::Disks { format } => list(out, format, &inventory(&controller)?),
        Action::Clone(args) => {
            let start = || -> Result<_, Error> {
                let request = args.prepare(base, &inventory(&controller)?, prompt)?;
                let stop = ConsoleStop::install()?;
                Ok((controller.start_rma_clone(request)?, stop))
            };
            let (task, stop) = match start() {
                Ok(pair) => pair,
                Err(error) => return args.blocked(out, error),
            };
            let DiagEvent::RmaReport(mut report) = wait(task, &stop)? else {
                return Err(invalid("Missing clone report"));
            };
            if args.dry_run && !args.capture_only && args.target_disk != args.confirm_wipe_disk {
                report.success = false;
                report
                    .blockers
                    .push("--confirm-wipe-disk must equal --target-disk".into());
            }
            print_report(out, args.format, &report)?;
            if report.cancelled {
                Err(invalid("Cancelled"))
            } else if !report.success {
                Err(invalid("Preflight blocked or operation failed"))
            } else {
                Ok(())
            }
        }
    }
}
