//! All offsets are wire offsets. No native structure layout or pointers are used.
//! The v1 header is 76 bytes, immediately followed by the UTF-8 serial and
//! one byte per cell. RS01 stores the resumable statistical state and counters.
//! Optional RV01 holds the original ranges for pending verifications.
//! The final CRC-32/ISO-HDLC covers the entire file except the CRC itself.

use std::io::{self, ErrorKind};

use crate::{Checkpoint, RetryEvidence, grading::SAMPLE_CAPACITY, state::MAX_RETRIES};
use diag_model::{CellGrade, DriveMediaKind, ScanMode, ScanStatus};

const MAGIC: &[u8; 8] = b"PCDIAGSC";
const VERSION: u16 = 1;
const ALLOCATED_ONLY: u16 = 1;
const UNBUFFERED: u16 = 2;
const NO_TEMP: i32 = i32::MIN;
const MAX_CELLS: usize = 131_072;
const MAX_BASELINE: usize = 128;
const MAX_WARNINGS: usize = 4096;
const READ_BYTES: u64 = 1 << 20;
// Version 1 does not store the native sector size. Every supported drive
// uses a power-of-two multiple of 512 bytes.
const MIN_SECTOR: u64 = 512;
pub(super) const MAX_BYTES: usize = 360_000;

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "InvalidCheckpoint")
}

fn validate(s: &Checkpoint) -> io::Result<()> {
    if s.bytes_total == 0
        || s.bytes_per_cell == 0
        || !s.bytes_total.is_multiple_of(MIN_SECTOR)
        || !s.bytes_per_cell.is_multiple_of(MIN_SECTOR)
        || s.columns == 0
        || s.bytes_total.div_ceil(s.bytes_per_cell) != s.cells.len() as u64
        || s.cells.len() > MAX_CELLS
        || s.bytes_processed > s.bytes_total
        || (s.bytes_processed != s.bytes_total
            && !s.bytes_processed.is_multiple_of(s.bytes_per_cell))
        || s.bytes_scanned > s.bytes_processed
        || !s.bytes_scanned.is_multiple_of(MIN_SECTOR)
        || (s.mode == ScanMode::Full && s.bytes_scanned != s.bytes_processed)
        || (matches!(s.status, ScanStatus::Complete | ScanStatus::Verifying)
            && s.bytes_processed != s.bytes_total)
        || s.peak_temp_c == Some(NO_TEMP)
        || !s.baseline_ms_per_mb.is_finite()
        || s.baseline_ms_per_mb < 0.0
        || s.samples.len() as u64 != s.samples_seen.min(SAMPLE_CAPACITY as u64)
        || s.baseline_samples.len() > MAX_BASELINE
        || s.baseline_samples
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.0)
        || s.samples.iter().any(|v| !v.is_finite() || *v < 0.0)
        || s.serial.len() > u16::MAX as usize
        || s.warnings.len() > MAX_WARNINGS
        || s.retries.len() > MAX_RETRIES
        || s.warnings.iter().any(|w| w.len() > u16::MAX as usize)
        || s.warnings.iter().map(|w| 2 + w.len()).sum::<usize>() > u16::MAX as usize
    {
        return Err(invalid());
    }
    let processed = s.bytes_processed.div_ceil(s.bytes_per_cell) as usize;
    let mut damaged = 0;
    let mut eligible = 0;
    let mut scanned_cells = 0u64;
    for (index, grade) in s.cells.iter().enumerate() {
        if (*grade == CellGrade::Unscanned) != (index >= processed)
            || (*grade == CellGrade::Suspect && s.status == ScanStatus::Complete)
            || (*grade == CellGrade::SkippedUnallocated && s.mode == ScanMode::Full)
        {
            return Err(invalid());
        }
        if !matches!(grade, CellGrade::Unscanned | CellGrade::SkippedUnallocated) {
            scanned_cells += 1;
        }
        match grade {
            CellGrade::Damaged => damaged += 1,
            CellGrade::Excellent | CellGrade::Good | CellGrade::Normal | CellGrade::Poor => {
                eligible += 1;
            }
            _ => {}
        }
    }
    if s.read_failures != damaged
        || s.reverified_false_positives > eligible
        || s.bytes_scanned < scanned_cells * MIN_SECTOR
        || (s.bytes_processed < s.bytes_total && (damaged > 0 || s.reverified_false_positives > 0))
    {
        return Err(invalid());
    }
    // Older v1 captures have no RV01, and large suspect lists store only
    // a bounded subset. Validate the evidence that actually exists.
    let mut possible_sample_bytes = s.bytes_scanned;
    for (&index, retry) in &s.retries {
        if s.cells.get(index as usize) != Some(&CellGrade::Suspect) {
            return Err(invalid());
        }
        let offset = retry.failed_at;
        let len = u64::from(retry.failed_len);
        if len == 0 {
            if offset != 0 {
                return Err(invalid());
            }
            continue;
        }
        let start = u64::from(index) * s.bytes_per_cell;
        let end = start.saturating_add(s.bytes_per_cell).min(s.bytes_total);
        if len > READ_BYTES
            || !len.is_multiple_of(MIN_SECTOR)
            || !offset.is_multiple_of(MIN_SECTOR)
            || !(start..end).contains(&offset)
            || len > end - offset
            || (s.mode == ScanMode::Full
                && (!(offset - start).is_multiple_of(READ_BYTES)
                    || len != READ_BYTES.min(end - offset)))
        {
            return Err(invalid());
        }
        // Failed main-pass attempts count towards coverage but cannot
        // simultaneously be successful 1 MiB samples.
        possible_sample_bytes = possible_sample_bytes.checked_sub(len).ok_or_else(invalid)?;
    }
    if s.samples_seen > possible_sample_bytes / READ_BYTES {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn encode(s: &Checkpoint) -> io::Result<Vec<u8>> {
    validate(s)?;
    let flags = (if s.mode == ScanMode::AllocatedOnly {
        ALLOCATED_ONLY
    } else {
        0
    }) | if s.unbuffered { UNBUFFERED } else { 0 };
    let mut out = Vec::with_capacity(
        128 + s.serial.len() + s.cells.len() + 8 * (s.baseline_samples.len() + s.samples.len()),
    );
    out.extend(MAGIC);
    out.extend(VERSION.to_le_bytes());
    out.extend(flags.to_le_bytes());
    out.extend([s.media_kind as u8, s.status as u8, 0, 0]);
    out.extend(s.bytes_total.to_le_bytes());
    out.extend(s.bytes_processed.to_le_bytes());
    out.extend(s.bytes_per_cell.to_le_bytes());
    out.extend((s.cells.len() as u32).to_le_bytes());
    out.extend(s.columns.to_le_bytes());
    out.extend(s.read_failures.to_le_bytes());
    out.extend(s.elapsed_ms.to_le_bytes());
    out.extend(s.baseline_ms_per_mb.to_le_bytes());
    out.extend(s.peak_temp_c.unwrap_or(NO_TEMP).to_le_bytes());
    out.extend(s.thermal_events.to_le_bytes());
    out.extend((s.serial.len() as u16).to_le_bytes());
    out.extend(s.serial.as_bytes());
    // Zero means "no definitive grade". Behind the cursor it denotes a
    // completed first pass awaiting verification. Ahead it is untouched.
    out.extend(s.cells.iter().map(|&cell| match cell {
        CellGrade::Suspect => 0,
        grade => grade as u8,
    }));
    out.extend(b"RS01");
    out.extend(s.bytes_scanned.to_le_bytes());
    out.extend(s.reverified_false_positives.to_le_bytes());
    out.extend(s.samples_seen.to_le_bytes());
    for samples in [&s.baseline_samples, &s.samples] {
        out.extend((samples.len() as u16).to_le_bytes());
        for value in samples {
            out.extend(value.to_le_bytes());
        }
    }
    out.extend((s.warnings.len() as u16).to_le_bytes());
    for warning in &s.warnings {
        out.extend((warning.len() as u16).to_le_bytes());
        out.extend(warning.as_bytes());
    }
    if !s.retries.is_empty() {
        out.extend(b"RV01");
        out.extend((s.retries.len() as u16).to_le_bytes());
        for (index, evidence) in &s.retries {
            out.extend(index.to_le_bytes());
            out.extend(evidence.coverage.to_le_bytes());
            out.extend(evidence.failed_at.to_le_bytes());
            out.extend(evidence.failed_len.to_le_bytes());
        }
    }
    if out.len() + 4 > MAX_BYTES {
        return Err(invalid());
    }
    out.extend(crc32(&out).to_le_bytes());
    Ok(out)
}

struct Decoder<'a>(&'a [u8]);

impl<'a> Decoder<'a> {
    fn take(&mut self, len: usize) -> io::Result<&'a [u8]> {
        let (data, rest) = self.0.split_at_checked(len).ok_or_else(invalid)?;
        self.0 = rest;
        Ok(data)
    }

    fn word<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| invalid())
    }

    fn count(&mut self, max: usize) -> io::Result<usize> {
        let len = usize::from(u16::from_le_bytes(self.word()?));
        if len > max {
            return Err(invalid());
        }
        Ok(len)
    }

    fn text(&mut self) -> io::Result<String> {
        let len = self.count(u16::MAX as usize)?;
        std::str::from_utf8(self.take(len)?)
            .map(str::to_owned)
            .map_err(|_| invalid())
    }

    fn samples(&mut self, max: usize) -> io::Result<Vec<f64>> {
        let len = self.count(max)?;
        (0..len)
            .map(|_| self.word().map(f64::from_le_bytes))
            .collect()
    }
}

pub(super) fn decode(bytes: &[u8]) -> io::Result<Checkpoint> {
    if bytes.len() > MAX_BYTES {
        return Err(invalid());
    }
    let (body, crc) = bytes.split_last_chunk().ok_or_else(invalid)?;
    if crc32(body) != u32::from_le_bytes(*crc) {
        return Err(invalid());
    }
    let mut input = Decoder(body);
    if input.take(8)? != MAGIC || u16::from_le_bytes(input.word()?) != VERSION {
        return Err(invalid());
    }
    let flags = u16::from_le_bytes(input.word()?);
    let [media, status, reserved_a, reserved_b] = input.word()?;
    if flags & !(ALLOCATED_ONLY | UNBUFFERED) != 0 || reserved_a != 0 || reserved_b != 0 {
        return Err(invalid());
    }
    let media_kind = match media {
        0 => DriveMediaKind::Unknown,
        1 => DriveMediaKind::Nvme,
        2 => DriveMediaKind::SataSsd,
        3 => DriveMediaKind::Hdd,
        _ => return Err(invalid()),
    };
    let status = match status {
        0 => ScanStatus::Scanning,
        1 => ScanStatus::Verifying,
        2 => ScanStatus::Interrupted,
        3 => ScanStatus::Complete,
        _ => return Err(invalid()),
    };
    let bytes_total = u64::from_le_bytes(input.word()?);
    let bytes_processed = u64::from_le_bytes(input.word()?);
    let bytes_per_cell = u64::from_le_bytes(input.word()?);
    let count = u32::from_le_bytes(input.word()?) as usize;
    if count > MAX_CELLS
        || bytes_per_cell == 0
        || bytes_total.div_ceil(bytes_per_cell) != count as u64
    {
        return Err(invalid());
    }
    let columns = u16::from_le_bytes(input.word()?);
    let read_failures = u32::from_le_bytes(input.word()?);
    let elapsed_ms = u64::from_le_bytes(input.word()?);
    let baseline_ms_per_mb = f64::from_le_bytes(input.word()?);
    let peak = i32::from_le_bytes(input.word()?);
    let thermal_events = u32::from_le_bytes(input.word()?);
    let serial = input.text()?;
    let cursor = bytes_processed.div_ceil(bytes_per_cell);
    let cells = input
        .take(count)?
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            Ok(match byte {
                0 if (index as u64) < cursor => CellGrade::Suspect,
                0 => CellGrade::Unscanned,
                1 => CellGrade::Excellent,
                2 => CellGrade::Good,
                3 => CellGrade::Normal,
                4 => CellGrade::Poor,
                5 => CellGrade::Severe,
                6 => CellGrade::Damaged,
                7 => CellGrade::SkippedUnallocated,
                _ => return Err(invalid()),
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    if input.take(4)? != b"RS01" {
        return Err(invalid());
    }
    let bytes_scanned = u64::from_le_bytes(input.word()?);
    let reverified_false_positives = u32::from_le_bytes(input.word()?);
    let samples_seen = u64::from_le_bytes(input.word()?);
    let baseline_samples = input.samples(MAX_BASELINE)?;
    let samples = input.samples(SAMPLE_CAPACITY)?;
    let warnings = (0..input.count(MAX_WARNINGS)?)
        .map(|_| input.text())
        .collect::<io::Result<_>>()?;
    let mut retries = std::collections::BTreeMap::new();
    if !input.0.is_empty() {
        if input.take(4)? != b"RV01" {
            return Err(invalid());
        }
        for _ in 0..input.count(MAX_RETRIES)? {
            let index = u32::from_le_bytes(input.word()?);
            let evidence = RetryEvidence {
                coverage: u64::from_le_bytes(input.word()?),
                failed_at: u64::from_le_bytes(input.word()?),
                failed_len: u32::from_le_bytes(input.word()?),
            };
            if retries.insert(index, evidence).is_some() {
                return Err(invalid());
            }
        }
    }
    if !input.0.is_empty() {
        return Err(invalid());
    }
    let state = Checkpoint {
        media_kind,
        mode: if flags & ALLOCATED_ONLY != 0 {
            ScanMode::AllocatedOnly
        } else {
            ScanMode::Full
        },
        unbuffered: flags & UNBUFFERED != 0,
        bytes_total,
        bytes_processed,
        bytes_per_cell,
        columns,
        read_failures,
        elapsed_ms,
        baseline_ms_per_mb,
        peak_temp_c: (peak != NO_TEMP).then_some(peak),
        thermal_events,
        serial,
        status,
        cells,
        bytes_scanned,
        reverified_false_positives,
        baseline_samples,
        samples,
        samples_seen,
        warnings,
        retries,
        ..Default::default()
    };
    validate(&state)?;
    Ok(state)
}

pub(super) fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut n = i as u32;
            let mut k = 0;
            while k < 8 {
                n = if n & 1 == 1 {
                    (n >> 1) ^ 0xedb8_8320
                } else {
                    n >> 1
                };
                k += 1;
            }
            table[i] = n;
            i += 1;
        }
        table
    };
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (crc >> 8) ^ TABLE[usize::from((crc as u8) ^ byte)]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recalculate_crc(bytes: &mut [u8]) {
        let len = bytes.len() - 4;
        let new_crc = crc32(&bytes[..len]);
        bytes[len..].copy_from_slice(&new_crc.to_le_bytes());
    }

    #[test]
    fn crc_matches_iso_hdlc_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn reject_invalid_lengths_and_tags_even_with_valid_crc() {
        let valid = encode(&crate::checkpoint::tests::interrupted()).unwrap();
        for (offset, n) in [
            (0, 0),
            (8, 2),
            (10, 4),
            (12, 5),
            (13, 9),
            (14, 1),
            (43, 0xff),
            (75, 0xff),
            (76, 0xff),
        ] {
            let mut bytes = valid.clone();
            bytes[offset] = n;
            recalculate_crc(&mut bytes);
            assert!(decode(&bytes).is_err(), "offset {offset}");
        }
    }

    #[test]
    fn reject_malformed_retry_extensions_even_with_valid_crc() {
        let valid = encode(&crate::checkpoint::tests::pending_retries()).unwrap();
        let start = valid.len() - 4 - (6 + 2 * 24);
        let first = start + 6;
        let second = first + 24;
        for (offset, value) in [
            (start, 0),
            (start + 5, 3),      // count exceeds the bound
            (first, 0),          // completed cell
            (first, 4),          // duplicate evidence
            (first + 12, 1),     // failed_at set for a slow-only retry
            (first + 22, 17),    // failure larger than 1 MiB
            (second, 5),         // beyond the cell array
            (second + 14, 0x30), // failure begins in the preceding cell
            (second + 21, 0),    // zero size with non-zero offset
            (second + 21, 1),    // partial sector
            (second + 21, 4),    // exceeds final short cell
        ] {
            let mut bytes = valid.clone();
            bytes[offset] = value;
            recalculate_crc(&mut bytes);
            assert!(decode(&bytes).is_err(), "offset {offset}, value {value}");
        }
        let mut overflow = valid.clone();
        overflow[second + 12..second + 20].copy_from_slice(&(u64::MAX - 511).to_le_bytes());
        recalculate_crc(&mut overflow);
        assert!(decode(&overflow).is_err());
        for end in (start + 1)..(valid.len() - 4) {
            let mut truncated = valid[..end + 4].to_vec();
            recalculate_crc(&mut truncated);
            assert!(decode(&truncated).is_err(), "truncated at {end}");
        }
    }
}
