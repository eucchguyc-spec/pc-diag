use diag_model::{CellGrade, DriveMediaKind, DriveStorageReport, ScanMode, ScanStatus};
use diag_storage::Checkpoint;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
#[derive(Debug, Clone, Copy)]
pub struct SurfaceCell {
    pub first_lba: u64,
    pub last_lba: u64,
    pub grade: CellGrade,
    pub max_read_ms: Option<f64>,
    /// Positive evidence only. Old checkpoints do not store the full retry history.
    pub reverified: bool,
}

#[derive(Debug, Clone)]
pub struct SurfaceMap {
    pub drive_index: u32,
    pub model: String,
    pub media_kind: DriveMediaKind,
    pub elapsed_ms: u64,
    pub mode: ScanMode,
    pub status: ScanStatus,
    pub sector_size: Option<u32>,
    pub cooling: bool,
    pub map_version: u64,
    pub cells: Arc<[SurfaceCell]>,
    pub bytes_total: u64,
    pub bytes_processed: u64,
    pub bytes_scanned: u64,
    pub speed_mbps: f64,
    pub temperature_c: Option<i32>,
    pub reverified_false_positives: u32,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
}
impl SurfaceMap {
    pub(crate) fn build(
        s: &Checkpoint,
        drive: Option<&DriveStorageReport>,
        temperature_c: Option<i32>,
        previous: Option<&Self>,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let sector_size = s
            .sector_size
            .or_else(|| drive.map(|d| d.sector_size))
            .filter(|n| n.is_power_of_two() && (512..=65536).contains(n));
        let sector = u64::from(sector_size.unwrap_or(1));
        let latency = |i: usize| s.max_read_ms.get(i).copied().flatten();
        let unchanged = previous.filter(|p| {
            p.cells.len() == s.cells.len()
                && p.sector_size == sector_size
                && p.bytes_processed == s.bytes_processed
                && p.cells
                    .iter()
                    .enumerate()
                    .all(|(i, c)| c.grade == s.cells[i] && c.max_read_ms == latency(i))
        });
        let (map_version, cells) = if let Some(p) = unchanged {
            (p.map_version, p.cells.clone())
        } else {
            let v = s
                .cells
                .iter()
                .enumerate()
                .map(|(i, &grade)| {
                    let offset = (i as u64).saturating_mul(s.bytes_per_cell);
                    let end = offset.saturating_add(s.bytes_per_cell).min(s.bytes_total);
                    let reverified = matches!(grade, CellGrade::Severe | CellGrade::Damaged)
                        || (matches!(
                            grade,
                            CellGrade::Excellent
                                | CellGrade::Good
                                | CellGrade::Normal
                                | CellGrade::Poor
                        ) && previous
                            .and_then(|p| p.cells.get(i))
                            .is_some_and(|c| c.reverified || c.grade == CellGrade::Suspect));
                    SurfaceCell {
                        first_lba: offset / sector,
                        last_lba: end.saturating_sub(1) / sector,
                        grade,
                        max_read_ms: latency(i),
                        reverified,
                    }
                })
                .collect::<Vec<_>>();
            (NEXT.fetch_add(1, Ordering::Relaxed), Arc::from(v))
        };
        let stats = s.summary(Path::new(""));
        Self {
            drive_index: drive.map_or(u32::MAX, |d| d.device_index),
            model: drive.map_or_else(|| s.serial.clone(), |d| d.model.clone()),
            media_kind: s.media_kind,
            elapsed_ms: s.elapsed_ms,
            mode: s.mode,
            status: s.status,
            sector_size,
            cooling: s.cooling,
            map_version,
            cells,
            bytes_total: s.bytes_total,
            bytes_processed: s.bytes_processed,
            bytes_scanned: s.bytes_scanned,
            temperature_c,
            speed_mbps: if s.elapsed_ms > 0 {
                s.bytes_scanned as f64 / s.elapsed_ms as f64 / 1000.
            } else {
                0.
            },
            reverified_false_positives: s.reverified_false_positives,
            p50_ms: stats.p50_ms,
            p95_ms: stats.p95_ms,
        }
    }

    pub(crate) fn open(path: &Path, drives: &[DriveStorageReport]) -> std::io::Result<Self> {
        let state = diag_storage::checkpoint::load(path)?;
        let mut matches = drives.iter().filter(|d| {
            !state.serial.trim().is_empty()
                && state.serial == d.serial
                && state.bytes_total == d.capacity_bytes
                && state.media_kind == d.media_kind
                && state.sector_size.is_none_or(|v| v == d.sector_size)
        });
        let drive = matches.next().filter(|_| matches.next().is_none());
        Ok(Self::build(&state, drive, None, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verification_evidence_survives_later_revisions_without_guessing_on_reload() {
        let mut state = Checkpoint {
            media_kind: DriveMediaKind::Nvme,
            status: ScanStatus::Verifying,
            elapsed_ms: 1500,
            cells: vec![CellGrade::Suspect, CellGrade::Suspect, CellGrade::Poor],
            ..Default::default()
        };
        let a = SurfaceMap::build(&state, None, None, None);
        assert_eq!(a.media_kind, DriveMediaKind::Nvme);
        assert_eq!(a.elapsed_ms, 1500);
        assert!(!a.cells[0].reverified);
        state.cells[0] = CellGrade::Poor;
        let b = SurfaceMap::build(&state, None, None, Some(&a));
        state.cells[1] = CellGrade::Damaged;
        let c = SurfaceMap::build(&state, None, None, Some(&b));
        assert!(c.cells[0].reverified && c.cells[1].reverified);
        assert!(!c.cells[2].reverified);
        let loaded = SurfaceMap::build(&state, None, None, None);
        assert!(!loaded.cells[0].reverified && loaded.cells[1].reverified);
    }
    #[test]
    fn last_sector_and_map_revisions_track_only_changed_cells() {
        let mut state = Checkpoint {
            bytes_total: 1049088,
            bytes_per_cell: 1048576,
            sector_size: Some(512),
            cells: vec![CellGrade::Good, CellGrade::Unscanned],
            ..Default::default()
        };
        let a = SurfaceMap::build(&state, None, None, None);
        assert_eq!(a.cells[1].first_lba, 2048);
        assert_eq!(a.cells[1].last_lba, 2048);
        let b = SurfaceMap::build(&state, None, Some(70), Some(&a));
        assert_eq!(a.map_version, b.map_version);
        assert!(Arc::ptr_eq(&a.cells, &b.cells));
        state.cells[1] = CellGrade::Poor;
        state.max_read_ms = vec![None, Some(12.38)];
        let c = SurfaceMap::build(&state, None, None, Some(&b));
        assert_ne!(c.map_version, b.map_version);
        assert_eq!(c.cells[1].max_read_ms, Some(12.38));
    }
}
