//! Drive-level orchestration. Control requests are separate from surface IO.
use crate::{Checkpoint, checkpoint, health, native, scan};
use diag_model::{DriveMediaKind, DriveStorageReport, ScanMode, ScanStatus, SelfTestRecord};
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;

/// Enumerate without triggering any device self-tests.
pub fn list() -> io::Result<Vec<DriveStorageReport>> {
    let mut reports = native::list()?;
    for report in &mut reports {
        health::evaluate(report);
    }
    reports.sort_by_key(|drive| drive.device_index);
    Ok(reports)
}

pub fn inspect(index: u32) -> io::Result<DriveStorageReport> {
    let mut report = native::inspect(index)?;
    health::evaluate(&mut report);
    Ok(report)
}

/// Only an explicit start request may send the standard short diagnostic command.
/// Subsequent calls during polling must use start=false.
pub fn self_test(index: u32, kind: DriveMediaKind, start: bool) -> io::Result<SelfTestRecord> {
    native::self_test(index, kind, start)
}

/// Bind an explicit short-test request to a previously inspected device.
pub fn start_short_test(drive: &DriveStorageReport) -> io::Result<SelfTestRecord> {
    native::self_test_for(drive)
}

/// Re-read self-test status and identity in the same inspection.
pub fn short_test_status(expected: &DriveStorageReport) -> io::Result<SelfTestRecord> {
    let current = inspect(expected.device_index)?;
    verify_drive(expected, &current)?;
    current.self_test.ok_or_else(|| invalid("UnsupportedBus"))
}

pub fn verify_drive(expected: &DriveStorageReport, current: &DriveStorageReport) -> io::Result<()> {
    if current.device_index != expected.device_index
        || current.serial != expected.serial
        || current.model != expected.model
        || current.media_kind != expected.media_kind
        || current.capacity_bytes != expected.capacity_bytes
        || current.sector_size != expected.sector_size
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "DriveChanged"));
    }
    Ok(())
}

pub fn temperature_limit(kind: DriveMediaKind) -> i32 {
    match kind {
        DriveMediaKind::Nvme => 70,
        DriveMediaKind::SataSsd => 60,
        DriveMediaKind::Hdd | DriveMediaKind::Unknown => 55,
    }
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}

fn scan_file(drive: &mut DriveStorageReport, duplicate: bool, resume: bool) -> io::Result<String> {
    let tag = if drive.serial.trim().is_empty() {
        "MissingDriveSerial"
    } else if duplicate {
        "AmbiguousDriveSerial"
    } else {
        return Ok(checkpoint::file_name(&drive.serial));
    };
    if resume {
        return Err(invalid(tag));
    }
    drive.warnings.push(tag.into());
    // '~' cannot appear in a normal serial filename. Never replace the
    // original serial checkpoint with an ambiguously identified capture.
    Ok(format!("~drive-{}-{tag}.bin", drive.device_index))
}

fn resume_state(path: &Path, drive: &DriveStorageReport, mode: ScanMode) -> io::Result<Checkpoint> {
    if drive.serial.trim().is_empty() {
        return Err(invalid("MissingDriveSerial"));
    }
    let state = checkpoint::load(path)?;
    let layout = Checkpoint::new(drive, mode)?;
    if state.serial != layout.serial
        || state.media_kind != layout.media_kind
        || state.mode != mode
        || state.bytes_total != layout.bytes_total
        || state.bytes_per_cell != layout.bytes_per_cell
        || state
            .sector_size
            .is_some_and(|size| size != drive.sector_size)
        || state.cells.len() != layout.cells.len()
    {
        return Err(invalid("CheckpointMismatch"));
    }
    Ok(state)
}

// Hold a separate file across atomic replacements of the checkpoint. Windows
// removes it on handle close, including abnormal process termination.
fn acquire_scan_lease(path: &Path) -> io::Result<std::fs::File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(path.with_extension("bin.lock"))
}

fn finish_checkpoint(path: &Path, state: &Checkpoint) -> io::Result<bool> {
    // Ctrl+C can arrive while waiting for an initial thermal cooldown.
    if state.bytes_processed == 0 && state.status == ScanStatus::Interrupted {
        return Ok(false);
    }
    checkpoint::save(path, state)?;
    Ok(true)
}

fn refresh_after_scan(
    drive: &mut DriveStorageReport,
    unique: bool,
    inspect_again: impl FnOnce(u32) -> io::Result<DriveStorageReport>,
) {
    let stale = if !unique {
        "SmartRefresh:UnverifiedIdentity"
    } else {
        match inspect_again(drive.device_index) {
            Ok(now)
                if now.serial != drive.serial
                    || now.model != drive.model
                    || now.media_kind != drive.media_kind
                    || now.capacity_bytes != drive.capacity_bytes
                    || now.sector_size != drive.sector_size =>
            {
                "SmartRefresh:DriveChanged"
            }
            Ok(now) if now.ata_smart.is_some() || now.nvme_smart.is_some() => {
                *drive = now;
                return;
            }
            _ => "SmartRefresh:Unavailable",
        }
    };
    drive.warnings.push(stale.into());
    drive.warnings.push("SmartSource:BeforeScan".into());
}

/// The caller provides the validated executable-relative scans directory.
/// Return false from progress to interrupt at the next safe boundary.
pub fn scan_drive(
    index: u32,
    mode: ScanMode,
    directory: &Path,
    resume: bool,
    limit: impl FnOnce(DriveMediaKind) -> Option<i32>,
    progress: impl FnMut(&Checkpoint, Option<i32>) -> bool,
) -> io::Result<DriveStorageReport> {
    scan_drive_with_timeout(index, mode, directory, resume, limit, 3000, progress)
}

pub fn scan_drive_with_timeout(
    index: u32,
    mode: ScanMode,
    directory: &Path,
    resume: bool,
    limit: impl FnOnce(DriveMediaKind) -> Option<i32>,
    timeout_ms: u32,
    progress: impl FnMut(&Checkpoint, Option<i32>) -> bool,
) -> io::Result<DriveStorageReport> {
    scan_selected(
        ScanRequest {
            index,
            expected: None,
            mode,
            resume,
            timeout_ms,
            cancelled: &AtomicBool::new(false),
        },
        directory,
        limit,
        progress,
    )
}

/// Bind user consent to a device and allow cancellation during pending reads.
pub struct ScanRequest<'a> {
    pub index: u32,
    pub expected: Option<&'a DriveStorageReport>,
    pub mode: ScanMode,
    pub resume: bool,
    pub timeout_ms: u32,
    pub cancelled: &'a AtomicBool,
}

pub fn scan_selected(
    request: ScanRequest<'_>,
    directory: &Path,
    limit: impl FnOnce(DriveMediaKind) -> Option<i32>,
    mut progress: impl FnMut(&Checkpoint, Option<i32>) -> bool,
) -> io::Result<DriveStorageReport> {
    let ScanRequest {
        index,
        expected,
        mode,
        resume,
        timeout_ms,
        cancelled,
    } = request;
    if timeout_ms == 0 || timeout_ms == u32::MAX {
        return Err(invalid("BlockTimeout"));
    }
    let mut drive = inspect(index)?;
    if let Some(expected) = expected {
        verify_drive(expected, &drive)?;
    }
    let temp_limit = limit(drive.media_kind).unwrap_or_else(|| temperature_limit(drive.media_kind));
    if !(1..=125).contains(&temp_limit) {
        return Err(invalid("TemperatureLimit"));
    }
    let duplicate = !drive.serial.is_empty() && native::duplicate_serial(&drive)?;
    let unique = !duplicate && !drive.serial.trim().is_empty();
    let file = scan_file(&mut drive, duplicate, resume)?;
    let path = directory.join(file);
    let _lease = acquire_scan_lease(&path)?;
    let mut state = if resume {
        resume_state(&path, &drive, mode)?
    } else {
        Checkpoint::new(&drive, mode)?
    };
    state.sector_size = Some(drive.sector_size);
    let mut published = true;
    let mut last_temp = None;
    if state.status != ScanStatus::Complete {
        let mut saved_at = Instant::now();
        let mut last_phase = state.status;
        let result = scan::run(
            index,
            drive.sector_size,
            unique,
            temp_limit,
            scan::ScanControl {
                timeout_ms,
                cancelled,
            },
            &mut state,
            &mut |current, temp| {
                last_temp = temp;
                // Emit a terminal map once, after the final cell is committed.
                if matches!(
                    current.status,
                    ScanStatus::Complete | ScanStatus::Interrupted
                ) {
                    return Ok(true);
                }
                let keep_going = progress(current, temp);
                if current.bytes_processed > 0
                    && current.status != ScanStatus::Complete
                    && (current.status != last_phase
                        || saved_at.elapsed() >= Duration::from_secs(5))
                {
                    checkpoint::save(&path, current)?;
                    last_phase = current.status;
                    saved_at = Instant::now();
                }
                Ok(keep_going)
            },
        );
        if let Err(err) = result {
            // An open/geometry failure before the first cell must not replace
            // an existing usable checkpoint with an empty file.
            if state.bytes_processed > 0 {
                state.status = ScanStatus::Interrupted;
                checkpoint::save(&path, &state)?;
            }
            let _ = progress(&state, last_temp);
            return Err(err);
        }
        published = finish_checkpoint(&path, &state)?;
        if published {
            refresh_after_scan(&mut drive, unique, native::inspect);
        }
    }
    // Send from memory under the scan lease, including immediate cancellation
    // and resume of a completed checkpoint. Never reopen a possibly replaced file.
    let _ = progress(&state, last_temp);
    let mut summary = state.summary(&path);
    if !published {
        summary.checkpoint_path.clear();
        drive.warnings.push("Checkpoint:NoCompletedCell".into());
    }
    drive.scan = Some(summary);
    drive.warnings.extend(state.warnings);
    drive.warnings.sort();
    drive.warnings.dedup();
    health::evaluate(&mut drive);
    Ok(drive)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_device_or_geometry_invalidates_a_desktop_selection() {
        let a = DriveStorageReport {
            serial: "disk-a".into(),
            model: "model".into(),
            sector_size: 512,
            capacity_bytes: 1 << 30,
            ..Default::default()
        };
        verify_drive(&a, &a).unwrap();
        for b in [
            DriveStorageReport {
                serial: "disk-b".into(),
                ..a.clone()
            },
            DriveStorageReport {
                model: "other".into(),
                ..a.clone()
            },
            DriveStorageReport {
                sector_size: 4096,
                ..a.clone()
            },
            DriveStorageReport {
                capacity_bytes: 1 << 29,
                ..a.clone()
            },
            DriveStorageReport {
                device_index: a.device_index.wrapping_add(1),
                ..a.clone()
            },
        ] {
            assert_eq!(
                verify_drive(&a, &b).unwrap_err().to_string(),
                "DriveChanged"
            );
        }
    }

    #[test]
    fn early_cancel_does_not_replace_previous_checkpoint() {
        let path = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("early-{}.bin", std::process::id()));
        std::fs::File::create_new(&path).unwrap();
        std::fs::write(&path, b"previous").unwrap();
        let cancelled = Checkpoint {
            status: ScanStatus::Interrupted,
            ..Default::default()
        };
        assert!(!finish_checkpoint(&path, &cancelled).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn refresh_requires_matching_drive_and_retains_known_telemetry_on_failure() {
        let mut drive = DriveStorageReport {
            serial: "X".into(),
            nvme_smart: Some(Default::default()),
            ..Default::default()
        };
        let mut fresh = drive.clone();
        fresh.nvme_smart.as_mut().unwrap().media_errors = 2;
        refresh_after_scan(&mut drive, true, |_| Ok(fresh.clone()));
        assert_eq!(drive.nvme_smart.as_ref().unwrap().media_errors, 2);
        fresh.serial = "Y".into();
        refresh_after_scan(&mut drive, true, |_| Ok(fresh));
        assert_eq!(drive.serial, "X");
        assert!(
            drive
                .warnings
                .iter()
                .any(|s| s == "SmartRefresh:DriveChanged")
        );
        refresh_after_scan(&mut drive, true, |_| {
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert!(
            drive
                .warnings
                .iter()
                .any(|s| s == "SmartRefresh:Unavailable")
        );
        refresh_after_scan(&mut drive, false, |_| panic!("identity unverified"));
        assert_eq!(drive.nvme_smart.unwrap().media_errors, 2);
    }

    #[test]
    fn scan_lease_excludes_a_second_writer_across_checkpoint_replacements() {
        let path = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("lease-{}.bin", std::process::id()));
        let drive = DriveStorageReport {
            serial: "LEASE".into(),
            capacity_bytes: 1 << 30,
            sector_size: 512,
            media_kind: DriveMediaKind::Hdd,
            ..Default::default()
        };
        let mut state = Checkpoint::new(&drive, ScanMode::Full).unwrap();
        let lease = acquire_scan_lease(&path).unwrap();
        checkpoint::save(&path, &state).unwrap();
        assert!(acquire_scan_lease(&path).is_err());
        state.elapsed_ms = 5500;
        checkpoint::save(&path, &state).unwrap();
        assert!(acquire_scan_lease(&path).is_err());
        drop(lease);
        let next = acquire_scan_lease(&path).unwrap();
        assert_eq!(checkpoint::load(&path).unwrap(), state);
        drop(next);
        assert!(!path.with_extension("bin.lock").try_exists().unwrap());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn shared_controller_serial_never_selects_a_sibling_checkpoint() {
        let mut drive = DriveStorageReport {
            serial: "shared".into(),
            ..Default::default()
        };
        assert_eq!(scan_file(&mut drive, false, false).unwrap(), "shared.bin");
        let first = scan_file(&mut drive, true, false).unwrap();
        drive.device_index = 1;
        let second = scan_file(&mut drive, true, false).unwrap();
        assert_ne!(first, second);
        assert_ne!(first, "shared.bin");
        assert_eq!(
            scan_file(&mut drive, true, true).unwrap_err().to_string(),
            "AmbiguousDriveSerial"
        );
    }

    #[test]
    fn refuses_cross_drive_or_mismatched_resume_even_if_layout_is_identical() {
        let path = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("resume-{}.bin", std::process::id()));
        let mut drive = DriveStorageReport {
            serial: "D42".into(),
            capacity_bytes: 1 << 30,
            sector_size: 512,
            media_kind: DriveMediaKind::Nvme,
            ..Default::default()
        };
        let state = Checkpoint::new(&drive, ScanMode::Full).unwrap();
        checkpoint::save(&path, &state).unwrap();
        assert_eq!(resume_state(&path, &drive, ScanMode::Full).unwrap(), state);
        assert!(resume_state(&path, &drive, ScanMode::AllocatedOnly).is_err());
        drive.serial = "D43".into();
        assert!(resume_state(&path, &drive, ScanMode::Full).is_err());
        drive.serial.clear();
        assert!(resume_state(&path, &drive, ScanMode::Full).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
