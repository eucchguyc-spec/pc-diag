//! Conservative capacity accounting and explicit tool copying. Only sync_tools
//! creates files, and only under a fresh Tools\pc-diag on the selected Windows root.
use super::inventory;
use libloading::os::windows::Library;
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DISK_SPACE_INFORMATION, FILE_ATTRIBUTE_COMPRESSED,
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileStandardInfo,
            GetDiskFreeSpaceExW, GetFileInformationByHandle, GetFileInformationByHandleEx,
            QueryDosDeviceW,
        },
    },
    core::{HRESULT, HSTRING, PCWSTR},
};

/// Fixed root-relative entries, including Microsoft's default exclusions.
const EXCLUSIONS: &[&str] = &[
    "$ntfs.log",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "System Volume Information",
    "$Recycle.Bin",
    "RECYCLER",
    r"Windows\CSC",
    "Temp",
    r"Windows\Temp",
];

fn invalid(name: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, name)
}

fn stopped(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(io::Error::new(io::ErrorKind::Interrupted, "RMA:Cancelled"))
    } else {
        Ok(())
    }
}

fn valid_name(s: &str) -> bool {
    if s.is_empty()
        || s.ends_with([' ', '.'])
        || s.contains([':', '\\', '/', '<', '>', '|', '"', '?', '*'])
        || s.chars().any(char::is_control)
    {
        return false;
    }
    let stem = s
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "NUL" | "AUX" | "CON" | "PRN" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|d| {
            matches!(
                d,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// DISM does not support wildcards in intermediate directory names. Only
/// interpolate literal ASCII components representable in every INI codepage.
/// Skip anything ambiguous in both the capture and the capacity estimate.
fn profile_temp(name: &str) -> Option<String> {
    if !valid_name(name)
        || name.trim() != name
        || !name.bytes().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, b' ' | b'-' | b'_' | b'.' | b'(' | b')')
        })
    {
        return None;
    }
    Some(format!(r"Users\{name}\AppData\Local\Temp"))
}

/// Called on a verified offline root or on the validated VSS link. Keep the
/// Users directory pinned while enumerating, and never follow a profile link.
pub(super) fn capture_exclusions(root: &Path, cancel: &AtomicBool) -> io::Result<Vec<String>> {
    stopped(cancel)?;
    let mut paths: Vec<_> = EXCLUSIONS.iter().map(|s| (*s).to_owned()).collect();
    let users = root.join("Users");
    let Ok(parent) = pin(&users, false) else {
        return Ok(paths);
    };
    if !parent.metadata().is_ok_and(|m| m.is_dir()) {
        return Ok(paths);
    }
    let Ok(entries) = fs::read_dir(&users) else {
        return Ok(paths);
    };
    let mut profiles = BTreeSet::new();
    for entry in entries {
        stopped(cancel)?;
        let Ok(entry) = entry else { continue };
        let Some(temp) = entry.file_name().to_str().and_then(profile_temp) else {
            continue;
        };
        if pin(&entry.path(), false)
            .and_then(|f| f.metadata())
            .is_ok_and(|m| m.is_dir())
        {
            profiles.insert(temp);
        }
    }
    paths.extend(profiles);
    Ok(paths)
}

fn absolute(path: &Path) -> io::Result<char> {
    let s = path.to_str().ok_or_else(|| invalid("RMA:UnicodePath"))?;
    let [letter, b':', b'\\' | b'/', ..] = s.as_bytes() else {
        return Err(invalid("RMA:LocalDrivePathRequired"));
    };
    if !letter.is_ascii_alphabetic()
        || s[3..]
            .split_terminator(['\\', '/'])
            .any(|name| !valid_name(name))
    {
        return Err(invalid("RMA:UnsafePath"));
    }
    Ok(char::from(letter.to_ascii_uppercase()))
}

fn drive_root(root: &Path) -> io::Result<()> {
    absolute(root)?;
    if root.as_os_str().len() != 3 {
        return Err(invalid("RMA:DriveRootRequired"));
    }
    Ok(())
}

fn physical_letter(letter: char) -> io::Result<()> {
    let mut buffer = [0u16; 1024];
    // SAFETY: letter comes from absolute(). SDK uses the writable slice's length.
    let used = unsafe { QueryDosDeviceW(&HSTRING::from(format!("{letter}:")), Some(&mut buffer)) };
    if used == 0 {
        return Err(io::Error::last_os_error());
    }
    let end = buffer
        .iter()
        .position(|&c| c == 0)
        .ok_or_else(|| invalid("RMA:InvalidDosDevice"))?;
    let target = String::from_utf16_lossy(&buffer[..end]).to_ascii_uppercase();
    if target
        .strip_prefix(r"\DEVICE\HARDDISKVOLUME")
        .is_none_or(|number| number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(invalid("RMA:NetworkOrSubstitutedDrive"));
    }
    Ok(())
}

fn pin(path: &Path, read: bool) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0);
    if !read {
        opts.access_mode(FILE_READ_ATTRIBUTES.0);
    }
    let file = opts.open(path)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(invalid("RMA:ReparsePoint"));
    }
    Ok(file)
}

fn pin_if_present(path: &Path) -> io::Result<Option<File>> {
    match pin(path, false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// Open each component without following its final reparse point. Keeping all
/// parents open without FILE_SHARE_DELETE prevents replacing them by rename.
pub fn chain(path: &Path) -> io::Result<Vec<File>> {
    let letter = absolute(path)?;
    physical_letter(letter)?;
    let mut pins = Vec::new();
    let mut current = PathBuf::new();
    for c in path.components() {
        current.push(c);
        if !matches!(c, Component::Prefix(_)) {
            pins.push(pin(&current, false)?);
        }
    }
    Ok(pins)
}

pub fn check_path(path: &Path) -> io::Result<()> {
    chain(path).map(drop)
}

pub fn check_kernel(root: &Path) -> io::Result<()> {
    drive_root(root)?;
    let path = root.join(r"Windows\System32\ntoskrnl.exe");
    let _pins = chain(&path)?;
    let mut file = pin(&path, true)?;
    let mut header = [0u8; 64];
    file.read_exact(&mut header)?;
    let offset = u32::from_le_bytes([header[60], header[61], header[62], header[63]]);
    if &header[..2] != b"MZ" || !(64..=1_048_576).contains(&offset) {
        return Err(invalid("RMA:InvalidKernel"));
    }
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0u8; 4];
    file.read_exact(&mut pe)?;
    if &pe != b"PE\0\0" {
        return Err(invalid("RMA:InvalidKernel"));
    }
    Ok(())
}

pub fn free_bytes(path: &Path) -> io::Result<u64> {
    let _pins = chain(path)?;
    let mut free = 0;
    let path = HSTRING::from(path.as_os_str());
    // SAFETY: terminated, verified path and a writable ULARGE_INTEGER. Use
    // caller-available bytes so a quota never makes the scratch check optimistic.
    unsafe { GetDiskFreeSpaceExW(&path, Some(&mut free), None, None) }?;
    Ok(free)
}

fn occupied(root: &Path) -> io::Result<u64> {
    // Delay-load this Windows 10 1809+ query so older builds still launch.
    // Quota-dependent per-user totals cannot prove whole-volume free space.
    type Query = unsafe extern "system" fn(PCWSTR, *mut DISK_SPACE_INFORMATION) -> HRESULT;
    let lib = Library::open_already_loaded("kernel32.dll").map_err(io::Error::other)?;
    // SAFETY: official Kernel32 API, the exact GetDiskSpaceInformationW ABI.
    let query =
        unsafe { lib.get::<Query>(b"GetDiskSpaceInformationW\0") }.map_err(io::Error::other)?;
    let root = HSTRING::from(root.as_os_str());
    let mut data = DISK_SPACE_INFORMATION::default();
    // SAFETY: lifetime of kernel32 and root extends through the call. Typed SDK output.
    unsafe { query(PCWSTR(root.as_ptr()), &mut data) }.ok()?;
    let used = data
        .ActualTotalAllocationUnits
        .checked_sub(data.ActualAvailableAllocationUnits)
        .ok_or_else(|| invalid("RMA:VolumeCapacity"))?
        .max(data.UsedAllocationUnits);
    used.checked_mul(data.SectorsPerAllocationUnit.into())
        .and_then(|n| n.checked_mul(data.BytesPerSector.into()))
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid("RMA:VolumeCapacity"))
}

type FileId = (u32, u32, u32);

fn allocation(file: &File) -> Option<(FileId, u64)> {
    let handle = HANDLE(file.as_raw_handle());
    let mut id = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: borrowed live metadata handle and exact writable SDK output.
    unsafe { GetFileInformationByHandle(handle, &mut id) }.ok()?;
    // A nominal allocation for a sparse, compressed or tiered stream may
    // exceed its local physical footprint. Never deduct the nominal span.
    if id.dwFileAttributes
        & (FILE_ATTRIBUTE_COMPRESSED
            | FILE_ATTRIBUTE_SPARSE_FILE
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_REPARSE_POINT)
            .0
        != 0
    {
        return None;
    }
    let mut details = FILE_STANDARD_INFO::default();
    // SAFETY: FileStandardInfo requests exactly FILE_STANDARD_INFO. The native
    // structure is aligned and the byte count describes the entire writable value.
    unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileStandardInfo,
            (&raw mut details).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    }
    .ok()?;
    if details.Directory != 0
        || details.DeletePending != 0
        || details.NumberOfLinks != 1
        || id.nNumberOfLinks != 1
        || details.AllocationSize <= 0
        || id.nFileIndexHigh == 0 && id.nFileIndexLow == 0
    {
        return None;
    }
    Some((
        (id.dwVolumeSerialNumber, id.nFileIndexHigh, id.nFileIndexLow),
        details.AllocationSize as u64,
    ))
}

#[derive(Default)]
struct Excluded {
    seen: BTreeSet<FileId>,
    bytes: u64,
}

impl Excluded {
    fn add(&mut self, id: FileId, size: u64) -> io::Result<()> {
        if self.seen.insert(id) {
            self.bytes = self
                .bytes
                .checked_add(size)
                .ok_or_else(|| invalid("RMA:ExcludedOverflow"))?;
        }
        Ok(())
    }

    fn walk(
        &mut self,
        dir: &Path,
        remaining: &[&str],
        depth: u32,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        stopped(cancel)?;
        if depth > 96 {
            return Ok(());
        }
        // Locked files, unreadable subtrees, links and non-unique allocations
        // retain their full weight in the estimate, never a guessed deduction.
        let Ok(file) = pin(dir, false) else {
            return Ok(());
        };
        let Ok(meta) = file.metadata() else {
            return Ok(());
        };
        if meta.is_file() && remaining.is_empty() {
            if let Some((id, size)) = allocation(&file) {
                self.add(id, size)?;
            }
        } else if meta.is_dir() {
            if let Some((name, tail)) = remaining.split_first() {
                self.walk(&dir.join(name), tail, depth + 1, cancel)?;
            } else if let Ok(entries) = fs::read_dir(dir) {
                for item in entries {
                    stopped(cancel)?;
                    if let Ok(item) = item
                        && item.file_name().to_str().is_some_and(valid_name)
                    {
                        self.walk(&item.path(), &[], depth + 1, cancel)?;
                    }
                }
            }
        }
        Ok(())
    }
}

pub fn source_used(root: &Path, cancel: &AtomicBool) -> io::Result<u64> {
    stopped(cancel)?;
    drive_root(root)?;
    let _pins = chain(root)?;
    let initial = occupied(root)?;
    let mut skipped = Excluded::default();
    for pattern in capture_exclusions(root, cancel)? {
        let components: Vec<_> = pattern.split('\\').collect();
        skipped.walk(root, &components, 0, cancel)?;
    }
    let current = occupied(root)?.max(initial);
    current
        .checked_sub(skipped.bytes)
        .filter(|bytes| *bytes > 0)
        .ok_or_else(|| invalid("RMA:UnstableSourceSize"))
}

fn ensure_dir(path: &Path, fresh: bool) -> io::Result<File> {
    match fs::create_dir(path) {
        Ok(()) => (),
        Err(e) if !fresh && e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let file = pin(path, false)?;
    if !file.metadata()?.is_dir() {
        return Err(invalid("RMA:DestinationNotDirectory"));
    }
    Ok(file)
}

struct Transfer<'a> {
    cancel: &'a AtomicBool,
    bytes: u64,
}

impl Transfer<'_> {
    fn walk(
        &mut self,
        src: &Path,
        dst: Option<&Path>,
        depth: u32,
        expected_dir: Option<bool>,
    ) -> io::Result<()> {
        stopped(self.cancel)?;
        if depth > 96 {
            return Err(invalid("RMA:ToolTreeDepth"));
        }
        // Preflight must exercise the same read permission as the real copy.
        let mut input = pin(src, true)?;
        let meta = input.metadata()?;
        if expected_dir.is_some_and(|d| d != meta.is_dir()) {
            return Err(invalid("RMA:ToolEntryType"));
        }
        if meta.is_dir() {
            let _dest = dst.map(|path| ensure_dir(path, true)).transpose()?;
            for item in fs::read_dir(src)? {
                stopped(self.cancel)?;
                let item = item?;
                if !item.file_name().to_str().is_some_and(valid_name) {
                    return Err(invalid("RMA:UnsafeToolName"));
                }
                let destination = dst.map(|path| path.join(item.file_name()));
                self.walk(&item.path(), destination.as_deref(), depth + 1, None)?;
            }
        } else if meta.is_file() {
            let len = meta.len();
            self.bytes = self
                .bytes
                .checked_add(len)
                .ok_or_else(|| invalid("RMA:ToolSizeOverflow"))?;
            if let Some(dst) = dst {
                // Never truncate or follow a pre-existing destination, including
                // a hard link to any file outside this tree.
                let mut out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .share_mode(0)
                    .open(dst)?;
                let mut buf = vec![0u8; 256 * 1024];
                let mut left = len;
                while left > 0 {
                    stopped(self.cancel)?;
                    let n = left.min(buf.len() as u64) as usize;
                    input.read_exact(&mut buf[..n])?;
                    out.write_all(&buf[..n])?;
                    left -= n as u64;
                }
                out.sync_all()?;
            }
        } else {
            return Err(invalid("RMA:UnsupportedToolEntry"));
        }
        Ok(())
    }

    fn run(mut self, base: &Path, dest: Option<&Path>) -> io::Result<u64> {
        stopped(self.cancel)?;
        let _pins = chain(base)?;
        for (name, is_dir, required) in [
            ("diag-ui.exe", false, true),
            ("diag-cli.exe", false, true),
            ("config.toml", false, false),
            ("data", true, false),
            ("drivers", true, false),
        ] {
            let mut path = base.join(name);
            let mut to = dest.map(|d| d.join(name));
            let entry = pin_if_present(&path)?;
            if !required && entry.is_none() {
                continue;
            }
            let (source_driver, _target_driver);
            if name == "drivers" {
                path.push("pawnio");
                source_driver = pin_if_present(&path)?;
                if source_driver.is_none() {
                    continue;
                }
                _target_driver = to.as_deref().map(|d| ensure_dir(d, true)).transpose()?;
                to = to.map(|d| d.join("pawnio"));
            }
            self.walk(&path, to.as_deref(), 0, Some(is_dir))?;
        }
        Ok(self.bytes)
    }
}

pub fn tool_bytes(base: &Path, cancel: &AtomicBool) -> io::Result<u64> {
    Transfer { cancel, bytes: 0 }.run(base, None)
}

pub fn sync_tools(base: &Path, win_root: &Path, cancel: &AtomicBool) -> io::Result<()> {
    stopped(cancel)?;
    drive_root(win_root)?;
    let _src = chain(base)?;
    let _dst = chain(win_root)?;
    if inventory::disk_for_path(base)? == inventory::disk_for_path(win_root)? {
        return Err(invalid("RMA:ToolCopySameDisk"));
    }
    let tools = win_root.join("Tools");
    let _tools = ensure_dir(&tools, false)?;
    let destination = tools.join("pc-diag");
    let _guard = ensure_dir(&destination, true)?;
    Transfer { cancel, bytes: 0 }
        .run(base, Some(&destination))
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain_local_syntax_rejects_unc_ads_devices_traversal_and_dot_aliases() {
        assert_eq!(
            absolute(Path::new(r"E:\RMA 影像\install.wim")).unwrap(),
            'E'
        );
        for bad in [
            r"\\server\share\file",
            r"\\?\C:\windows",
            r"\\.\PhysicalDrive1",
            r"C:relative",
            r"C:\one\..\two",
            r"C:\.\x",
            r"C:\file:stream",
            r"C:\LPT1.txt",
            r"D:\name.",
            r"D:\a ",
            r"D:\CONIN$",
            r"/tmp/file",
        ] {
            assert!(absolute(Path::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn dism_profile_exclusions_are_literal_and_cannot_inject_ini_lines() {
        assert_eq!(
            profile_temp("Test User-1.DOMAIN").as_deref(),
            Some(r"Users\Test User-1.DOMAIN\AppData\Local\Temp")
        );
        for name in [
            "",
            " foo",
            "foo ",
            ".",
            "..",
            r"..\Windows",
            "user;hidden",
            "[ExclusionException]",
            "a=b",
            "temp\r\n[section]",
            "NUL",
            "CON.txt",
            "x*",
            "a?",
            "%TEMP%",
            "名字",
        ] {
            assert_eq!(profile_temp(name), None, "{name:?}");
        }
    }

    #[test]
    fn shared_exclusions_stay_relative_and_allocations_are_counted_once() {
        for required in [
            "$ntfs.log",
            "pagefile.sys",
            "hiberfil.sys",
            "swapfile.sys",
            "System Volume Information",
            "$Recycle.Bin",
            "RECYCLER",
            r"Windows\CSC",
            r"Windows\Temp",
        ] {
            assert!(EXCLUSIONS.contains(&required));
        }
        assert!(EXCLUSIONS.iter().all(|s| {
            !s.contains([':', '/', '*', '?', '\r', '\n', '[', ']', ';'])
                && !s.starts_with('\\')
                && !s.contains("..")
        }));
        let mut e = Excluded::default();
        e.add((1, 2, 3), 32).unwrap();
        e.add((1, 2, 3), 32).unwrap();
        e.add((2, 2, 3), 8).unwrap();
        assert_eq!(e.bytes, 40);
    }

    #[test]
    fn cancelled_preflight_and_tool_copy_exit_before_opening_any_path() {
        let cancel = AtomicBool::new(true);
        let missing = Path::new("deliberately invalid");
        assert_eq!(
            capture_exclusions(missing, &cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(
            source_used(missing, &cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(
            tool_bytes(missing, &cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(
            sync_tools(missing, missing, &cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }
}
