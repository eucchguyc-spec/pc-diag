//! Bind the path to a volume GUID, pin each directory and reject reparse
//! points. RegLoadKey receives no caller-provided file name or DOS alias.
use super::fail;
use crate::rma_clone::{
    inventory::{disk_for_path, windows_drive},
    vss::volume_name,
};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        FILE_SHARE_WRITE, GetFileInformationByHandle, GetFinalPathNameByHandleW, VOLUME_NAME_GUID,
    },
};

pub(super) struct HiveFile {
    pub path: PathBuf,
    disk: u32,
    _pins: Vec<File>,
}

fn require_same_volume(expected: &str, actual: &str) -> io::Result<()> {
    // Windows supplied the canonical mount path, not a user-provided prefix.
    // Accept letter case variation, but no device names or path components.
    if !actual.eq_ignore_ascii_case(expected)
        || !actual
            .strip_prefix(r"\\?\Volume{")
            .and_then(|s| s.strip_suffix(r"}\"))
            .is_some_and(|id| windows::core::GUID::try_from(id).is_ok())
    {
        return Err(fail("RMA:Hive:VolumeChanged"));
    }
    Ok(())
}

fn drive(root: &Path) -> io::Result<char> {
    let raw = root.as_os_str().as_encoded_bytes();
    match raw {
        [v, b':', b'\\'] if v.is_ascii_alphabetic() => Ok(char::from(v.to_ascii_uppercase())),
        _ => Err(fail("RMA:Hive:NotDriveRoot")),
    }
}

fn pin(path: &Path, directory: bool) -> io::Result<File> {
    // Zero access keeps the hive compatible with the registry loader's
    // exclusive data access. Omit FILE_SHARE_DELETE to prevent substitution.
    let file = OpenOptions::new()
        .access_mode(0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(path)?;
    let handle = HANDLE(file.as_raw_handle());
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: handle and properly aligned SDK output remain live.
    unsafe { GetFileInformationByHandle(handle, &mut data) }.map_err(io::Error::other)?;
    if data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0) != directory
        || !directory && data.nNumberOfLinks != 1
    {
        return Err(fail("RMA:Hive:UnsafeFile"));
    }
    let mut buf = [0u16; 1024];
    // SAFETY: SDK computes length from the writable UTF-16 buffer.
    let len = unsafe { GetFinalPathNameByHandleW(handle, &mut buf, VOLUME_NAME_GUID) } as usize;
    if len == 0 || len >= buf.len() {
        return Err(fail("RMA:Hive:UnknownFinalPath"));
    }
    let actual = String::from_utf16(&buf[..len]).map_err(io::Error::other)?;
    if !path.as_os_str().eq_ignore_ascii_case(actual.as_str()) {
        return Err(fail("RMA:Hive:RedirectedPath"));
    }
    Ok(file)
}

impl HiveFile {
    pub(super) fn open(root: &Path, expected_guid: &str) -> io::Result<Self> {
        let letter = drive(root)?;
        let system = windows_drive()?;
        let host = PathBuf::from(format!(r"{system}:\"));
        let disk = disk_for_path(root)?;
        let volume = volume_name(letter)?;
        require_same_volume(expected_guid, &volume)?;
        if system == letter
            || disk_for_path(&host)? == disk
            || volume.eq_ignore_ascii_case(&volume_name(system)?)
        {
            return Err(fail("RMA:Hive:HostSystem"));
        }
        let mut folder = PathBuf::from(&volume);
        let mut pins = Vec::new();
        for name in ["Windows", "System32", "config"] {
            folder.push(name);
            pins.push(pin(&folder, true)?);
        }
        let path = folder.join("SYSTEM");
        pins.push(pin(&path, false)?);
        // Dirty hives can have adjacent transaction logs. Do not allow a
        // pre-existing sidecar to point to the host, even if SYSTEM is safe.
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
            if name.starts_with("SYSTEM.LOG") || name.starts_with("SYSTEM{") {
                pins.push(pin(&entry.path(), false)?);
            }
        }
        Ok(Self {
            path,
            disk,
            _pins: pins,
        })
    }

    pub(super) fn verify_mount(&self, root: &Path, expected_guid: &str) -> io::Result<()> {
        require_same_volume(expected_guid, &volume_name(drive(root)?)?)?;
        if disk_for_path(root)? != self.disk {
            return Err(fail("RMA:Hive:VolumeChanged"));
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn original_volume_binding_rejects_swapped_letters_and_suffixes() {
    let original = r"\\?\Volume{ffeeddcc-bbaa-4e3a-9456-012345678901}\";
    let other = r"\\?\Volume{ffeeddcc-bbaa-4e3a-9456-012345678902}\";
    assert!(require_same_volume(&original.to_ascii_lowercase(), original).is_ok());
    assert!(require_same_volume(original, other).is_err());
    assert!(require_same_volume(&format!("{original}Windows"), original).is_err());
    assert!(require_same_volume(r"X:\", r"X:\").is_err());
    assert!(require_same_volume(&format!("{original}\0"), original).is_err());
}

#[cfg(test)]
#[test]
fn only_one_literal_drive_root_is_valid() {
    assert_eq!(drive(Path::new("z:\\")).unwrap(), 'Z');
    for path in [
        "C:",
        "X:/",
        r"\\?\X:\",
        r"X:\Windows",
        r"\\share\system",
        r"X:\..\",
        "Z:\\\0",
    ] {
        assert!(drive(Path::new(path)).is_err());
    }
}
