//! Resolve the volume containing the running Windows installation. Never
//! assume it is C: or PhysicalDrive0. Only metadata queries are permitted.
use super::{Layout, Probe};
use std::mem::{offset_of, size_of};
use windows::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
            GENERIC_READ, HANDLE,
        },
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        Storage::FileSystem::{
            CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetVolumeNameForVolumeMountPointW,
            GetVolumePathNameW, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                DRIVE_LAYOUT_INFORMATION_EX, IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
                PARTITION_INFORMATION_EX, PARTITION_STYLE_GPT, PARTITION_STYLE_MBR,
                PARTITION_STYLE_RAW, VOLUME_DISK_EXTENTS,
            },
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
            SystemInformation::{
                FIRMWARE_TYPE, FirmwareTypeBios as BIOS, FirmwareTypeUefi as UEFI, GetFirmwareType,
                GetSystemWindowsDirectoryW,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
            WindowsProgramming::GetFirmwareEnvironmentVariableW,
        },
    },
    core::{Error, HSTRING, Owned, PCWSTR, w},
};

fn failed(api: &str) -> impl FnOnce(Error) -> String + '_ {
    move |err| format!("Unavailable {api} 0x{:08X}", err.code().0)
}

pub(super) fn uefi() -> Probe<bool> {
    let mut value = FIRMWARE_TYPE::default();
    // SAFETY: the system writes one FIRMWARE_TYPE to the initialized output.
    unsafe { GetFirmwareType(&mut value) }.map_err(failed("GetFirmwareType"))?;
    match value {
        UEFI => Ok(true),
        BIOS => Ok(false),
        _ => Err("Unavailable firmware type".into()),
    }
}

pub(super) fn secure_boot() -> Probe<Option<bool>> {
    let mut value = 0u32;
    let mut len = size_of::<u32>() as u32;
    // SAFETY: literal terminated paths, exact DWORD result type, separate byte count.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\SecureBoot\State"),
            w!("UEFISecureBootEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut len),
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS if len == 4 && value <= 1 => Ok(Some(value == 1)),
        ERROR_SUCCESS => Err("Unavailable Secure Boot DWORD".into()),
        _ => Err(format!("Unavailable RegGetValueW 0x{:08X}", status.0)),
    }
}

fn elevated() -> Probe<bool> {
    let mut token = HANDLE::default();
    // SAFETY: the current process handle is always valid for a token query.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(failed("OpenProcessToken"))?;
    // SAFETY: the successful call transferred this handle to the caller.
    let handle = unsafe { Owned::new(token) };
    let mut info = TOKEN_ELEVATION::default();
    let size = size_of::<TOKEN_ELEVATION>() as u32;
    let mut len = 0;
    // SAFETY: TokenElevation returns one TOKEN_ELEVATION and a separate byte count.
    unsafe {
        GetTokenInformation(
            *handle,
            TokenElevation,
            Some((&raw mut info).cast()),
            size,
            &mut len,
        )
    }
    .map_err(failed("GetTokenInformation"))?;
    if len != size {
        return Err("Unavailable TokenElevation".into());
    }
    Ok(info.TokenIsElevated != 0)
}

pub(super) fn efi_if_elevated() -> Option<Probe<bool>> {
    match elevated() {
        Ok(false) => return None,
        Err(why) => return Some(Err(why)),
        Ok(true) => {}
    }
    let mut value = 0u8;
    // SAFETY: SecureBoot is a single byte. Both names are fixed, terminated
    // literals. No firmware write or token privilege adjustment is attempted.
    let read = unsafe {
        GetFirmwareEnvironmentVariableW(
            w!("SecureBoot"),
            w!("{8be4df61-93ca-11d2-aa0d-00e098032b8c}"),
            Some((&raw mut value).cast()),
            1,
        )
    };
    Some(match read {
        1 if value <= 1 => Ok(value == 1),
        0 => Err(failed("GetFirmwareEnvironmentVariableW")(
            Error::from_thread(),
        )),
        _ => Err("Unavailable EFI SecureBoot byte".into()),
    })
}

fn windows_volume_name() -> Probe<HSTRING> {
    let mut windows = [0u16; 1024];
    // SAFETY: the slice determines the maximum number of UTF-16 elements.
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut windows)) } as usize;
    if n == 0 || n >= windows.len() || windows[n] != 0 {
        return Err("Unavailable system directory".into());
    }
    let mut root = [0u16; 1024];
    // SAFETY: the terminated Windows path stays live and root is independent.
    unsafe { GetVolumePathNameW(PCWSTR(windows.as_ptr()), &mut root) }
        .map_err(failed("GetVolumePathNameW"))?;
    if !root.contains(&0) {
        return Err("Unavailable volume mount point".into());
    }
    let mut name = [0u16; 64];
    // SAFETY: root is terminated and name is a separate output slice.
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut name) }
        .map_err(failed("GetVolumeNameForVolumeMountPointW"))?;
    let end = name
        .iter()
        .position(|&c| c == 0)
        .ok_or("Unavailable volume GUID")?;
    let path = String::from_utf16(&name[..end]).map_err(|_| "Unavailable volume GUID")?;
    // A trailing slash opens the file system root, not the volume handle.
    let path = path
        .strip_suffix('\\')
        .filter(|p| p.starts_with(r"\\?\Volume{") && p.ends_with('}'))
        .ok_or("Unavailable volume GUID path")?;
    Ok(HSTRING::from(path))
}

fn open_metadata(path: &HSTRING, what: &str, read: bool) -> Probe<Owned<HANDLE>> {
    // SAFETY: only zero or GENERIC_READ can be requested. Share flags
    // permit other owners to continue their I/O.
    let handle = unsafe {
        CreateFileW(
            path,
            if read { GENERIC_READ.0 } else { 0 },
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    }
    .map_err(failed(what))?;
    // SAFETY: a successful CreateFileW returns a uniquely owned handle.
    Ok(unsafe { Owned::new(handle) })
}

fn disk_number(extents: &VOLUME_DISK_EXTENTS, used: usize) -> Probe<u32> {
    if used != size_of::<VOLUME_DISK_EXTENTS>()
        || extents.NumberOfDiskExtents != 1
        || extents.Extents[0].ExtentLength <= 0
        || extents.Extents[0].StartingOffset < 0
    {
        return Err("Unavailable volume extents".into());
    }
    Ok(extents.Extents[0].DiskNumber)
}

#[repr(C)]
#[derive(Default)]
struct LayoutBuffer {
    info: DRIVE_LAYOUT_INFORMATION_EX,
    // Enough space for a standard Windows GPT (128 entries). If a larger
    // layout cannot fit, the IOCTL fails instead of returning a guessed style.
    more: [[PARTITION_INFORMATION_EX; 16]; 8],
}

fn layout(info: &DRIVE_LAYOUT_INFORMATION_EX, used: usize) -> Probe<Layout> {
    let capacity = used
        .checked_sub(offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry))
        .ok_or("Unavailable truncated drive layout")?
        / size_of::<PARTITION_INFORMATION_EX>();
    if used > size_of::<LayoutBuffer>() || (info.PartitionCount as usize) > capacity {
        return Err("Unavailable truncated partitions".into());
    }
    match info.PartitionStyle {
        s if s == PARTITION_STYLE_GPT.0 as u32 => Ok(Layout::Gpt),
        s if s == PARTITION_STYLE_MBR.0 as u32 => Ok(Layout::Mbr),
        s if s == PARTITION_STYLE_RAW.0 as u32 => Ok(Layout::Raw),
        _ => Err("Unavailable partition style".into()),
    }
}

pub(super) fn windows_disk() -> Probe<Layout> {
    let volume = open_metadata(&windows_volume_name()?, "CreateFileW(volume)", false)?;
    let mut extents = VOLUME_DISK_EXTENTS::default();
    let mut used = 0;
    // SAFETY: synchronous metadata query with a single-extent output buffer.
    // Multi-extent volumes report ERROR_MORE_DATA and remain unclassified.
    unsafe {
        DeviceIoControl(
            *volume,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some((&raw mut extents).cast()),
            size_of::<VOLUME_DISK_EXTENTS>() as u32,
            Some(&mut used),
            None,
        )
    }
    .map_err(failed("IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS"))?;
    let disk = disk_number(&extents, used as usize)?;
    let path = HSTRING::from(format!(r"\\.\PhysicalDrive{disk}"));
    // The SDK marks this IOCTL FILE_ANY_ACCESS. Some stacks enforce
    // Learn's documented read requirement. Retry only an access denial.
    let drive = open_metadata(&path, "CreateFileW(disk)", false)?;
    let mut data = LayoutBuffer::default();
    let used = match query_layout(*drive, &mut data) {
        Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => {
            let reader = open_metadata(&path, "CreateFileW(disk, read)", true)?;
            query_layout(*reader, &mut data)
        }
        result => result,
    }
    .map_err(failed("IOCTL_DISK_GET_DRIVE_LAYOUT_EX"))?;
    layout(&data.info, used as usize)
}

fn query_layout(drive: HANDLE, data: &mut LayoutBuffer) -> windows::core::Result<u32> {
    let mut used = 0;
    // SAFETY: LayoutBuffer starts with the exact Windows structure, followed
    // by additional contiguous partition records. No field is a reference.
    unsafe {
        DeviceIoControl(
            drive,
            IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
            None,
            0,
            Some(std::ptr::from_mut(data).cast()),
            size_of::<LayoutBuffer>() as u32,
            Some(&mut used),
            None,
        )
    }?;
    Ok(used)
}

#[test]
fn ambiguous_extents_and_short_disk_replies_are_unknown() {
    let n = size_of::<VOLUME_DISK_EXTENTS>();
    let mut extents = VOLUME_DISK_EXTENTS {
        NumberOfDiskExtents: 1,
        ..Default::default()
    };
    assert!(disk_number(&extents, n).is_err());
    extents.Extents[0].ExtentLength = 1024;
    extents.Extents[0].DiskNumber = 17;
    assert_eq!(disk_number(&extents, n), Ok(17));
    assert!(disk_number(&extents, n - 1).is_err());
    extents.NumberOfDiskExtents = 2;
    assert!(disk_number(&extents, n).is_err());
    let n = size_of::<DRIVE_LAYOUT_INFORMATION_EX>();
    let mut info = DRIVE_LAYOUT_INFORMATION_EX {
        PartitionStyle: PARTITION_STYLE_GPT.0 as u32,
        PartitionCount: 1,
        ..Default::default()
    };
    assert_eq!(layout(&info, n), Ok(Layout::Gpt));
    assert!(layout(&info, n - 1).is_err());
    info.PartitionStyle = PARTITION_STYLE_MBR.0 as u32;
    assert_eq!(layout(&info, n), Ok(Layout::Mbr));
    info.PartitionCount = u32::MAX;
    assert!(layout(&info, n).is_err());
}
