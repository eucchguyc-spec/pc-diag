//! All new and previous contents are staged before the first atomic rename.
//! Keep the portable update lock and directory handles for the entire batch.
use super::{MAX_FILE, ModuleImportError as Error, Payload};
use diag_updater::apply::{InstallLock, install_io::rename_by_handle, open_dir};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE,
    FILE_SHARE_READ,
};

pub(super) fn publish(exe_dir: &Path, files: &Payload) -> Result<(), Error> {
    let _lock = InstallLock::acquire(exe_dir).map_err(Error::destination)?;
    let base = fs::canonicalize(exe_dir).map_err(Error::destination)?;
    // Pin ancestors before following any descendant. The lock already pins
    // exe_dir, and excludes protected locations such as Program Files.
    let mut pins = Vec::new();
    for path in base
        .ancestors()
        .skip(1)
        .filter(|p| p.parent().is_some())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        pins.push(open_dir(path).map_err(Error::destination)?);
    }
    let drivers = base.join("drivers");
    let dir = drivers.join("pawnio");
    for path in [&drivers, &dir] {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(Error::destination(e)),
        }
        let pin = open_dir(path).map_err(Error::destination)?;
        if pin
            .metadata()
            .map_err(Error::destination)?
            .permissions()
            .readonly()
        {
            return Err(Error::ReadOnlyLocation);
        }
        pins.push(pin);
    }

    let mut changes = Vec::new();
    for (&name, data) in files {
        let target = dir.join(name);
        let old = existing(&target)?;
        if old.as_ref() == Some(data) {
            continue;
        }
        let previous = old
            .as_deref()
            .map(|bytes| Staged::write(&dir, bytes))
            .transpose()?;
        changes.push(Change {
            target,
            previous,
            next: Staged::write(&dir, data)?,
        });
    }

    for index in 0..changes.len() {
        let change = &mut changes[index];
        if let Err(err) = change
            .next
            .rename(&change.target, change.previous.is_some())
        {
            let mut incomplete = false;
            for applied in changes[..index].iter_mut().rev() {
                incomplete |= applied.undo().is_err();
            }
            if incomplete {
                return Err(Error::RollbackIncomplete);
            }
            return Err(Error::destination(err));
        }
    }
    Ok(())
}

fn existing(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    let file = match OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::destination(e)),
    };
    let info = file.metadata().map_err(Error::destination)?;
    if !info.is_file()
        || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || info.len() > MAX_FILE
    {
        return Err(Error::UnsafeDestination);
    }
    if info.permissions().readonly() {
        return Err(Error::ReadOnlyLocation);
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(Error::destination)?;
    if bytes.len() as u64 != info.len() {
        return Err(Error::UnsafeDestination);
    }
    Ok(Some(bytes))
}

struct Change {
    target: PathBuf,
    previous: Option<Staged>,
    next: Staged,
}

impl Change {
    fn undo(&mut self) -> io::Result<()> {
        if let Some(old) = self.previous.as_mut() {
            // Close the new destination before replacing it. Retain the
            // previous bytes in their .tmp sibling if restoration fails.
            self.next.file.take();
            old.temporary = false;
            old.rename(&self.target, true)
        } else {
            let tmp = self.next.tmp.clone();
            self.next.rename(&tmp, false)?;
            self.next.temporary = true;
            Ok(())
        }
    }
}

struct Staged {
    file: Option<File>,
    tmp: PathBuf,
    temporary: bool,
}

impl Staged {
    fn write(dir: &Path, data: &[u8]) -> Result<Self, Error> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..32 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!(".pc-diag-{}-{id}.tmp", std::process::id()));
            let file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .access_mode(DELETE.0 | FILE_GENERIC_WRITE.0)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(&tmp)
            {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(Error::destination(e)),
            };
            let mut staged = Self {
                file: Some(file),
                tmp,
                temporary: true,
            };
            let file = staged.file.as_mut().ok_or(Error::UnsafeDestination)?;
            file.write_all(data).map_err(Error::destination)?;
            file.sync_all().map_err(Error::destination)?;
            return Ok(staged);
        }
        Err(Error::UnsafeDestination)
    }

    fn rename(&mut self, target: &Path, replace: bool) -> io::Result<()> {
        let file = self.file.as_ref().ok_or(io::ErrorKind::InvalidInput)?;
        rename_by_handle(file, target, replace)?;
        self.temporary = false;
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        self.file.take();
        if self.temporary {
            let _ = fs::remove_file(&self.tmp);
        }
    }
}
