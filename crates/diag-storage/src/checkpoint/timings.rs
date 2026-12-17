//! Keep the v1 .bin compact. Its optional companion carries the actual sector
//! size and measured per-cell peaks. Never infer a latency from a grade.
use super::{Checkpoint, codec::crc32};
use diag_model::CellGrade;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
const MAGIC: &[u8; 8] = b"PCDGTIM1";

// The main file checks 512-byte alignment since v1 has no sector size.
// A companion claiming a larger sector must also fit the actual read history.
fn valid_geometry(state: &Checkpoint, sector: u32) -> bool {
    let size = u64::from(sector);
    (512..=65536).contains(&sector)
        && sector.is_power_of_two()
        && state.bytes_total.is_multiple_of(size)
        && state.bytes_per_cell.is_multiple_of(size)
        && state.bytes_scanned.is_multiple_of(size)
        && state
            .retries
            .values()
            .all(|r| r.failed_at.is_multiple_of(size) && r.failed_len.is_multiple_of(sector))
}

fn valid_peak(grade: CellGrade, ms: f64) -> bool {
    !matches!(grade, CellGrade::Unscanned | CellGrade::SkippedUnallocated)
        && ms.is_finite()
        && ms >= 0.
}

pub(super) fn path(main: &Path) -> PathBuf {
    let mut name = main.as_os_str().to_owned();
    name.push(".timings");
    PathBuf::from(name)
}
pub(super) fn encode(bin: &[u8], state: &Checkpoint) -> Option<Vec<u8>> {
    let sector = state.sector_size?;
    if state.max_read_ms.len() != state.cells.len() || !valid_geometry(state, sector) {
        return None;
    }
    let mut out = Vec::with_capacity(20 + 8 * state.cells.len());
    out.extend(MAGIC);
    out.extend(bin.last_chunk::<4>()?);
    out.extend(sector.to_le_bytes());
    for (&time, &grade) in state.max_read_ms.iter().zip(&state.cells) {
        if time.is_some_and(|ms| !valid_peak(grade, ms)) {
            return None;
        }
        out.extend(time.unwrap_or(-1.).to_le_bytes());
    }
    out.extend(crc32(&out).to_le_bytes());
    Some(out)
}
fn apply(input: &[u8], bin: &[u8], s: &mut Checkpoint) -> Option<()> {
    if input.len() != 20 + 8 * s.cells.len()
        || input.get(..8)? != MAGIC
        || input.get(8..12)? != bin.last_chunk::<4>()?
    {
        return None;
    }
    let (data, check) = input.split_last_chunk::<4>()?;
    if crc32(data) != u32::from_le_bytes(*check) {
        return None;
    }
    let sector = u32::from_le_bytes(data[12..16].try_into().ok()?);
    if !valid_geometry(s, sector) {
        return None;
    }
    let mut times = Vec::with_capacity(s.cells.len());
    for (raw, &grade) in data[16..].as_chunks::<8>().0.iter().zip(&s.cells) {
        let ms = f64::from_le_bytes(*raw);
        if ms == -1. {
            times.push(None);
        } else if valid_peak(grade, ms) {
            times.push(Some(ms));
        } else {
            return None;
        }
    }
    s.sector_size = Some(sector);
    s.max_read_ms = times;
    Some(())
}
pub(super) fn restore(main: &Path, bin: &[u8], state: &mut Checkpoint) {
    let file = path(main);
    let Ok(meta) = fs::symlink_metadata(&file) else {
        return;
    };
    if !meta.is_file() || meta.len() != 20 + 8 * state.cells.len() as u64 {
        return;
    }
    let mut bytes = Vec::new();
    if let Ok(f) = fs::File::open(file)
        && f.take(meta.len() + 1).read_to_end(&mut bytes).is_ok()
    {
        apply(&bytes, bin, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timings_are_exact_or_unavailable_and_never_cross_snapshots() {
        let mut old = super::super::tests::interrupted();
        let bin = super::super::codec::encode(&old).unwrap();
        let mut s = old.clone();
        s.sector_size = Some(512);
        s.max_read_ms = vec![Some(0.37), None, Some(250.), None, None];
        let mut map = encode(&bin, &s).unwrap();
        for n in 0..map.len() {
            assert!(apply(&map[..n], &bin, &mut old).is_none());
        }
        let mut changed = bin.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(apply(&map, &changed, &mut old).is_none());
        apply(&map, &bin, &mut old).unwrap();
        assert_eq!(old, s);
        map[16] ^= 1;
        assert!(apply(&map, &bin, &mut old).is_none());
    }
}
