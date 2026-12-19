//! File operations below the installation directory. The caller holds the
//! installation lock across staging, sensor shutdown and replacement.
mod archive;
mod transaction;

#[cfg(test)]
mod tests;

pub use crate::service::{AttachedServiceOverwriteDecision, evaluate_attached_service_path};
pub(crate) use archive::extract_zip_safely;
pub(crate) use transaction::replace_files_with_rollback;

/// Shared Windows primitives for the portable module importer in diag-core.
#[cfg(windows)]
#[doc(hidden)]
pub mod install_io {
    pub use super::{archive::checked_zip, transaction::rename_by_handle};
}

#[cfg(windows)]
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    process::CommandExt,
};
use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(windows)]
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

pub const DEFAULT_PRESERVED_PATHS: &[&str] = &["config.toml", "reports/", "snapshots/", "logs/"];
const ROOT_FILES: &[&str] = &["diag-ui.exe", "diag-cli.exe", "README.md", "LICENSE"];
const INSTALLER: &str = "redist/PawnIO_setup.exe";
const INSTALLER_NAME: &str = "PawnIO_setup.exe";
const STAGING: &str = ".update_staging";
const MARKER: &str = "rollback-required";
const PAYLOAD: &str = "payload";
const MAX_DEPTH: usize = 12;

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(crate) fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

// Keep directory handles open without FILE_SHARE_DELETE while modifying their
// descendants. Do not follow a junction, including a substituted staging root.
#[doc(hidden)]
pub fn open_dir(path: &Path) -> io::Result<File> {
    if is_link(&fs::symlink_metadata(path)?) {
        return Err(invalid("Update:ReparsePoint"));
    }
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    options
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0);
    #[cfg(not(windows))]
    options.read(true);
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if is_link(&metadata) || !metadata.is_dir() {
        return Err(invalid("Update:UnsafeDirectory"));
    }
    Ok(file)
}

/// The member handles deny external writes and renames from extraction
/// through service shutdown and commit. No staged path is later reopened.
pub(crate) struct VerifiedPayload {
    members: Vec<(PathBuf, File)>,
    _pins: Directories,
}
impl VerifiedPayload {
    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = &PathBuf> {
        self.members.iter().map(|(path, _)| path)
    }

    pub(crate) fn has_installer(&self) -> bool {
        self.iter().any(|p| p == Path::new(INSTALLER))
    }
}

fn module_hash<'a>(path: &Path, modules: &[(&str, &'a str); 6]) -> Option<&'a str> {
    if path.parent()? != Path::new("drivers/pawnio") {
        return None;
    }
    let leaf = path.file_name()?;
    modules
        .iter()
        .find_map(|(name, hash)| (leaf == *name).then_some(*hash))
}

fn matches_digest(mut file: &File, expected: &str) -> io::Result<bool> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek};
    // Hash the pinned handle, never a reopened path. The setup and module
    // payloads are small. Avoid scanning arbitrary-size local replacements.
    const LIMIT: u64 = 16 << 20;
    if file.metadata()?.len() > LIMIT {
        return Ok(false);
    }
    file.rewind()?;
    let mut sha = Sha256::new();
    let bytes = io::copy(&mut file.take(LIMIT + 1), &mut sha)?;
    Ok(bytes <= LIMIT && crate::verify::verify_sha256(expected, sha.finalize().into()).is_ok())
}

#[derive(Default)]
struct Directories {
    pinned: BTreeMap<PathBuf, File>,
    created: Vec<PathBuf>,
}

impl Directories {
    // Pin each component before proceeding to the next. create_dir_all
    // alone could follow an existing junction outside the portable tree.
    fn pin(&mut self, path: &Path, create: bool) -> io::Result<()> {
        if self.pinned.contains_key(path) {
            return Ok(());
        }
        if create {
            match fs::create_dir(path) {
                Ok(()) => self.created.push(path.to_path_buf()),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        self.pinned.insert(path.to_path_buf(), open_dir(path)?);
        Ok(())
    }

    fn parents(&mut self, root: &Path, relative: &Path, create: bool) -> io::Result<()> {
        let mut current = root.to_path_buf();
        self.pin(root, false)?;
        for part in relative
            .parent()
            .ok_or_else(|| invalid("Update:InvalidPath"))?
        {
            current.push(part);
            self.pin(&current, create)?;
        }
        Ok(())
    }
}

pub(crate) fn checked_install_dir(exe_dir: &Path) -> io::Result<File> {
    let guard = open_dir(exe_dir)?;
    let canonical = fs::canonicalize(exe_dir)?;
    let protected = canonical.components().any(|part| {
        ["AppData", "Program Files", "Program Files (x86)"]
            .iter()
            .any(|name| part.as_os_str().eq_ignore_ascii_case(name))
    }) || [
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramFiles",
        "ProgramW6432",
        "ProgramFiles(x86)",
    ]
    .into_iter()
    .filter_map(std::env::var_os)
    .filter(|path| !path.is_empty())
    .filter_map(|path| fs::canonicalize(path).ok())
    .any(|path| canonical.starts_with(path));
    if protected || canonical.parent().is_none() || guard.metadata()?.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Update:ReadOnlyLocation",
        ));
    }
    Ok(guard)
}

fn timestamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

// CREATE_NEW guarantees that an existing file (including a link) can never
// be opened for deletion. On Windows the kernel also cleans up after a crash.
pub(crate) struct TemporaryFile {
    file: File,
    #[cfg(not(windows))]
    path: PathBuf,
}
impl TemporaryFile {
    pub(crate) fn create(path: PathBuf) -> io::Result<Self> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(windows)]
        opts.share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0 | FILE_FLAG_OPEN_REPARSE_POINT.0);
        Ok(Self {
            file: opts.open(&path)?,
            #[cfg(not(windows))]
            path,
        })
    }
}
#[cfg(not(windows))]
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn is_directory_writable(exe_dir: &Path) -> bool {
    let probe = || -> io::Result<()> {
        let _guard = checked_install_dir(exe_dir)?;
        let path = exe_dir.join(format!(
            ".pc-diag-probe-{}-{}",
            std::process::id(),
            timestamp()
        ));
        let mut probe = TemporaryFile::create(path)?;
        probe.file.write_all(b"pc-diag")?;
        probe.file.sync_data()
    };
    probe().is_ok()
}

/// Shared by UI and CLI. In particular, a second launch cannot erase staging
/// or backups while another instance is still downloading or rolling back.
#[doc(hidden)]
pub struct InstallLock {
    _claim: TemporaryFile,
    _directory: File,
}

impl InstallLock {
    pub fn acquire(exe_dir: &Path) -> io::Result<Self> {
        let directory = checked_install_dir(exe_dir)?;
        let claim = TemporaryFile::create(exe_dir.join(".pc-diag-update.lock")).map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Update:AnotherInstanceIsUpdating",
                )
            } else {
                err
            }
        })?;
        Ok(Self {
            _claim: claim,
            _directory: directory,
        })
    }
}

fn purge_staging(exe_dir: &Path) -> io::Result<()> {
    let _guard = checked_install_dir(exe_dir)?;
    let staging = exe_dir.join(STAGING);
    let handle = match open_dir(&staging) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    match fs::symlink_metadata(staging.join(MARKER)) {
        Ok(_) => return Err(invalid("Update:RollbackIncompleteKeepBackups")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    drop(handle);
    // remove_dir_all does not traverse directory symlinks on Windows.
    fs::remove_dir_all(staging)
}

pub(crate) fn discard_staging(exe_dir: &Path) {
    let _ = purge_staging(exe_dir);
}

pub(crate) fn pin_staging(exe_dir: &Path) -> io::Result<File> {
    open_dir(&exe_dir.join(STAGING))
}

pub(crate) fn prepare_staging(exe_dir: &Path) -> io::Result<()> {
    let _guard = checked_install_dir(exe_dir)?;
    purge_staging(exe_dir)?;
    fs::create_dir(exe_dir.join(STAGING))
}

fn named_backup(name: &str, originals: &[&str]) -> bool {
    let name = name.to_ascii_lowercase();
    let Some(original) = name.strip_suffix(".old") else {
        return false;
    };
    originals.iter().any(|item| {
        original.eq_ignore_ascii_case(item)
            || original.rsplit_once('.').is_some_and(|(base, stamp)| {
                base.eq_ignore_ascii_case(item)
                    && !stamp.is_empty()
                    && stamp.bytes().all(|b| b.is_ascii_digit())
            })
    })
}

// Return true if the visitor elects to stop at the first candidate.
// The second pass revalidates entries under the update lock before deletion.
fn visit_backups(
    dir: &Path,
    depth: usize,
    originals: Option<&[&str]>,
    visit: &mut dyn FnMut(&Path) -> bool,
) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(info) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link(&info) {
            continue;
        }
        if info.is_dir() && depth > 0 && depth < MAX_DEPTH {
            if let Ok(_guard) = open_dir(&path)
                && visit_backups(&path, depth + 1, originals, visit)
            {
                return true;
            }
        } else if info.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("old"))
            && originals.is_none_or(|names| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| named_backup(name, names))
            })
            && visit(&path)
        {
            return true;
        }
    }
    false
}

fn walk_backups(exe_dir: &Path, mut visit: impl FnMut(&Path) -> bool) -> bool {
    let Ok(_root) = open_dir(exe_dir) else {
        return false;
    };
    if visit_backups(exe_dir, 0, Some(ROOT_FILES), &mut visit) {
        return true;
    }
    // An installer-only update may not have created a drivers directory.
    // Never recurse through redist or delete unrelated redistributables.
    let redist = exe_dir.join("redist");
    if let Ok(_redist) = open_dir(&redist)
        && visit_backups(&redist, 0, Some(&[INSTALLER_NAME]), &mut visit)
    {
        return true;
    }
    let drivers = exe_dir.join("drivers");
    let Ok(_drivers) = open_dir(&drivers) else {
        return false;
    };
    let pawnio = drivers.join("pawnio");
    if let Ok(_pawnio) = open_dir(&pawnio) {
        return visit_backups(&pawnio, 1, None, &mut visit);
    }
    false
}

pub fn cleanup_old_artifacts(exe_dir: &Path) {
    // Idle launches do not even create a transient lock file. In-progress
    // updates own the lock until after their cancellation cleanup finishes.
    if fs::symlink_metadata(exe_dir.join(STAGING)).is_err() && !walk_backups(exe_dir, |_| true) {
        return;
    }
    let Ok(_lock) = InstallLock::acquire(exe_dir) else {
        return;
    };
    if purge_staging(exe_dir).is_err() {
        return;
    }
    walk_backups(exe_dir, |path| {
        let _ = fs::remove_file(path);
        false
    });
}

pub fn spawn_updated_exe(exe_path: &Path) -> io::Result<()> {
    if !exe_path.is_absolute()
        || !exe_path.file_name().is_some_and(|leaf| {
            leaf.eq_ignore_ascii_case("diag-cli.exe") || leaf.eq_ignore_ascii_case("diag-ui.exe")
        })
    {
        return Err(invalid("Update:InvalidLaunchTarget"));
    }
    let info = fs::symlink_metadata(exe_path)?;
    if is_link(&info) || !info.is_file() {
        return Err(invalid("Update:InvalidLaunchTarget"));
    }
    let mut cmd = Command::new(exe_path);
    cmd.arg("--post-update-cleanup");
    #[cfg(windows)]
    cmd.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    cmd.spawn().map(|_| ())
}
