//! Map paths through a live file handle, not a drive-letter lookup. A directory
//! mount, junction or linked file may reside on a different physical device.
use super::{Disks, invalid, native::open};
use diag_model::RmaVolumeInfo as Volume;
use std::{
    collections::BTreeSet,
    io,
    mem::offset_of,
    path::{Path, Prefix},
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_FILES, HANDLE},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetDiskFreeSpaceExW, GetDriveTypeW,
            GetFileAttributesW, GetFinalPathNameByHandleW, GetLogicalDrives, GetVolumeInformationW,
            GetVolumePathNamesForVolumeNameW, INVALID_FILE_ATTRIBUTES,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, QueryDosDeviceW, VOLUME_NAME_GUID,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                DISK_EXTENT, FILE_DEVICE_DISK_FILE_SYSTEM, IOCTL_STORAGE_GET_DEVICE_NUMBER,
                STORAGE_DEVICE_NUMBER, VOLUME_DISK_EXTENTS,
            },
            SystemInformation::GetSystemWindowsDirectoryW,
            WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
        },
    },
    core::{GUID, HSTRING},
};

fn terminated(data: &[u16]) -> io::Result<String> {
    let n = data
        .iter()
        .position(|&v| v == 0)
        .ok_or_else(|| invalid("RMA:MalformedPath"))?;
    String::from_utf16(&data[..n]).map_err(|_| invalid("RMA:InvalidUnicode"))
}

pub(super) fn windows_path() -> io::Result<String> {
    let mut buf = [0u16; 1024];
    // SAFETY: writable UTF-16 slice passed with its actual capacity.
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() {
        return Err(invalid("RMA:SystemWindowsDirectory"));
    }
    terminated(&buf)
}

pub fn windows_drive() -> io::Result<char> {
    drive(&windows_path()?).ok_or_else(|| invalid("RMA:UnknownWindowsDrive"))
}

fn drive(path: &str) -> Option<char> {
    let p = path.as_bytes();
    if p.len() >= 3 && p[0].is_ascii_alphabetic() && p[1..3] == *b":\\" {
        Some(char::from(p[0].to_ascii_uppercase()))
    } else {
        None
    }
}

pub(super) fn logical_mask() -> io::Result<u32> {
    // SAFETY: no arguments; zero signals failure rather than an empty list.
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(mask)
    }
}

pub fn free_letters() -> io::Result<Vec<char>> {
    let mask = logical_mask()?;
    let mut letters = Vec::new();
    for c in (b'D'..=b'Z').rev() {
        if mask & (1u32 << (c - b'A')) != 0 {
            continue;
        }
        let letter = char::from(c);
        let name = HSTRING::from(format!("{letter}:"));
        let mut target = [0u16; 512];
        // SAFETY: exact DOS device name, output size derived from target.
        let n = unsafe { QueryDosDeviceW(&name, Some(&mut target)) };
        if n == 0
            && io::Error::last_os_error().raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32)
        {
            letters.push(letter);
        }
    }
    Ok(letters)
}

fn volume_root(path: &str) -> io::Result<&str> {
    let bad = || invalid("RMA:LocalVolumeGuidRequired");
    let id = path
        .strip_prefix(r"\\?\Volume{")
        .and_then(|s| s.split_once(r"}\"))
        .map(|(id, _)| id)
        .ok_or_else(bad)?;
    GUID::try_from(id).map_err(|_| bad())?;
    Ok(&path[..r"\\?\Volume{".len() + id.len() + 2])
}

#[repr(C)]
struct Extents {
    count: u32,
    entries: [DISK_EXTENT; 128],
}
const _: () = assert!(offset_of!(Extents, entries) == offset_of!(VOLUME_DISK_EXTENTS, Extents));

fn parse_extents(data: &Extents, used: usize) -> io::Result<Vec<u32>> {
    let n = data.count as usize;
    if n == 0
        || n > data.entries.len()
        || used > size_of::<Extents>()
        || used < offset_of!(Extents, entries) + n * size_of::<DISK_EXTENT>()
    {
        return Err(invalid("RMA:IncompleteVolumeExtents"));
    }
    let mut numbers = Vec::with_capacity(n);
    for e in &data.entries[..n] {
        if e.StartingOffset < 0
            || e.ExtentLength <= 0
            || e.StartingOffset.checked_add(e.ExtentLength).is_none()
            || e.DiskNumber == u32::MAX
        {
            return Err(invalid("RMA:InvalidVolumeExtent"));
        }
        numbers.push(e.DiskNumber);
    }
    Ok(numbers)
}

fn provider_volume(device: &STORAGE_DEVICE_NUMBER, dos_name: &str) -> bool {
    device.DeviceType == FILE_DEVICE_DISK_FILE_SYSTEM
        && device.DeviceNumber == 0
        && device.PartitionNumber == u32::MAX
        && dos_name
            .strip_prefix(r"\Device\Volume{")
            .and_then(|name| name.strip_suffix('}'))
            .is_some_and(|s| GUID::try_from(s).is_ok())
}

/// Some virtual filesystems advertise DRIVE_FIXED and even emulate a
/// one-extent response consisting entirely of zeros. Separate this exact
/// response from a damaged/partial physical volume, never infer disk zero.
fn is_provider(volume: HANDLE, path: &str) -> bool {
    let mut device = STORAGE_DEVICE_NUMBER::default();
    let mut used = 0;
    // SAFETY: same live volume handle as the extents query, typed output.
    let result = unsafe {
        DeviceIoControl(
            volume,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&raw mut device).cast()),
            size_of::<STORAGE_DEVICE_NUMBER>() as u32,
            Some(&mut used),
            None,
        )
    };
    if result.is_err() || used as usize != size_of::<STORAGE_DEVICE_NUMBER>() {
        return false;
    }
    let Some(name) = path.strip_prefix(r"\\?\") else {
        return false;
    };
    let mut target = [0u16; 512];
    // SAFETY: generated DOS volume name and a bounded writable output array.
    let n = unsafe { QueryDosDeviceW(&HSTRING::from(name), Some(&mut target)) };
    n > 0 && terminated(&target).is_ok_and(|name| provider_volume(&device, &name))
}

fn extents(root: &str) -> io::Result<Option<Vec<u32>>> {
    let path = volume_root(root)?.trim_end_matches('\\');
    let volume = open(path, Default::default())?;
    let mut data = Extents {
        count: 0,
        entries: [DISK_EXTENT::default(); 128],
    };
    let mut used = 0;
    // SAFETY: read-only metadata IOCTL, no input. Output is naturally aligned
    // and matches VOLUME_DISK_EXTENTS with space for 128 extents. Truncation,
    // ERROR_MORE_DATA and larger volume sets all fail closed.
    unsafe {
        DeviceIoControl(
            *volume,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some((&raw mut data).cast()),
            size_of::<Extents>() as u32,
            Some(&mut used),
            None,
        )
    }?;
    if used as usize == size_of::<VOLUME_DISK_EXTENTS>()
        && data.count == 1
        && data.entries[0] == DISK_EXTENT::default()
        && is_provider(*volume, path)
    {
        return Ok(None);
    }
    parse_extents(&data, used as usize).map(Some)
}

fn single_disk(numbers: &[u32]) -> io::Result<u32> {
    match numbers {
        [number] => Ok(*number),
        _ => Err(invalid("RMA:SpannedOrAmbiguousVolume")),
    }
}

fn local(path: &Path) -> io::Result<&str> {
    let bad = || invalid("RMA:LocalAbsolutePathRequired");
    let s = path.to_str().ok_or_else(bad)?;
    if !path.is_absolute() || s.contains('\0') {
        return Err(bad());
    }
    let prefix = path.components().next().and_then(|c| {
        if let std::path::Component::Prefix(p) = c {
            Some(p.kind())
        } else {
            None
        }
    });
    match prefix {
        Some(Prefix::Disk(c) | Prefix::VerbatimDisk(c)) => {
            let root = HSTRING::from(format!("{}:\\", char::from(c)));
            // SAFETY: this is a drive root built from a parsed letter. Do not
            // open a file through a mapped network drive or optical device.
            let kind = unsafe { GetDriveTypeW(&root) };
            if !matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE) {
                return Err(bad());
            }
        }
        Some(Prefix::Verbatim(_)) => {
            volume_root(s)?;
        }
        _ => return Err(bad()),
    }
    Ok(s)
}

/// Resolve an existing local file or folder through any directory mount
/// points. Reject network/device paths and ambiguous multi-extent volumes.
pub fn disk_for_path(path: &Path) -> io::Result<u32> {
    let file = open(local(path)?, FILE_FLAG_BACKUP_SEMANTICS)?;
    let mut buf = vec![0u16; 32768];
    // SAFETY: the live metadata handle follows reparse points. The API receives
    // a separate mutable UTF-16 buffer and reports required capacity on overflow.
    let n = unsafe { GetFinalPathNameByHandleW(*file, &mut buf, VOLUME_NAME_GUID) } as usize;
    if n == 0 {
        return Err(io::Error::last_os_error());
    }
    if n >= buf.len() {
        return Err(invalid("RMA:FinalPathTooLong"));
    }
    let resolved = terminated(&buf)?;
    let physical =
        extents(volume_root(&resolved)?)?.ok_or_else(|| invalid("RMA:NotPhysicalVolume"))?;
    single_disk(&physical)
}

struct Search(HANDLE);
impl Drop for Search {
    fn drop(&mut self) {
        // SAFETY: a volume search is closed once using its matching API.
        let _ = unsafe { FindVolumeClose(self.0) };
    }
}

fn letters(root: &HSTRING) -> io::Result<Vec<char>> {
    let mut names = vec![0u16; 512];
    let mut n = 0;
    loop {
        // SAFETY: the root is terminated and names remains live until return.
        match unsafe { GetVolumePathNamesForVolumeNameW(root, Some(&mut names), &mut n) } {
            Ok(()) => break,
            Err(e)
                if e.code() == ERROR_MORE_DATA.to_hresult()
                    && (n as usize) > names.len()
                    && n <= 1_048_576 =>
            {
                names.resize(n as usize, 0);
            }
            Err(e) => return Err(e.into()),
        }
    }
    let list = names
        .get(..n as usize)
        .filter(|s| s.last() == Some(&0))
        .ok_or_else(|| invalid("RMA:MountList"))?;
    let mut letters = Vec::new();
    for raw in list.split(|&v| v == 0).take_while(|s| !s.is_empty()) {
        // A C:\dir\ mount is not the drive C:.
        if raw.len() == 3
            && let Ok(s) = String::from_utf16(raw)
            && let Some(c) = drive(&s)
        {
            letters.push(c);
        }
    }
    Ok(letters)
}

fn contains_windows(root: &str) -> bool {
    let mut path = root.trim_end_matches('\\').to_owned();
    for (name, directory) in [
        ("Windows", true),
        ("System32", true),
        ("ntoskrnl.exe", false),
    ] {
        path.push('\\');
        path.push_str(name);
        // SAFETY: fixed child names under a system-supplied volume GUID;
        // reject every reparse point before probing a deeper component.
        let attr = unsafe { GetFileAttributesW(&HSTRING::from(&path)) };
        if attr == INVALID_FILE_ATTRIBUTES
            || attr & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || (attr & FILE_ATTRIBUTE_DIRECTORY.0 != 0) != directory
        {
            return false;
        }
    }
    true
}

fn metadata(root: &str, name: &HSTRING) -> Volume {
    let mut label = [0u16; 256];
    let mut fs = [0u16; 128];
    // SAFETY: bounded, disjoint UTF-16 output slices and a terminated GUID root.
    let info =
        unsafe { GetVolumeInformationW(name, Some(&mut label), None, None, None, Some(&mut fs)) };
    let (mut total, mut free) = (0, 0);
    // SAFETY: independent ULARGE_INTEGER outputs, queried on the GUID root.
    let size = unsafe { GetDiskFreeSpaceExW(name, None, Some(&mut total), Some(&mut free)) };
    if info.is_err() || size.is_err() || total == 0 || free > total {
        return Volume::default();
    }
    Volume {
        drive_letter: None,
        label: terminated(&label).unwrap_or_default(),
        file_system: terminated(&fs).unwrap_or_default(),
        size_bytes: total,
        free_bytes: free,
        used_bytes: total - free,
        accessible: true,
        is_windows: contains_windows(root),
    }
}

fn add(root: &str, disks: &mut Disks) -> io::Result<()> {
    let name = HSTRING::from(root);
    // SAFETY: enumerated, terminated local root. Skip optical and RAM media.
    let kind = unsafe { GetDriveTypeW(&name) };
    if !matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE) {
        return Ok(());
    }
    let Some(numbers) = extents(root)? else {
        return Ok(());
    };
    let Ok(n) = single_disk(&numbers) else {
        for n in numbers {
            let disk = disks
                .get_mut(&n)
                .ok_or_else(|| invalid("RMA:UnknownExtentDisk"))?;
            super::block(disk, "Spanned or multi-extent volume");
        }
        return Ok(());
    };
    let disk = disks
        .get_mut(&n)
        .ok_or_else(|| invalid("RMA:UnknownVolumeDisk"))?;
    let mounts = match letters(&name) {
        Ok(v) => v,
        Err(e) => {
            super::block(disk, format!("Volume mount names · {e}"));
            Vec::new()
        }
    };
    let v = metadata(root, &name);
    if mounts.is_empty() {
        disk.volumes.push(v);
    } else {
        for c in mounts {
            disk.volumes.push(Volume {
                drive_letter: Some(c),
                ..v.clone()
            });
        }
    }
    Ok(())
}

pub(super) fn attach(disks: &mut Disks) -> io::Result<()> {
    let mut buf = [0u16; 128];
    // SAFETY: a writable buffer initialized to zero, owned search on success.
    let search = Search(unsafe { FindFirstVolumeW(&mut buf) }?);
    let mut failure = None;
    loop {
        if let Err(e) = terminated(&buf).and_then(|root| add(&root, disks)) {
            failure.get_or_insert(e);
        }
        // SAFETY: live search and writable buffer; no pointer retained between calls.
        match unsafe { FindNextVolumeW(search.0, &mut buf) } {
            Ok(()) => (),
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
            Err(e) => return Err(e.into()),
        }
    }
    let mut seen = BTreeSet::new();
    for disk in disks.values_mut() {
        disk.volumes.sort_by_key(|v| v.drive_letter.unwrap_or('~'));
        for c in disk.volumes.iter().filter_map(|v| v.drive_letter) {
            if c == 'C' {
                disk.is_system_disk = true;
            }
            if !seen.insert(c)
                || disk_for_path(Path::new(&format!("{c}:\\"))).ok() != Some(disk.disk_number)
            {
                failure.get_or_insert_with(|| invalid("RMA:DriveLetterMismatch"));
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_volume_name_requires_guid_and_separator() {
        const V: &str = r"\\?\Volume{ec4bd529-b02f-4b11-8e65-6eabaf396318}\";
        assert_eq!(volume_root(&format!(r"{V}folder\sample.wim")).unwrap(), V);
        for bad in [
            r"\\server\share\a",
            r"\\?\C:\a",
            r"\\?\Volume{bogus}\",
            r"\\.\PhysicalDrive0",
        ] {
            assert!(volume_root(bad).is_err());
        }
        assert!(local(Path::new(r"\\server\share\image.wim")).is_err());
        assert!(local(Path::new(r"\\.\PhysicalDrive1")).is_err());
    }

    #[test]
    fn a_filesystem_provider_is_never_physical_disk_zero() {
        let name = r"\Device\Volume{ec4bd529-b02f-4b11-8e65-6eabaf396318}";
        let volume = STORAGE_DEVICE_NUMBER {
            DeviceType: FILE_DEVICE_DISK_FILE_SYSTEM,
            DeviceNumber: 0,
            PartitionNumber: u32::MAX,
        };
        assert!(provider_volume(&volume, name));
        assert!(!provider_volume(&volume, r"\Device\HarddiskVolume12"));
        assert!(!provider_volume(
            &STORAGE_DEVICE_NUMBER {
                DeviceType: 7,
                ..volume
            },
            name
        ));
        assert!(!provider_volume(
            &STORAGE_DEVICE_NUMBER {
                PartitionNumber: 2,
                ..volume
            },
            name
        ));
        let e = Extents {
            count: 1,
            entries: [DISK_EXTENT::default(); 128],
        };
        assert!(parse_extents(&e, size_of::<VOLUME_DISK_EXTENTS>()).is_err());
    }

    #[test]
    fn incomplete_spanned_and_invalid_extent_sets_are_not_single_disks() {
        let mut e = Extents {
            count: 1,
            entries: [DISK_EXTENT::default(); 128],
        };
        e.entries[0] = DISK_EXTENT {
            DiskNumber: 2,
            StartingOffset: 1024,
            ExtentLength: 1000,
        };
        let used = offset_of!(Extents, entries) + size_of::<DISK_EXTENT>();
        assert!(parse_extents(&e, used - 1).is_err());
        assert_eq!(single_disk(&parse_extents(&e, used).unwrap()).unwrap(), 2);
        e.count = 2;
        e.entries[1] = DISK_EXTENT {
            DiskNumber: 4,
            ..e.entries[0]
        };
        assert!(single_disk(&parse_extents(&e, used + size_of::<DISK_EXTENT>()).unwrap()).is_err());
        e.entries[0].ExtentLength = 0;
        assert!(parse_extents(&e, size_of::<Extents>()).is_err());
        e.count = 129;
        assert!(parse_extents(&e, size_of::<Extents>()).is_err());
    }
}
