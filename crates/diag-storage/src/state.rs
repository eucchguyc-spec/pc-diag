use crate::grading::Reservoir;
use diag_model::{
    CellGrade, DriveMediaKind, DriveStorageReport, ScanMode, ScanStatus, SurfaceScanSummary,
};
use std::{io, path::Path};

// At most 12 KiB of optional evidence in a v1 checkpoint. Beyond this limit
// a single failed verification read cannot establish a repeated error.
pub(crate) const MAX_RETRIES: usize = 512;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct RetryEvidence {
    pub coverage: u64,
    pub failed_at: u64,
    /// Zero means the original read was only slow.
    pub failed_len: u32,
}

/// In-memory scan state. A pending verification is separate from confirmed damage.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checkpoint {
    pub media_kind: DriveMediaKind,
    pub mode: ScanMode,
    pub unbuffered: bool,
    pub bytes_total: u64,
    /// End of the last complete main-pass cell, including skipped ranges.
    pub bytes_processed: u64,
    pub bytes_per_cell: u64,
    pub columns: u16,
    pub read_failures: u32,
    pub elapsed_ms: u64,
    pub baseline_ms_per_mb: f64,
    pub peak_temp_c: Option<i32>,
    pub thermal_events: u32,
    pub serial: String,
    pub status: ScanStatus,
    pub cells: Vec<CellGrade>,
    /// Optional timing companion. Empty for legacy checkpoints.
    pub max_read_ms: Vec<Option<f64>>,
    pub sector_size: Option<u32>,
    pub cooling: bool,
    /// Bytes covered during the main pass, excluding unallocated ranges.
    pub bytes_scanned: u64,
    pub reverified_false_positives: u32,
    pub baseline_samples: Vec<f64>,
    pub samples: Vec<f64>,
    pub samples_seen: u64,
    pub warnings: Vec<String>,
    pub retries: std::collections::BTreeMap<u32, RetryEvidence>,
}

impl Checkpoint {
    /// Aim for at most 120,000 cells. Never split a 1 MiB read just to fill a grid.
    pub fn new(drive: &DriveStorageReport, mode: ScanMode) -> io::Result<Self> {
        const MIB: u64 = 1 << 20;
        let capacity = drive.capacity_bytes;
        let sector = u64::from(drive.sector_size);
        if capacity == 0
            || !sector.is_power_of_two()
            || !(512..=65536).contains(&sector)
            || !capacity.is_multiple_of(sector)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "InvalidGeometry",
            ));
        }
        let bytes_per_cell = capacity.div_ceil(120_000).div_ceil(MIB) * MIB;
        let count = capacity.div_ceil(bytes_per_cell) as usize;
        Ok(Self {
            serial: drive.serial.clone(),
            media_kind: drive.media_kind,
            bytes_total: capacity,
            bytes_per_cell,
            columns: 240,
            cells: vec![CellGrade::Unscanned; count],
            mode,
            ..Self::default()
        })
    }

    pub fn summary(&self, path: &Path) -> SurfaceScanSummary {
        let stats = Reservoir::restore(self.samples.clone(), self.samples_seen)
            .stats(self.read_failures, self.media_kind == DriveMediaKind::Nvme);
        let mut damaged = 0;
        let mut slow = 0;
        let mut pending = 0;
        let mut skipped = 0;
        for cell in &self.cells {
            match cell {
                CellGrade::Damaged => damaged += 1,
                CellGrade::Poor | CellGrade::Severe => slow += 1,
                CellGrade::Suspect => pending += 1,
                CellGrade::SkippedUnallocated => skipped += 1,
                _ => {}
            }
        }
        SurfaceScanSummary {
            mode: self.mode,
            status: self.status,
            bytes_total: self.bytes_total,
            bytes_processed: self.bytes_processed,
            bytes_scanned: self.bytes_scanned,
            cell_count: self.cells.len() as u32,
            bytes_per_cell: self.bytes_per_cell,
            p50_ms: stats.p50_seq_1mb_ms,
            p95_ms: stats.p95_seq_1mb_ms,
            cv: stats.coefficient_of_variation,
            slow_ratio: stats.slow_ratio,
            damaged_cells: damaged,
            slow_cells: slow,
            pending_cells: pending,
            skipped_cells: skipped,
            samples_seen: self.samples_seen,
            samples_retained: self.samples.len() as u32,
            read_failures: self.read_failures,
            reverified_false_positives: self.reverified_false_positives,
            thermal_throttle_events: self.thermal_events,
            peak_temp_c: self.peak_temp_c,
            checkpoint_path: path.display().to_string(),
            elapsed_ms: self.elapsed_ms,
            unbuffered: self.unbuffered,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_covers_the_last_sector_without_exceeding_target_cells() {
        for bytes in [512, 1_048_576, 120_000 << 20, 4_000_000_000_000, 1 << 60] {
            let drive = DriveStorageReport {
                capacity_bytes: bytes,
                sector_size: 512,
                ..Default::default()
            };
            let state = Checkpoint::new(&drive, ScanMode::Full).unwrap();
            let count = state.cells.len() as u64;
            assert!((1..=120_000).contains(&count));
            assert!(state.bytes_per_cell.is_multiple_of(1 << 20));
            assert!(state.bytes_per_cell * count >= bytes);
            assert!(state.bytes_per_cell * (count - 1) < bytes);
        }
    }

    #[test]
    fn pending_verification_and_skipped_cells_do_not_count_as_damage() {
        use CellGrade::*;
        let state = Checkpoint {
            cells: vec![Suspect, SkippedUnallocated, Poor, Severe, Damaged],
            samples: vec![1.0, 1.0, 5.0, 1.0],
            samples_seen: 4,
            read_failures: 1,
            ..Checkpoint::default()
        };
        let scan = state.summary(Path::new("scan.bin"));
        assert_eq!((scan.damaged_cells, scan.slow_cells), (1, 2));
        assert_eq!((scan.pending_cells, scan.skipped_cells), (1, 1));
        assert_eq!((scan.samples_seen, scan.samples_retained), (4, 4));
        assert_eq!(scan.p50_ms, Some(1.0));
        assert_eq!(scan.slow_ratio, 0.25);
    }
}
