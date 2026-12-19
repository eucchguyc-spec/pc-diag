//! Read-only surface diagnostics, SMART and isolated filesystem benchmarks.
#[cfg(windows)]
pub mod benchmark;
#[cfg(windows)]
mod volumes;
#[cfg(windows)]
pub use volumes::enumerate_drive_volumes;
pub mod checkpoint;
pub mod grading;
pub mod health;
mod state;
pub use state::{Checkpoint, RetryEvidence};
#[cfg(windows)]
mod interrupt;
#[cfg(windows)]
pub use interrupt::ConsoleStop;
#[cfg(windows)]
mod api;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod reader;
#[cfg(any(windows, test))]
mod scan;

/// Fast monitoring inventory. Discovery is infrequent, SMART samples are fresh.
#[cfg(windows)]
#[derive(Default)]
pub struct SensorDrives {
    indices: Vec<u32>,
    discovery: Option<std::time::Instant>,
    ata_stats: native::StatisticsCache,
}
#[cfg(windows)]
impl SensorDrives {
    pub fn sample(&mut self) -> Vec<diag_model::DriveStorageReport> {
        if self
            .discovery
            .is_none_or(|last| last.elapsed() >= std::time::Duration::from_secs(10))
        {
            if let Ok(indices) = native::sensor_indices() {
                self.ata_stats.retain(&indices);
                self.indices = indices;
            }
            self.discovery = Some(std::time::Instant::now());
        }
        self.indices
            .iter()
            .map(|&device_index| {
                let mut disk = native::sensor_read(device_index, &mut self.ata_stats)
                    .unwrap_or_else(|_| diag_model::DriveStorageReport {
                        device_index,
                        ..Default::default()
                    });
                health::evaluate(&mut disk);
                disk
            })
            .collect()
    }
}
#[cfg(windows)]
pub use api::{
    ScanRequest, inspect, list, scan_drive, scan_drive_with_timeout, scan_selected, self_test,
    short_test_status, start_short_test, temperature_limit, verify_drive,
};
