//! Version 1 scan checkpoints. Only the sidecar file is ever opened for writing.
#![forbid(unsafe_code)]

mod codec;
mod timings;

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::Checkpoint;

// The header retains the complete serial for identity checks. Unsafe names
// never become path components, alternate streams, or DOS devices. Use a
// deterministic suffix instead of replacing distinct forbidden bytes with '_'.
/// Produce a single Windows-safe checkpoint filename from an untrusted serial.
pub fn file_name(serial: &str) -> String {
    let stem = serial.split('.').next().unwrap_or_default().trim_end();
    let reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || stem.get(..3).is_some_and(|p| {
        (p.eq_ignore_ascii_case("COM") || p.eq_ignore_ascii_case("LPT"))
            && matches!(
                stem.get(3..),
                Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            )
    });
    if !reserved
        && !stem.is_empty()
        && serial.len() <= 160
        && !serial.ends_with(['.', ' '])
        && !serial
            .chars()
            .any(|c| c.is_control() || r#"\/:"<>|?*~"#.contains(c))
    {
        return format!("{serial}.bin");
    }
    // FNV-1a is just a filename disambiguator. Resume must also compare
    // the original serial and geometry recorded inside the checkpoint.
    let id = serial.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("~{id:016x}.bin")
}

/// Decode and validate a local scan without opening the source drive.
pub fn load(path: &Path) -> io::Result<Checkpoint> {
    if !path.symlink_metadata()?.is_file() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    // Keep the read bounded even if another process grows the file.
    file.take(codec::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let mut state = codec::decode(&bytes)?;
    timings::restore(path, &bytes, &mut state);
    Ok(state)
}

/// Publish only fully flushed checkpoints. A stale temporary from a power
/// outage cannot block the next scan or be mistaken for a resumable file.
pub(crate) fn save(path: &Path, state: &Checkpoint) -> io::Result<()> {
    let bytes = codec::encode(state)?;
    publish(path, &bytes)?;
    if let Some(map) = timings::encode(&bytes, state) {
        publish(&timings::path(path), &map)?;
    }
    Ok(())
}

fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    for _ in 0..16 {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_extension(format!("bin.{}.{n}.tmp", std::process::id()));
        let mut file = match File::create_new(&temp) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        let result = written.and_then(|()| fs::rename(&temp, path));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        return result;
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests;
