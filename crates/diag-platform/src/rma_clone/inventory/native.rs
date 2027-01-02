//! Cross-check the native device currently occupying each PhysicalDrive number.
use super::{Disk, Disks, bus_name, invalid};
use std::{io, mem::offset_of};
use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FILE_DEVICE_DISK, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, QueryDosDeviceW,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                DISK_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
                IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY,
                PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR as Descriptor,
                STORAGE_DEVICE_NUMBER, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
            },
        },
    },
    core::{HSTRING, Owned, PCWSTR},
};

pub(super) fn open(path: &str, flags: FILE_FLAGS_AND_ATTRIBUTES) -> io::Result<Owned<HANDLE>> {
    if path.contains('\0') {
        return Err(invalid("RMA:InvalidPath"));
    }
    // SAFETY: metadata only (access=0), no exclusive locks, no create disposition.
    let file = unsafe {
        CreateFileW(
            &HSTRING::from(path),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
    }?;
    // SAFETY: transfer the new, valid handle to its sole CloseHandle owner.
    Ok(unsafe { Owned::new(file) })
}

fn numbers() -> io::Result<Vec<u32>> {
    let mut names = vec![0u16; 32768];
    loop {
        // SAFETY: null requests all names, capacity is taken from the output slice.
        let used = unsafe { QueryDosDeviceW(PCWSTR::null(), Some(&mut names)) };
        if used != 0 {
            let list = names
                .get(..used as usize)
                .ok_or_else(|| invalid("RMA:DosDevices"))?;
            return Ok(list
                .split(|&n| n == 0)
                .filter_map(|id| {
                    String::from_utf16(id)
                        .ok()?
                        .strip_prefix("PhysicalDrive")?
                        .parse()
                        .ok()
                })
                .collect());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER.0 as i32)
            || names.len() >= 1_048_576
        {
            return Err(err);
        }
        names.resize(names.len() * 2, 0);
    }
}

fn word(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn field(data: &[u8], offset: usize) -> Option<String> {
    let at = word(data, offset)? as usize;
    if at < offset_of!(Descriptor, RawDeviceProperties) {
        return None;
    }
    let bytes = data.get(at..)?;
    let text = bytes.get(..bytes.iter().position(|&v| v == 0)?)?;
    Some(String::from_utf8_lossy(text).trim().to_owned())
}

fn info(number: u32) -> io::Result<Disk> {
    let handle = open(&format!(r"\\.\PhysicalDrive{number}"), Default::default())
        .map_err(|e| io::Error::other(format!("PhysicalDrive open · {e}")))?;
    let read = |code: u32, input: &[u8], len: usize| -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut used = 0;
        let ptr = (!input.is_empty()).then_some(input.as_ptr().cast());
        // SAFETY: fixed read-only buffered IOCTLs below. The independent byte
        // arrays outlive this synchronous call. No structure is cast from bytes.
        unsafe {
            DeviceIoControl(
                *handle,
                code,
                ptr,
                input.len() as u32,
                Some(buf.as_mut_ptr().cast()),
                buf.len() as u32,
                Some(&mut used),
                None,
            )
        }
        .map_err(|e| io::Error::other(format!("IOCTL 0x{code:X} · 0x{:08X}", e.code().0)))?;
        if used as usize > len {
            return Err(invalid("RMA:InvalidDiskResponse"));
        }
        buf.truncate(used as usize);
        Ok(buf)
    };
    let id = read(
        IOCTL_STORAGE_GET_DEVICE_NUMBER,
        &[],
        size_of::<STORAGE_DEVICE_NUMBER>(),
    )?;
    if word(&id, offset_of!(STORAGE_DEVICE_NUMBER, DeviceType)) != Some(FILE_DEVICE_DISK.0)
        || word(&id, offset_of!(STORAGE_DEVICE_NUMBER, DeviceNumber)) != Some(number)
        || word(&id, offset_of!(STORAGE_DEVICE_NUMBER, PartitionNumber)) != Some(0)
    {
        return Err(invalid("RMA:PhysicalDiskChanged"));
    }
    let geometry = read(IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], 4096)?;
    let offset = offset_of!(DISK_GEOMETRY_EX, DiskSize);
    let capacity = geometry
        .get(offset..offset + 8)
        .and_then(|s| s.try_into().ok())
        .map(i64::from_le_bytes)
        .filter(|&n| n > 0)
        .ok_or_else(|| invalid("RMA:InvalidDiskSize"))?;
    let mut query = [0u8; size_of::<STORAGE_PROPERTY_QUERY>()];
    query[..4].copy_from_slice(&StorageDeviceProperty.0.to_le_bytes());
    query[4..8].copy_from_slice(&PropertyStandardQuery.0.to_le_bytes());
    let data = read(IOCTL_STORAGE_QUERY_PROPERTY, &query, 65536)?;
    let desc = word(&data, offset_of!(Descriptor, Size))
        .and_then(|n| data.get(..n as usize))
        .ok_or_else(|| invalid("RMA:StorageDescriptor"))?;
    let bus =
        word(desc, offset_of!(Descriptor, BusType)).ok_or_else(|| invalid("RMA:MissingBus"))?;
    Ok(Disk {
        disk_number: number,
        model: field(desc, offset_of!(Descriptor, ProductIdOffset)).unwrap_or_default(),
        serial: field(desc, offset_of!(Descriptor, SerialNumberOffset)).unwrap_or_default(),
        size_bytes: capacity as u64,
        bus_type: bus_name(bus).into(),
        protection_unknown: true,
        ..Default::default()
    })
}

pub(super) fn reconcile(disks: &mut Disks) -> io::Result<()> {
    match numbers() {
        Ok(numbers) => {
            for number in numbers {
                disks.entry(number).or_insert_with(|| Disk {
                    disk_number: number,
                    protection_unknown: true,
                    ..Default::default()
                });
            }
        }
        Err(e) if disks.is_empty() => return Err(e),
        Err(e) => super::block_all(disks, &format!("QueryDosDevice · {e}")),
    }
    if disks.is_empty() {
        return Err(invalid("RMA:NoDisks"));
    }
    for d in disks.values_mut() {
        let native = match info(d.disk_number) {
            Ok(n) => n,
            Err(e) => {
                super::block(d, format!("Physical device · {e}"));
                continue;
            }
        };
        if d.bus_type.is_empty() {
            *d = native;
            super::block(d, "Missing MSFT_Disk identity");
        } else if d.bus_type != native.bus_type || d.size_bytes != native.size_bytes {
            super::block(
                d,
                format!(
                    "Physical bus or size mismatch · {} / {}",
                    native.bus_type, native.size_bytes
                ),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn invalid_descriptor_string_offsets_are_not_device_identifiers() {
    let mut buffer = [0u8; 48];
    for offset in [0u32, 2, 32, 48, u32::MAX] {
        buffer[..4].copy_from_slice(&offset.to_le_bytes());
        assert_eq!(field(&buffer, 0), None);
    }
    buffer[..4].copy_from_slice(&40u32.to_le_bytes());
    buffer[40..].copy_from_slice(b"TEST    ");
    assert!(field(&buffer, 0).is_none());
    buffer[47] = 0;
    assert_eq!(field(&buffer, 0).as_deref(), Some("TEST"));
}
