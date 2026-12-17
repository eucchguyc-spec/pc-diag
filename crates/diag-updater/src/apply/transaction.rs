//! A single undo stack spans the entire release, including driver subdirectories.
use super::*;
use std::{collections::BTreeSet, thread, time::Duration};

// Rename by the original handle. A second process cannot swap a newly
// verified file for a different one in the interval before replacement.
#[cfg(windows)]
fn move_new(file: &File, _from: &Path, to: &Path) -> io::Result<()> {
    use std::mem::{align_of, offset_of, size_of};
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle},
    };
    let wide: Vec<_> = std::path::absolute(to)?.as_os_str().encode_wide().collect();
    if wide.len() >= 32767 || wide.contains(&0) {
        return Err(invalid("Update:InvalidRenamePath"));
    }
    const {
        assert!(align_of::<FILE_RENAME_INFO>() <= align_of::<usize>());
    }
    let len = wide.len() * size_of::<u16>();
    let bytes = size_of::<FILE_RENAME_INFO>() + len;
    let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let raw = storage.as_mut_ptr().cast::<u8>();
    // SAFETY: aligned zeroed storage covers the whole header plus len
    // bytes. FileName[1] already provides a trailing zero. The filename
    // starts at its field offset, not at the padded end of the struct.
    // Flags and RootDirectory remain zero (no replacement, absolute path).
    // The borrowed handle and both buffers outlive the synchronous call.
    unsafe {
        (*raw.cast::<FILE_RENAME_INFO>()).FileNameLength = len as u32;
        std::ptr::copy_nonoverlapping(
            wide.as_ptr().cast::<u8>(),
            raw.add(offset_of!(FILE_RENAME_INFO, FileName)),
            len,
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            raw.cast(),
            bytes as u32,
        )
    }
    .map_err(Into::into)
}

#[cfg(not(windows))]
fn move_new(_file: &File, from: &Path, to: &Path) -> io::Result<()> {
    if to.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

fn retry<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut left = 5;
    loop {
        match action() {
            Err(err) if left > 0 && matches!(err.raw_os_error(), Some(5 | 32 | 33 | 1224)) => {
                left -= 1;
                thread::sleep(Duration::from_millis(200));
            }
            other => return other,
        }
    }
}

fn regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) if !is_link(&info) && info.is_file() => Ok(true),
        Ok(_) => Err(invalid("Update:UnsafeFile")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

fn make_backup(path: &Path) -> io::Result<Option<(PathBuf, File)>> {
    if !regular(path)? {
        return Ok(None);
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    opts.access_mode(windows::Win32::Storage::FileSystem::DELETE.0 | FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    let file = retry(|| opts.open(path))?;
    let info = file.metadata()?;
    if is_link(&info) || !info.is_file() {
        return Err(invalid("Update:UnsafeBackup"));
    }
    let mut base = path.as_os_str().to_owned();
    base.push(".old");
    let mut dest = PathBuf::from(base);
    for i in 0..64 {
        match retry(|| move_new(&file, path, &dest)) {
            Ok(()) => return Ok(Some((dest, file))),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                let mut name = path.as_os_str().to_owned();
                name.push(format!(".{}.old", timestamp() + i));
                dest = PathBuf::from(name);
            }
            Err(err) => return Err(err),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

struct Change<'a> {
    file: &'a File,
    staged: PathBuf,
    target: PathBuf,
    backup: Option<(PathBuf, File)>,
    installed: bool,
}

fn rollback(changes: Vec<Change<'_>>) -> io::Result<()> {
    let mut complete = true;
    // Always unwind every entry. One locked file cannot prevent restoration
    // of an earlier executable or a second driver.
    for change in changes.into_iter().rev() {
        if change.installed
            && retry(|| move_new(change.file, &change.target, &change.staged)).is_err()
        {
            complete = false;
            continue;
        }
        if let Some((old, old_file)) = change.backup
            && retry(|| move_new(&old_file, &old, &change.target)).is_err()
        {
            // Keep a runnable file in place if even restoration was refused.
            if change.installed {
                let _ = retry(|| move_new(change.file, &change.staged, &change.target));
            }
            complete = false;
        }
    }
    if !complete {
        return Err(invalid("Update:RollbackIncompleteKeepBackups"));
    }
    Ok(())
}

fn apply(
    root: &Path,
    files: &VerifiedPayload,
    dirs: &mut Directories,
    install: impl Fn(&File, &Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    if files.members.is_empty() {
        return Err(invalid("Update:NoPayload"));
    }
    let stage = root.join(STAGING);
    let payload = stage.join(PAYLOAD);
    dirs.pin(root, false)?;
    dirs.pin(&stage, false)?;
    dirs.pin(&payload, false)?;
    let mut seen = BTreeSet::new();
    for file in files.iter() {
        let name = file.to_str().ok_or_else(|| invalid("Update:InvalidPath"))?;
        if archive::destination(name, false)?.as_ref() != Some(file)
            || !seen.insert(name.replace('\\', "/").to_ascii_lowercase())
        {
            return Err(invalid("Update:InvalidPath"));
        }
        dirs.parents(&payload, file, false)?;
        if !regular(&payload.join(file))? {
            return Err(io::ErrorKind::NotFound.into());
        }
        dirs.parents(root, file, true)?;
        regular(&root.join(file))?;
    }

    // Fail closed after an interrupted process or incomplete rollback: a
    // future startup must not silently remove the only remaining backups.
    let marker = stage.join(MARKER);
    File::create_new(&marker)?.sync_all()?;
    let mut changes = Vec::with_capacity(files.members.len());
    let result = (|| {
        for (file, handle) in &files.members {
            let target = root.join(file);
            let staged = payload.join(file);
            let backup = make_backup(&target)?;
            changes.push(Change {
                file: handle,
                target: target.clone(),
                staged: staged.clone(),
                backup,
                installed: false,
            });
            retry(|| install(handle, &staged, &target))?;
            if let Some(last) = changes.last_mut() {
                last.installed = true;
            }
        }
        fs::remove_file(&marker)
    })();
    if let Err(err) = result {
        rollback(changes)?;
        fs::remove_file(marker)?;
        return Err(err);
    }
    Ok(())
}

fn run(
    root: &Path,
    files: VerifiedPayload,
    install: impl Fn(&File, &Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let _guard = checked_install_dir(root)?;
    let mut dirs = Directories::default();
    let result = apply(root, &files, &mut dirs, install);
    drop(files);
    dirs.pinned.clear();
    if result.is_err() {
        for dir in dirs.created.into_iter().rev() {
            // Only directories created by this transaction, and only if empty.
            let _ = fs::remove_dir(dir);
        }
    }
    discard_staging(root);
    result
}

pub(crate) fn replace_files_with_rollback(
    exe_dir: &Path,
    files: VerifiedPayload,
) -> io::Result<()> {
    run(exe_dir, files, move_new)
}

#[cfg(test)]
pub(super) fn fail_driver(root: &Path, files: VerifiedPayload) -> io::Result<()> {
    run(root, files, |handle, from, to| {
        if to.ends_with("PawnIO.sys") {
            assert_eq!(fs::read(root.join("diag-ui.exe"))?, b"new UI");
            assert_eq!(
                fs::read(root.join("drivers/pawnio/PawnIOLib.dll"))?,
                b"new DLL"
            );
            assert_eq!(
                fs::read(root.join("drivers/pawnio/PawnIO.sys.old"))?,
                b"old SYS"
            );
            return Err(invalid("Test:LockedSys"));
        }
        move_new(handle, from, to)
    })
}
