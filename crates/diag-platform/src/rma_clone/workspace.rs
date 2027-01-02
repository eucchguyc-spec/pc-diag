//! One private, uniquely named DISM workspace per operation. Parent and child
//! entries are pinned. Never recurse through a VSS link or any other reparse point.
use super::files;
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateSymbolicLinkW, DELETE,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo,
            GetFileInformationByHandle, GetFinalPathNameByHandleW, SYMBOLIC_LINK_FLAG_DIRECTORY,
            SetFileInformationByHandle, VOLUME_NAME_GUID, VOLUME_NAME_NT,
        },
        System::Com::CoCreateGuid,
    },
    core::{GUID, HSTRING, w},
};

fn unsafe_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "RMA:UnsafeWorkspace")
}

fn create_private(path: &Path) -> io::Result<()> {
    let name = HSTRING::from(path.as_os_str());
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: static SDDL, protected DACL inherited by files and directories.
    // Only Administrators and SYSTEM can read or alter captured machine data.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }?;
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        ..Default::default()
    };
    // SAFETY: live self-relative descriptor. An existing directory is never adopted.
    let result = unsafe { CreateDirectoryW(&name, Some(&security)) };
    // SAFETY: ConvertStringSecurityDescriptorToSecurityDescriptorW transfers one allocation.
    let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    result.map_err(Into::into)
}

fn shadow_name(path: &Path) -> io::Result<&str> {
    const PREFIX: &str = r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy";
    let text = path.to_str().ok_or_else(unsafe_path)?;
    let number = text
        .get(PREFIX.len()..)
        .and_then(|tail| tail.strip_suffix('\\'))
        .ok_or_else(unsafe_path)?;
    if !text[..PREFIX.len()].eq_ignore_ascii_case(PREFIX)
        || number.is_empty()
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(unsafe_path());
    }
    Ok(&text[r"\\?\GLOBALROOT".len()..text.len() - 1])
}

fn final_name(file: &File, nt: bool) -> io::Result<String> {
    let mut buffer = vec![0u16; 32768];
    let flags = if nt { VOLUME_NAME_NT } else { VOLUME_NAME_GUID };
    // SAFETY: borrowed live file and a writable buffer whose capacity the SDK supplies.
    let n = unsafe { GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), &mut buffer, flags) }
        as usize;
    if n == 0 {
        return Err(io::Error::last_os_error());
    }
    if n >= buffer.len() {
        return Err(unsafe_path());
    }
    String::from_utf16(&buffer[..n]).map_err(|_| unsafe_path())
}

/// Use a volume GUID for cleanup so a recycled drive letter never redirects
/// cleanup onto another medium. DISM itself receives a normal DOS path.
fn stable_path(file: &File, leaf: &str) -> io::Result<PathBuf> {
    let name = final_name(file, false)?;
    let path = PathBuf::from(&name);
    let valid = name
        .strip_prefix(r"\\?\Volume{")
        .and_then(|s| s.split_once(r"}\"))
        .is_some_and(|(id, _)| GUID::try_from(id).is_ok());
    if !valid
        || !path
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(leaf))
    {
        return Err(unsafe_path());
    }
    Ok(path)
}

fn open_entry(path: &Path, delete: bool) -> io::Result<File> {
    let access = FILE_READ_ATTRIBUTES.0 | if delete { DELETE.0 } else { 0 };
    OpenOptions::new()
        .read(true)
        .access_mode(access)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
}

fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: output is aligned, initialized and owned by this stack frame.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut data) }?;
    if data.nFileIndexLow == 0 && data.nFileIndexHigh == 0 {
        return Err(unsafe_path());
    }
    Ok((
        data.dwVolumeSerialNumber,
        data.nFileIndexHigh,
        data.nFileIndexLow,
    ))
}

fn mark_delete(file: &File) -> io::Result<()> {
    let delete = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // SAFETY: this is the exact no-follow handle we checked, with DELETE access.
    // FileDispositionInfo removes only this directory entry upon handle close.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const delete).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }?;
    Ok(())
}

fn descend(flags: u32) -> bool {
    flags & FILE_ATTRIBUTE_DIRECTORY.0 != 0 && flags & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
}

fn clear(directory: &Path, depth: usize) -> io::Result<()> {
    if depth > 96 {
        return Err(unsafe_path());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let mut components = Path::new(&name).components();
        if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
            return Err(unsafe_path());
        }
        let child = entry.path();
        let file = open_entry(&child, true)?;
        if descend(file.metadata()?.file_attributes()) {
            clear(&child, depth + 1)?;
        }
        mark_delete(&file)?;
    }
    Ok(())
}

struct Pinned {
    id: (u32, u32, u32),
    file: Option<File>,
}

impl Pinned {
    fn new(path: &Path, link: bool) -> io::Result<Self> {
        let file = open_entry(path, false)?;
        let metadata = file.metadata()?;
        // Metadata::is_dir may report false for a directory symlink opened
        // without following it. Use the two native attribute bits independently.
        if metadata.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 == 0
            || (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0) != link
        {
            return Err(unsafe_path());
        }
        Ok(Self {
            id: identity(&file)?,
            file: Some(file),
        })
    }
    fn remove(&mut self, path: &Path) -> io::Result<()> {
        // The sharing guard prevents rename throughout DISM. The DELETE
        // handle must prove it refers to the very same object after reopening.
        self.file.take();
        let file = match open_entry(path, true) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if identity(&file)? != self.id {
            return Err(unsafe_path());
        }
        mark_delete(&file)
    }
}

pub struct Workspace {
    path: PathBuf,
    stable: PathBuf,
    root: Option<Pinned>,
    link: Option<Pinned>,
    _parents: Vec<File>,
}

impl Workspace {
    pub fn new(scratch: &Path) -> io::Result<Self> {
        let parents = files::chain(scratch)?;
        if !parents.last().ok_or_else(unsafe_path)?.metadata()?.is_dir() {
            return Err(unsafe_path());
        }
        // SAFETY: CoCreateGuid returns a fresh owned value without pointer inputs.
        let id = unsafe { CoCreateGuid() }?;
        let leaf = format!("pc-diag-rma-{:032x}", id.to_u128());
        let path = scratch.join(&leaf);
        create_private(&path)?;
        let init: io::Result<(Pinned, PathBuf)> = (|| {
            let root = Pinned::new(&path, false)?;
            let stable = stable_path(root.file.as_ref().ok_or_else(unsafe_path)?, &leaf)?;
            Ok((root, stable))
        })();
        let (root, stable) = match init {
            Ok(first) => first,
            Err(e) => {
                // Creation succeeded but no payload has been written yet.
                // Only attempt removal as an empty directory, never recursive.
                let _ = fs::remove_dir(&path);
                return Err(e);
            }
        };
        Ok(Self {
            path,
            stable,
            root: Some(root),
            link: None,
            _parents: parents,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn mount_shadow(&mut self, shadow: &Path) -> io::Result<PathBuf> {
        let expected = shadow_name(shadow)?;
        if self.root.as_ref().is_none_or(|r| r.file.is_none()) || self.link.is_some() {
            return Err(unsafe_path());
        }
        let path = self.path.join("shadow");
        let stable = self.stable.join("shadow");
        // SAFETY: only a fixed child of our private directory may become a
        // symlink. The target has passed strict GLOBALROOT snapshot syntax.
        if unsafe {
            CreateSymbolicLinkW(
                &HSTRING::from(stable.as_os_str()),
                &HSTRING::from(shadow.as_os_str()),
                SYMBOLIC_LINK_FLAG_DIRECTORY,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        self.link = Some(Pinned::new(&stable, true)?);
        let verify = (|| {
            // This is the only deliberate follow. Query the kernel's final NT
            // device path, not the reparse buffer, then close the target handle.
            let actual = OpenOptions::new()
                .read(true)
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
                .open(&path)?;
            if !actual.metadata()?.is_dir()
                || !final_name(&actual, true)?
                    .trim_end_matches('\\')
                    .eq_ignore_ascii_case(expected)
            {
                return Err(unsafe_path());
            }
            Ok(())
        })();
        if let Err(e) = verify {
            self.unmount_shadow()?;
            return Err(e);
        }
        Ok(path)
    }

    pub fn unmount_shadow(&mut self) -> io::Result<()> {
        if let Some(link) = &mut self.link {
            retry(|| link.remove(&self.stable.join("shadow")))?;
            self.link = None;
        }
        Ok(())
    }

    pub fn cleanup(&mut self) -> io::Result<()> {
        self.unmount_shadow()?;
        if let Some(root) = &mut self.root {
            retry(|| {
                if let Some(pin) = &root.file {
                    if identity(pin)? != root.id || !descend(pin.metadata()?.file_attributes()) {
                        return Err(unsafe_path());
                    }
                    clear(&self.stable, 0)?;
                }
                root.remove(&self.stable)
            })?;
            self.root = None;
        }
        self._parents.clear();
        Ok(())
    }
}

fn retry(mut attempt: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..3 {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33 | 145)) => {
                std::thread::sleep(Duration::from_millis(100))
            }
            Err(e) => return Err(e),
        }
    }
    attempt()
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shadow_targets_are_exact_device_roots_only() {
        let p = r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy13\";
        assert_eq!(
            shadow_name(Path::new(p)).unwrap(),
            r"\Device\HarddiskVolumeShadowCopy13"
        );
        for bad in [
            r"\\server\share\",
            r"\\?\GLOBALROOT\Device\HarddiskVolume3\",
            r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy3\Windows\",
            r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy1\..\other\",
        ] {
            assert!(shadow_name(Path::new(bad)).is_err());
        }
    }
    #[test]
    fn cleanup_never_descends_into_a_link_or_leaf() {
        assert!(descend(FILE_ATTRIBUTE_DIRECTORY.0));
        assert!(!descend(
            FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0
        ));
        assert!(!descend(FILE_ATTRIBUTE_REPARSE_POINT.0));
        assert!(!descend(0));
    }
}
