//! A single undo stack spans the entire release, including driver subdirectories.
use super::*;
use std::{collections::BTreeSet, thread, time::Duration};

#[cfg(windows)]
fn move_new(file: &File, _from: &Path, to: &Path) -> io::Result<()> {
    rename_by_handle(file, to, false)
}

/// Rename a pinned file without re-opening the source by name. Updater
/// destinations must be absent. The module importer can also atomically
/// replace a validated destination after staging its rollback copy.
#[cfg(windows)]
pub fn rename_by_handle(file: &File, to: &Path, replace: bool) -> io::Result<()> {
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
    // RootDirectory remains zero (absolute path).
    // The borrowed handle and both buffers outlive the synchronous call.
    unsafe {
        (*raw.cast::<FILE_RENAME_INFO>()).Anonymous.ReplaceIfExists = u8::from(replace);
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

enum Previous {
    Preserve,
    Replace(Option<(PathBuf, File)>),
}

fn make_backup(path: &Path, module_pin: Option<&str>) -> io::Result<Previous> {
    if !regular(path)? {
        return Ok(Previous::Replace(None));
    }
    if module_pin.is_some() && fs::symlink_metadata(path)?.permissions().readonly() {
        return Ok(Previous::Preserve);
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{DELETE, FILE_READ_DATA};
        let read = if module_pin.is_some() {
            FILE_READ_DATA.0
        } else {
            0
        };
        opts.access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0 | read)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    let file = retry(|| opts.open(path))?;
    let info = file.metadata()?;
    if is_link(&info) || !info.is_file() {
        return Err(invalid("Update:UnsafeBackup"));
    }
    // Preserve individually imported custom or newer modules. Inspect the
    // exact handle used for rename, so a late file substitution cannot cause
    // the update to overwrite bytes the user chose to keep.
    if let Some(pin) = module_pin
        && !matches_digest(&file, pin)?
    {
        return Ok(Previous::Preserve);
    }
    let mut base = path.as_os_str().to_owned();
    base.push(".old");
    let mut dest = PathBuf::from(base);
    for i in 0..64 {
        match retry(|| move_new(&file, path, &dest)) {
            Ok(()) => return Ok(Previous::Replace(Some((dest, file)))),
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
    let bundle = files.has_installer();
    File::create_new(&marker)?.sync_all()?;
    let mut changes = Vec::with_capacity(files.members.len());
    let result = (|| {
        for (file, handle) in &files.members {
            let target = root.join(file);
            let staged = payload.join(file);
            let pin = if bundle {
                module_hash(file, &diag_model::PAWNIO_MODULES)
            } else {
                None
            };
            let Previous::Replace(backup) = make_backup(&target, pin)? else {
                continue;
            };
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
pub(super) fn fail_after_installer(root: &Path, files: VerifiedPayload) -> io::Result<()> {
    run(root, files, |handle, from, to| {
        if to.ends_with("diag-cli.exe") {
            assert_eq!(fs::read(root.join(INSTALLER))?, b"official setup");
            assert_eq!(
                fs::read(root.join("drivers/pawnio/LpcIO.bin"))?,
                b"official module"
            );
            return Err(invalid("Test:AfterInstaller"));
        }
        move_new(handle, from, to)
    })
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
