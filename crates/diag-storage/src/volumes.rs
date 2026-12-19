//! Match mount points against the OS volume list. Never build a writable path
//! by joining user input, a drive letter, a device path or a snapshot string.
use diag_model::{BenchConfig, BenchMode, DriveVolume};
use std::{io, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_FILES, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, FindFirstVolumeW, FindNextVolumeW,
            FindVolumeClose, GetDiskFreeSpaceExW, GetVolumePathNamesForVolumeNameW,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING,
        },
        System::{IO::DeviceIoControl, Ioctl::VOLUME_DISK_EXTENTS},
    },
    core::{HSTRING, Owned},
};

const RESERVE: u64 = BenchConfig::WRITE_RESERVE_BYTES;
const INVALID: io::ErrorKind = io::ErrorKind::InvalidData;

struct Search(HANDLE);
impl Drop for Search {
    fn drop(&mut self) {
        // SAFETY: unique owner of a successful FindFirstVolumeW search.
        let _ = unsafe { FindVolumeClose(self.0) };
    }
}

fn walk(mut visit: impl FnMut(&str) -> io::Result<bool>) -> io::Result<()> {
    let mut buf = [0u16; 128];
    // SAFETY: bounded, initialized output array and immediate ownership transfer.
    let search = Search(unsafe { FindFirstVolumeW(&mut buf) }?);
    loop {
        let end = buf.iter().position(|&u| u == 0).ok_or(INVALID)?;
        let guid = String::from_utf16(&buf[..end]).map_err(|_| INVALID)?;
        if !guid.starts_with(r"\\?\Volume{") || !guid.ends_with(r"}\") {
            return Err(INVALID.into());
        }
        if visit(&guid)? {
            return Ok(());
        }
        // SAFETY: the search is live and the output buffer is reusable.
        match unsafe { FindNextVolumeW(search.0, &mut buf) } {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
}

// Only single physical partitions are safe benchmark targets. Never guess
// from the first extent of a striped volume or a truncated IOCTL reply.
fn disk_number(guid: &str) -> io::Result<u32> {
    let path = HSTRING::from(guid.strip_suffix('\\').ok_or(INVALID)?);
    // SAFETY: synchronous metadata-only handle to the enumerated GUID volume.
    let file = unsafe {
        CreateFileW(
            &path,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    }?;
    // SAFETY: a newly created handle is transferred exactly once.
    let file = unsafe { Owned::new(file) };
    let mut data = VOLUME_DISK_EXTENTS::default();
    let mut used = 0;
    let size = size_of::<VOLUME_DISK_EXTENTS>() as u32;
    // SAFETY: query has no input. Both sized output buffers remain alive
    // until the synchronous DeviceIoControl returns.
    unsafe {
        DeviceIoControl(
            *file,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some(std::ptr::from_mut(&mut data).cast()),
            size,
            Some(&mut used),
            None,
        )
    }?;
    if used != size || data.NumberOfDiskExtents != 1 || data.Extents[0].ExtentLength <= 0 {
        return Err(io::Error::new(INVALID, "Bench:VolumeExtents"));
    }
    Ok(data.Extents[0].DiskNumber)
}

fn mounts(root: &HSTRING) -> io::Result<Vec<String>> {
    let mut buf = vec![0u16; 512];
    let mut used = 0u32;
    loop {
        // SAFETY: a GUID with trailing separator, distinct live MULTI_SZ
        // and count buffers. Retry with the returned size on ERROR_MORE_DATA.
        match unsafe { GetVolumePathNamesForVolumeNameW(root, Some(&mut buf), &mut used) } {
            Ok(()) => break,
            Err(e)
                if e.code() == ERROR_MORE_DATA.to_hresult()
                    && (used as usize) > buf.len()
                    && used <= 1_048_576 =>
            {
                buf.resize(used as usize, 0);
            }
            Err(e) => return Err(e.into()),
        }
    }
    let paths = buf.get(..used as usize).ok_or(INVALID)?;
    if paths.last() != Some(&0) {
        return Err(INVALID.into());
    }
    paths
        .split(|&ch| ch == 0)
        .take_while(|s| !s.is_empty())
        .map(|s| String::from_utf16(s).map_err(|_| INVALID.into()))
        .collect()
}

fn capacity(guid: &HSTRING) -> io::Result<(u64, u64)> {
    let (mut total, mut available) = (0, 0);
    // SAFETY: writable, distinct ULARGE_INTEGERs and a terminated volume root.
    // Use the caller's quota, not the possibly larger global free space.
    unsafe { GetDiskFreeSpaceExW(guid, Some(&mut available), Some(&mut total), None) }?;
    Ok((total, available))
}

pub fn enumerate_drive_volumes(index: u32) -> io::Result<Vec<DriveVolume>> {
    let mut volumes = Vec::new();
    walk(|guid| {
        // Unmounted recovery / inaccessible volumes do not block the list.
        if disk_number(guid).ok() == Some(index) {
            let root = HSTRING::from(guid);
            if let Ok(mut paths) = mounts(&root)
                && !paths.is_empty()
                && let Ok((total_bytes, free_bytes)) = capacity(&root)
                && total_bytes != 0
            {
                paths.sort_by_key(String::len);
                // One display entry per partition, preferring its drive letter.
                volumes.push(DriveVolume {
                    root: paths.remove(0),
                    total_bytes,
                    free_bytes,
                });
            }
        }
        Ok(false)
    })?;
    volumes.sort_by(|a, b| a.root.cmp(&b.root));
    Ok(volumes)
}

fn check_space(config: &BenchConfig, available: u64) -> io::Result<()> {
    let size = config.size_bytes();
    let required = config.required_free_bytes();
    if available < required {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            format!(
                "Bench:InsufficientSpace available={available} required={required} test={size} reserve={RESERVE} bytes"
            ),
        ));
    }
    Ok(())
}

fn mount_matches(input: &str, mounted: &str) -> bool {
    let Some(path) = mounted.strip_suffix('\\') else {
        return false;
    };
    input
        .strip_suffix('\\')
        .unwrap_or(input)
        .eq_ignore_ascii_case(path)
}

pub(crate) fn prepare_target(config: &BenchConfig) -> io::Result<PathBuf> {
    if config.mode != BenchMode::ReadWrite {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Bench:ReadOnly",
        ));
    }
    config.validate()?;
    let input = config.volume_root.as_deref().ok_or(INVALID)?;
    let mut target = None;
    walk(|guid| {
        let root = HSTRING::from(guid);
        if !mounts(&root).is_ok_and(|paths| paths.iter().any(|p| mount_matches(input, p))) {
            return Ok(false);
        }
        let actual = disk_number(guid)?;
        if actual != config.drive_index {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Bench:VolumeDriveMismatch expected={} actual={actual}",
                    config.drive_index
                ),
            ));
        }
        check_space(config, capacity(&root)?.1)?;
        // Keep the verified GUID even if mount aliases are reassigned later.
        target = Some(PathBuf::from(format!(
            "{guid}.pc-diag-bench-{}.tmp",
            std::process::id()
        )));
        Ok(true)
    })?;
    target.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Bench:VolumeNotMounted"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_is_exact_inclusive_and_failure_carries_counts() {
        let mut config = BenchConfig {
            mode: BenchMode::ReadWrite,
            test_size_mib: 256,
            ..Default::default()
        };
        let size = config.size_bytes();
        check_space(&config, size + RESERVE).unwrap();
        let err = check_space(&config, size + RESERVE - 1)
            .unwrap_err()
            .to_string();
        assert!(err.contains("available=805306367 required=805306368"));
        // Even an invalid, not-yet-validated configuration cannot overflow.
        config.test_size_mib = u32::MAX;
        assert_eq!(
            config.required_free_bytes(),
            (u64::from(u32::MAX) << 20) + RESERVE
        );
        assert!(check_space(&config, u64::from(u32::MAX) << 20).is_err());
        config.mode = BenchMode::ReadOnlyRaw;
        assert_eq!(config.required_free_bytes(), 0);
    }

    #[test]
    fn accepts_only_exact_enumerated_mounts_and_rejects_raw_mode_before_io() {
        for input in [r"c:\", "C:"] {
            assert!(mount_matches(input, r"C:\"));
        }
        assert!(mount_matches(r"C:\Games", r"c:\Games\"));
        for path in [
            r"C:\..\C:\",
            r"\\.\PhysicalDrive0",
            r"C:\file",
            r"\\?\C:\",
            "C:\0",
        ] {
            assert!(!mount_matches(path, r"C:\"));
        }
        let raw = BenchConfig {
            volume_root: Some(r"C:\".into()),
            ..Default::default()
        };
        assert_eq!(
            prepare_target(&raw).unwrap_err().to_string(),
            "Bench:ReadOnly"
        );
    }
}
