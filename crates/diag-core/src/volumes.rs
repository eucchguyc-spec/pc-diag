//! Read-only drive-letter and volume aliases for event correlation.
use crate::VolumeMap;
use std::io;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives,
            GetVolumeNameForVolumeMountPointW, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING,
            QueryDosDeviceW,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::VOLUME_DISK_EXTENTS,
            WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
        },
    },
    core::HSTRING,
};

struct Volume(HANDLE);

impl Drop for Volume {
    fn drop(&mut self) {
        // SAFETY: sole owner of a successful CreateFileW result.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn disk_number(letter: char) -> io::Result<u32> {
    let path = HSTRING::from(format!(r"\\.\{letter}:"));
    // SAFETY: synchronous volume metadata handle with zero desired access.
    // The NUL-terminated name lives for the call. No optional pointers.
    let volume = unsafe {
        CreateFileW(
            &path,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    }
    .map(Volume)
    .map_err(io::Error::other)?;
    let mut extents = VOLUME_DISK_EXTENTS::default();
    let size = size_of::<VOLUME_DISK_EXTENTS>() as u32;
    let mut returned = 0;
    // SAFETY: synchronous IOCTL with disjoint, stack-owned outputs covering
    // the advertised sizes. ERROR_MORE_DATA means multiple extents, which
    // must not be attributed to an arbitrary first physical disk.
    unsafe {
        DeviceIoControl(
            volume.0,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some(std::ptr::from_mut(&mut extents).cast()),
            size,
            Some(&mut returned),
            None,
        )
    }
    .map_err(io::Error::other)?;
    if returned != size || extents.NumberOfDiskExtents != 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "VolumeExtents"));
    }
    Ok(extents.Extents[0].DiskNumber)
}

fn first_name(buffer: &[u16]) -> Option<String> {
    let length = buffer.iter().position(|&c| c == 0)?;
    String::from_utf16(&buffer[..length])
        .ok()
        .filter(|s| !s.is_empty())
}

pub(crate) fn collect(warnings: &mut Vec<String>) -> VolumeMap {
    let mut volumes = VolumeMap::default();
    // SAFETY: no pointer arguments. A zero result indicates failure.
    let drives = unsafe { GetLogicalDrives() };
    if drives == 0 {
        warnings.push(format!("GetLogicalDrives:{}", io::Error::last_os_error()));
    }
    for (index, letter) in ('A'..='Z').enumerate() {
        if drives & (1 << index) == 0 {
            continue;
        }
        let root = HSTRING::from(format!("{letter}:\\"));
        // SAFETY: root is a NUL-terminated local drive root.
        let kind = unsafe { GetDriveTypeW(&root) };
        if !matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE) {
            continue;
        }
        let disk = match disk_number(letter) {
            Ok(disk) => disk,
            Err(err) => {
                warnings.push(format!("VolumeExtents:{letter}:{err}"));
                continue;
            }
        };
        let alias = format!("{letter}:");
        volumes.insert(&alias, disk);
        let mut guid = [0u16; 64];
        // SAFETY: NUL-terminated root and bounded writable output.
        if unsafe { GetVolumeNameForVolumeMountPointW(&root, &mut guid) }.is_ok()
            && let Some(name) = first_name(&guid)
        {
            volumes.insert(&name, disk);
        }
        let dos = HSTRING::from(alias);
        let mut targets = [0u16; 1024];
        // SAFETY: NUL-terminated DOS name and bounded writable MULTI_SZ
        // output. Only the first target is current.
        if unsafe { QueryDosDeviceW(&dos, Some(&mut targets)) } != 0
            && let Some(name) = first_name(&targets)
        {
            volumes.insert(&name, disk);
        }
    }
    volumes
}
