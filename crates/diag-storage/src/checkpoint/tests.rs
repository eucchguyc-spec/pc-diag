use super::*;
use crate::{RetryEvidence, state::MAX_RETRIES};
use diag_model::{CellGrade::*, DriveMediaKind, ScanMode, ScanStatus};

mod timing_files;

pub(super) fn interrupted() -> Checkpoint {
    Checkpoint {
        media_kind: DriveMediaKind::Nvme,
        mode: ScanMode::AllocatedOnly,
        unbuffered: true,
        bytes_total: 4 * 1_048_576 + 512,
        bytes_processed: 3 * 1_048_576,
        bytes_per_cell: 1_048_576,
        columns: 240,
        read_failures: 0,
        elapsed_ms: 192,
        baseline_ms_per_mb: 0.3,
        peak_temp_c: Some(71),
        thermal_events: 1,
        serial: "SN-裝置".into(),
        status: ScanStatus::Interrupted,
        cells: vec![Excellent, SkippedUnallocated, Suspect, Unscanned, Unscanned],
        bytes_scanned: 2 * 1_048_576,
        reverified_false_positives: 0,
        baseline_samples: vec![0.3],
        samples: vec![0.3, 225.0],
        samples_seen: 2,
        warnings: vec!["BitmapFallback".into(), "NoTemperature".into()],
        retries: Default::default(),
        ..Default::default()
    }
}

pub(super) fn pending_retries() -> Checkpoint {
    let mut state = interrupted();
    // The original slow read produced a sample. The final sector failed
    // instead, and the allocated fragment in the fourth cell was only 512 B.
    state.bytes_processed = state.bytes_total;
    state.bytes_scanned += 1024;
    state.cells[3..].copy_from_slice(&[Good, Suspect]);
    state.retries.insert(
        2,
        RetryEvidence {
            coverage: 0xfedc_ba98_7654_3210,
            ..Default::default()
        },
    );
    state.retries.insert(
        4,
        RetryEvidence {
            coverage: 0x0123_4567_89ab_cdef,
            failed_at: 4 << 20,
            failed_len: 512,
        },
    );
    state
}

#[test]
fn header_offsets_and_suspect_state_round_trip() {
    let state = interrupted();
    let bytes = codec::encode(&state).unwrap();
    assert_eq!(&bytes[..8], b"PCDIAGSC");
    assert_eq!(&bytes[8..16], &[1, 0, 3, 0, 1, 2, 0, 0]);
    assert_eq!(&bytes[16..24], &state.bytes_total.to_le_bytes());
    assert_eq!(&bytes[40..46], &[5, 0, 0, 0, 240, 0]);
    assert_eq!(&bytes[74..76], &[9, 0]);
    assert_eq!(&bytes[76..85], state.serial.as_bytes());
    assert_eq!(&bytes[85..90], &[1, 7, 0, 0, 0]);
    assert!(!bytes.windows(4).any(|w| w == b"RV01"));
    assert_eq!(codec::decode(&bytes).unwrap(), state);
}

#[test]
fn retries_preserve_slow_and_failed_evidence_including_the_last_sector() {
    let state = pending_retries();
    let bytes = codec::encode(&state).unwrap();
    let start = bytes.len() - 4 - (6 + 2 * 24);
    assert_eq!(&bytes[start..start + 6], b"RV01\x02\x00");
    assert_eq!(codec::decode(&bytes).unwrap(), state);
}

#[test]
fn full_reservoir_and_120000_cells_fit_within_360kb() {
    let mut state = Checkpoint {
        mode: ScanMode::Full,
        status: ScanStatus::Complete,
        bytes_total: 120_000 * (34 << 20),
        bytes_processed: 120_000 * (34 << 20),
        bytes_scanned: 120_000 * (34 << 20),
        bytes_per_cell: 34 << 20,
        cells: vec![Good; 120_000],
        peak_temp_c: None,
        baseline_samples: vec![3.0; 128],
        baseline_ms_per_mb: 3.0,
        samples: vec![3.0; 10_000],
        samples_seen: 4_080_000,
        warnings: vec![],
        ..interrupted()
    };
    let bytes = codec::encode(&state).unwrap();
    assert!((120_000..=360_000).contains(&bytes.len()));
    assert_eq!(codec::decode(&bytes).unwrap(), state);

    state.status = ScanStatus::Verifying;
    state.cells[..=MAX_RETRIES].fill(Suspect);
    state.samples_seen -= MAX_RETRIES as u64;
    for index in 0..MAX_RETRIES as u32 {
        state.retries.insert(
            index,
            RetryEvidence {
                coverage: u64::from(index),
                failed_at: u64::from(index) * state.bytes_per_cell,
                failed_len: 1 << 20,
            },
        );
    }
    let extended = codec::encode(&state).unwrap();
    assert_eq!(extended.len(), bytes.len() + 6 + MAX_RETRIES * 24);
    assert!(extended.len() <= codec::MAX_BYTES);
    assert_eq!(codec::decode(&extended).unwrap(), state);
    state
        .retries
        .insert(MAX_RETRIES as u32, RetryEvidence::default());
    assert!(codec::encode(&state).is_err());
}

#[test]
fn no_truncated_or_bit_flipped_capture_is_accepted() {
    let bytes = codec::encode(&interrupted()).unwrap();
    for i in 0..bytes.len() {
        assert!(codec::decode(&bytes[..i]).is_err());
        let mut corrupt = bytes.clone();
        corrupt[i] ^= 0x80;
        assert!(codec::decode(&corrupt).is_err());
    }
    assert!(codec::decode(&vec![0; codec::MAX_BYTES + 1]).is_err());
}

#[test]
fn scanner_cannot_publish_ambiguous_or_inconsistent_state() {
    let mut before = interrupted();
    before.cells[1] = Unscanned;
    assert!(codec::encode(&before).is_err());
    let mut after = interrupted();
    after.cells[4] = Excellent;
    assert!(codec::encode(&after).is_err());
    let mut bad_stats = interrupted();
    bad_stats.samples[0] = f64::NAN;
    assert!(codec::encode(&bad_stats).is_err());
    let mut partial = interrupted();
    partial.bytes_processed += 512;
    assert!(codec::encode(&partial).is_err());
}

#[test]
fn completed_bytes_and_counts_must_be_possible_for_the_recorded_reads() {
    let mut full = interrupted();
    full.mode = ScanMode::Full;
    full.cells[1] = Good;
    assert!(codec::encode(&full).is_err());
    full.bytes_scanned = full.bytes_processed;
    assert!(codec::encode(&full).is_ok());

    let mut sampled = interrupted();
    sampled.bytes_scanned -= 512;
    assert!(codec::encode(&sampled).is_err());
    let mut overlapping = pending_retries();
    overlapping.bytes_scanned = 2 << 20;
    assert!(codec::encode(&overlapping).is_err());

    let mut verified = pending_retries();
    verified.cells[3] = Severe;
    verified.reverified_false_positives = 1;
    assert!(codec::encode(&verified).is_ok());
    verified.reverified_false_positives = 2;
    assert!(codec::encode(&verified).is_err());
}

#[test]
fn atomic_replace_preserves_last_good_state_and_all_verification_results() -> io::Result<()> {
    let folder =
        std::env::current_exe()?.with_file_name(format!("checkpoint-{}", std::process::id()));
    fs::create_dir(&folder)?;
    let mut state = interrupted();
    let path = folder.join(file_name(&state.serial));
    save(&path, &state)?;
    let mut invalid = state.clone();
    invalid.status = ScanStatus::Complete;
    assert!(save(&path, &invalid).is_err());
    assert_eq!(load(&path)?, state);

    state.bytes_processed = state.bytes_total;
    state.bytes_scanned += state.bytes_per_cell + 512;
    state.cells[3..].copy_from_slice(&[Damaged, Good]);
    state.read_failures = 1;
    state.status = ScanStatus::Verifying;
    save(&path, &state)?;
    assert_eq!(load(&path)?, state);
    state.cells[2] = Normal;
    state.reverified_false_positives = 1;
    state.status = ScanStatus::Complete;
    save(&path, &state)?;
    assert_eq!(load(&path)?, state);
    fs::remove_file(&path)?;
    fs::remove_dir(folder)
}

#[test]
fn serial_cannot_become_a_path_device_stream_or_dos_alias() {
    assert_eq!(file_name("SN 42-ABC"), "SN 42-ABC.bin");
    assert_eq!(file_name("裝置"), "裝置.bin");
    for serial in [
        "",
        ".",
        "..",
        r"..\a",
        "a/b",
        "x:stream",
        "Nul",
        "con .txt",
        "COM1",
        "lpt²",
        "x~1",
        "SN.",
        "trailing ",
        "A\0B",
        &"A".repeat(500),
    ] {
        let name = file_name(serial);
        assert_eq!(name.len(), 21);
        assert!(name.starts_with('~') && name.ends_with(".bin"));
        assert_eq!(Path::new(&name).components().count(), 1);
    }
    assert_ne!(file_name("a/b"), file_name("a:b"));
}
