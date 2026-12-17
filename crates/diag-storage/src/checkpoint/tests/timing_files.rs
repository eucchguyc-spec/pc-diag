//! Cross-file checks for the UI's optional surface-map telemetry.
//! Fixtures are regular files beside the test binary. No physical device is opened.
use super::*;
use std::path::PathBuf;

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> io::Result<Self> {
        let folder = std::env::current_exe()?
            .with_file_name(format!("timing-{name}-{}", std::process::id()));
        fs::create_dir(&folder)?;
        Ok(Self(folder.join(file_name("實測 4K"))))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(timings::path(&self.0));
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir(self.0.parent().unwrap());
    }
}

fn overwrite(bytes: &[u8], offset: usize, replacement: &[u8]) -> Vec<u8> {
    let mut result = bytes.to_owned();
    result[offset..offset + replacement.len()].copy_from_slice(replacement);
    let end = result.len() - 4;
    let crc = codec::crc32(&result[..end]);
    result[end..].copy_from_slice(&crc.to_le_bytes());
    result
}

fn with_timings() -> Checkpoint {
    Checkpoint {
        max_read_ms: vec![Some(0.0), None, Some(225.03), None, None],
        sector_size: Some(512),
        ..interrupted()
    }
}

#[test]
fn legacy_and_interrupted_pair_updates_keep_only_matched_telemetry() -> io::Result<()> {
    let fixture = Fixture::new("pair")?;
    let path = &fixture.0;
    let sidecar = timings::path(path);
    let mut state = with_timings();
    save(path, &state)?;
    assert_eq!(load(path)?, state);
    let previous = fs::read(&sidecar)?;
    state.elapsed_ms += 20;
    state.max_read_ms[2] = Some(283.125);
    save(path, &state)?;
    assert_eq!(load(path)?, state);

    // A power loss between publishing the new bin and replacing its companion.
    fs::write(&sidecar, previous)?;
    let legacy = Checkpoint {
        elapsed_ms: state.elapsed_ms,
        ..interrupted()
    };
    assert_eq!(load(path)?, legacy);
    fs::remove_file(sidecar)?;
    assert_eq!(load(path)?, legacy);
    Ok(())
}

#[test]
fn crc_valid_impossible_measurements_discard_companion_as_a_unit() -> io::Result<()> {
    let fixture = Fixture::new("peaks")?;
    let path = &fixture.0;
    save(path, &with_timings())?;
    let sidecar = timings::path(path);
    let valid = fs::read(&sidecar)?;
    for (index, value) in [
        (0, f64::NAN),
        (0, f64::INFINITY),
        (2, f64::NEG_INFINITY),
        (2, -0.125),
        (1, 2.0), // skipped cell
        (4, 0.0), // untouched final cell, even zero would invent a reading
    ] {
        fs::write(
            &sidecar,
            overwrite(&valid, 16 + 8 * index, &value.to_le_bytes()),
        )?;
        assert_eq!(load(path)?, interrupted());
    }
    for sector in [0_u32, 256, 768, 4096, 131_072] {
        fs::write(&sidecar, overwrite(&valid, 12, &sector.to_le_bytes()))?;
        assert_eq!(load(path)?, interrupted());
    }
    let mut extra = valid;
    extra.push(0);
    fs::write(sidecar, extra)?;
    assert_eq!(load(path)?, interrupted());
    Ok(())
}

#[test]
fn larger_claimed_sector_must_fit_scanned_bytes_and_retry_ranges() -> io::Result<()> {
    let fixture = Fixture::new("retry")?;
    let path = &fixture.0;
    let sidecar = timings::path(path);
    for (extra, shift, size, accept) in [
        (0, 0, 4096, true),
        (512, 0, 4096, false),
        (0, 512, 4096, false),
        (0, 0, 512, false),
    ] {
        let mut state = Checkpoint {
            bytes_total: 5 << 20,
            bytes_processed: 5 << 20,
            bytes_scanned: (3 << 20) + extra,
            ..pending_retries()
        };
        let retry = state.retries.get_mut(&4).unwrap();
        retry.failed_at += shift;
        retry.failed_len = size;
        let mut measured = state.clone();
        measured.sector_size = Some(512);
        measured.max_read_ms = vec![Some(0.11), None, Some(225.), Some(3.), None];
        save(path, &measured)?;
        assert_eq!(load(path)?, measured);
        let data = fs::read(&sidecar)?;
        fs::write(&sidecar, overwrite(&data, 12, &4096_u32.to_le_bytes()))?;
        measured.sector_size = Some(4096);
        assert_eq!(load(path)?, if accept { measured } else { state });
    }
    Ok(())
}

#[test]
fn crc_valid_partial_sector_geometry_is_rejected_even_without_companion() {
    let s = pending_retries();
    let bin = codec::encode(&s).unwrap();
    // The capture's cursor is at EOF. Keep geometry and count mutually
    // consistent so validation has to check minimum sector alignment.
    let total = (s.bytes_total + 1).to_le_bytes();
    let partial_end = overwrite(&overwrite(&bin, 16, &total), 24, &total);
    let partial_cell = overwrite(&bin, 32, &(s.bytes_per_cell - 1).to_le_bytes());
    assert!(codec::decode(&partial_end).is_err());
    assert!(codec::decode(&partial_cell).is_err());
}

#[test]
fn maximum_aligned_capacity_roundtrips_without_rounding_the_last_sector() -> io::Result<()> {
    for sector_size in [512, 4096, 65536] {
        let sector = u64::from(sector_size);
        let drive = diag_model::DriveStorageReport {
            sector_size,
            capacity_bytes: u64::MAX - (sector - 1),
            ..Default::default()
        };
        let s = Checkpoint::new(&drive, ScanMode::Full)?;
        let n = s.cells.len() as u64;
        assert!((1..=120_000).contains(&n));
        let start = (n - 1).checked_mul(s.bytes_per_cell).unwrap();
        let tail = s.bytes_total - start;
        assert!(tail.is_multiple_of(sector) && (sector..=s.bytes_per_cell).contains(&tail));
        assert_eq!(codec::decode(&codec::encode(&s)?)?, s);
    }
    Ok(())
}
