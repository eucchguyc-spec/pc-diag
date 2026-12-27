//! One physical disk, one scan or benchmark, including other CLI/UI processes.
use crate::{DiagController, DiagEvent, TaskHandle};
use diag_model::{BenchConfig, DriveBenchmarkReport, DriveStorageReport, SystemSnapshot};
use std::{
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    sync::atomic::Ordering,
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, SetLastError},
        System::Threading::CreateMutexW,
    },
    core::PCWSTR,
};

/// The lifetime of the kernel object is the reservation. No thread owns the
/// mutex, so the guard can safely move from the caller to a background worker.
#[derive(Debug)]
#[must_use = "keep the drive lease until the operation has finished"]
pub struct DriveLease {
    _handle: OwnedHandle,
    _shared: crate::heavy::HeavyLease,
}

impl DiagController {
    /// Reserve a drive without waiting, creating files or contacting the drive.
    /// CLI scan callers use this same path before entering the storage library.
    pub fn acquire_drive(index: u32) -> io::Result<DriveLease> {
        let shared = crate::heavy::HeavyLease::shared()?;
        let name: Vec<u16> = format!(r"Global\pc-diag.Storage.PhysicalDrive{index}")
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: name is NUL-terminated and live throughout CreateMutexW.
        // Check the per-thread status immediately, including on success.
        let (raw, status) = unsafe {
            SetLastError(ERROR_SUCCESS);
            let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()));
            (handle, GetLastError())
        };
        let handle = raw.map_err(io::Error::other)?;
        // SAFETY: successful creation or opening returns a new non-inheritable
        // handle, closed once by OwnedHandle, including the contention branch.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        if status == ERROR_ALREADY_EXISTS {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("Storage:DriveBusy:PhysicalDrive{index}"),
            ));
        }
        Ok(DriveLease {
            _handle: handle,
            _shared: shared,
        })
    }

    pub fn list_volumes(&self, index: u32) -> io::Result<TaskHandle> {
        TaskHandle::start("diag-volumes", move |_, _| {
            diag_storage::enumerate_drive_volumes(index).map(|list| DiagEvent::Volumes(index, list))
        })
    }

    pub fn start_drive_benchmark(&self, config: BenchConfig) -> io::Result<TaskHandle> {
        self.benchmark_task(None, config)
    }

    /// Bind the request to the selected identity in case of a device swap.
    pub fn benchmark_selected(
        &self,
        selected: DriveStorageReport,
        config: BenchConfig,
    ) -> io::Result<TaskHandle> {
        if selected.device_index != config.drive_index {
            return Err(io::Error::other("Storage:DriveChanged"));
        }
        self.benchmark_task(Some(selected), config)
    }

    fn benchmark_task(
        &self,
        selected: Option<DriveStorageReport>,
        mut config: BenchConfig,
    ) -> io::Result<TaskHandle> {
        self.config.validate()?;
        config.validate()?;
        let lease = Self::acquire_drive(config.drive_index)?;
        let settings = self.config.storage.clone();
        let tab = diag_model::NavTab::StorageBenchmark;
        self.start_test_job(tab, "diag-benchmark", move |cancel, sender| {
            let _lease = lease;
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            let mut drive = diag_storage::inspect(config.drive_index)?;
            if let Some(expected) = selected {
                diag_storage::verify_drive(&expected, &drive)?;
                Self::retain_measurements(&mut drive, &expected);
                if config.mode == diag_model::BenchMode::ReadWrite
                    && drive.tags.contains(&diag_model::DiagnosticTag::MediaHealth)
                    && !expected
                        .tags
                        .contains(&diag_model::DiagnosticTag::MediaHealth)
                {
                    return Err(io::Error::other("Bench:MediaHealthChanged:Refresh"));
                }
            }
            config
                .temp_limit_c
                .get_or_insert_with(|| settings.limit(drive.media_kind));
            if cancel.load(Ordering::Acquire) {
                return Ok(DiagEvent::Done);
            }
            let result = diag_storage::benchmark::run(config, &drive, cancel, |update| {
                // Slow consumers may skip previews. Always deliver the final report.
                if sender.len() < 32 {
                    let _ = sender.send(DiagEvent::BenchProgress(Box::new(update)));
                }
            });
            match result {
                Ok(report) => {
                    // Raw workers reopen the device between passes. Reject a
                    // reused disk number before publishing any measurements.
                    if cancel.load(Ordering::Acquire) {
                        return Ok(DiagEvent::Done);
                    }
                    let current = diag_storage::inspect(drive.device_index)?;
                    diag_storage::verify_drive(&drive, &current)?;
                    Ok(DiagEvent::Benchmark(Box::new(report)))
                }
                Err(e)
                    if e.kind() == io::ErrorKind::Interrupted && cancel.load(Ordering::Acquire) =>
                {
                    Ok(DiagEvent::Done)
                }
                Err(e) => Err(e),
            }
        })
    }

    /// A SMART refresh cannot erase confirmed scan failures or attach a
    /// previous disk's benchmark to a replacement in the same slot.
    pub fn retain_measurements(current: &mut DriveStorageReport, prior: &DriveStorageReport) {
        if current.serial.trim().is_empty() || !Self::same_drive(current, prior) {
            return;
        }
        if current.last_benchmark.is_none() {
            current.last_benchmark.clone_from(&prior.last_benchmark);
        }
        if current.scan.is_none() && prior.scan.is_some() {
            current.scan.clone_from(&prior.scan);
            diag_storage::health::evaluate(current);
        }
    }

    pub fn apply_benchmark(
        snapshot: &mut SystemSnapshot,
        report: DriveBenchmarkReport,
    ) -> io::Result<()> {
        let drive = snapshot
            .storage
            .iter_mut()
            .flatten()
            .find(|d| {
                d.device_index == report.config.drive_index
                    && d.model == report.drive_model
                    && d.serial == report.drive_serial
                    && d.media_kind == report.media_kind
            })
            .ok_or_else(|| io::Error::other("Storage:DriveChanged"))?;
        drive.last_benchmark = Some(report);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppConfig, PortablePaths};
    use diag_model::ScanMode;
    use std::time::Duration;

    #[test]
    fn refresh_preserves_damage_from_scan_only_on_the_same_identifiable_disk() {
        use diag_model::{DiagnosticTag, SurfaceScanSummary};
        let old = DriveStorageReport {
            serial: "ABC".into(),
            model: "SSD".into(),
            capacity_bytes: 123456,
            scan: Some(SurfaceScanSummary {
                damaged_cells: 1,
                read_failures: 1,
                ..Default::default()
            }),
            last_benchmark: Some(DriveBenchmarkReport::default()),
            ..Default::default()
        };
        let mut current = DriveStorageReport {
            scan: None,
            last_benchmark: None,
            ..old.clone()
        };
        for serial in ["", "DEF"] {
            let mut other = DriveStorageReport {
                serial: serial.into(),
                ..current.clone()
            };
            DiagController::retain_measurements(&mut other, &old);
            assert!(other.scan.is_none() && other.last_benchmark.is_none());
        }
        DiagController::retain_measurements(&mut current, &old);
        assert!(current.tags.contains(&DiagnosticTag::MediaHealth));
        assert_eq!(current.last_benchmark, old.last_benchmark);
    }

    #[test]
    fn same_disk_rejects_scan_and_benchmark_before_io_and_release_survives_cancellation() {
        // Synthetic indexes. All calls to physical scan/benchmark must fail
        // synchronously at reservation, before launching a worker or making files.
        let index = u32::MAX - std::process::id();
        let ctrl = DiagController::new(AppConfig::default(), PortablePaths::new("."));
        let lease = DiagController::acquire_drive(index).unwrap();
        let task = TaskHandle::start("test-reserve", move |cancel, tx| {
            let _lease = lease;
            let _ = tx.send(DiagEvent::Done);
            while !cancel.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(DiagEvent::Done)
        })
        .unwrap();
        task.events.recv_timeout(Duration::from_secs(2)).unwrap();
        let cfg = BenchConfig {
            drive_index: index,
            ..Default::default()
        };
        let selected = DriveStorageReport {
            device_index: index,
            ..Default::default()
        };
        for request in [
            ctrl.start_surface_scan(index, ScanMode::Full, false),
            ctrl.scan_selected(selected.clone(), ScanMode::AllocatedOnly, true),
            ctrl.start_drive_benchmark(cfg.clone()),
            ctrl.benchmark_selected(selected, cfg),
        ] {
            let err = request.err().expect("conflicting job admitted");
            assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
            assert_eq!(
                err.to_string(),
                format!("Storage:DriveBusy:PhysicalDrive{index}")
            );
        }
        let _other = DiagController::acquire_drive(index - 1).unwrap();
        task.cancel();
        task.join().unwrap();
        let _again = DiagController::acquire_drive(index).unwrap();
    }

    #[test]
    fn completed_report_survives_scan_but_does_not_follow_reused_disk_index() {
        let mut snapshot = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 7, None);
        let drive = DriveStorageReport {
            serial: "S1".into(),
            model: "X".into(),
            ..Default::default()
        };
        snapshot.storage = Some(vec![drive.clone()]);
        let report = DriveBenchmarkReport {
            drive_serial: "S1".into(),
            drive_model: "X".into(),
            ..Default::default()
        };
        DiagController::apply_benchmark(&mut snapshot, report.clone()).unwrap();
        DiagController::apply_scan(&mut snapshot, drive).unwrap();
        let replacement = DriveBenchmarkReport {
            drive_serial: "S2".into(),
            ..report.clone()
        };
        assert!(DiagController::apply_benchmark(&mut snapshot, replacement).is_err());
        assert_eq!(
            snapshot.storage.unwrap()[0].last_benchmark.as_ref(),
            Some(&report)
        );
    }
}
