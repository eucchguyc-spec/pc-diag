//! Offline import of user-selected PawnIO modules. No DLL, driver or module
//! code executes here, and the archive never supplies an output path.
mod publish;
#[cfg(test)]
mod tests;

use diag_model::{ModuleTrust, PawnioModuleInfo};
use diag_platform::kernel_sensors::MODULES;
use diag_updater::apply::install_io::checked_zip;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::{self, Read},
    os::windows::fs::OpenOptionsExt,
    path::Path,
};
use windows::Win32::{Foundation::ERROR_WRITE_PROTECT, Storage::FileSystem::FILE_SHARE_READ};

const MAX_ARCHIVE: u64 = 16 << 20;
const MAX_FILE: u64 = 2 << 20;
const LICENSE: &str = "COPYING-Modules.txt";
type Payload = BTreeMap<&'static str, Vec<u8>>;

#[derive(Clone, Debug, serde::Serialize)]
pub struct ModuleImportReport {
    pub modules: Vec<PawnioModuleInfo>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModuleImportError {
    #[error("PawnIO:ReadOnlyLocation")]
    ReadOnlyLocation,
    #[error("PawnIO:InvalidOrUnsafeZip")]
    InvalidZip,
    #[error("PawnIO:ZipLimit (16 MiB archive, 2 MiB per file)")]
    SizeLimit,
    #[error("PawnIO:ExecutableInModuleZip")]
    Executable,
    #[error("PawnIO:DuplicateModuleOrLicense")]
    Duplicate,
    #[error("PawnIO:NoSupportedModules")]
    NoModules,
    #[error("PawnIO:UnsafeDestination")]
    UnsafeDestination,
    #[error("PawnIO:RollbackIncomplete (keep the .tmp backups in drivers/pawnio)")]
    RollbackIncomplete,
    #[error("PawnIO:ImportIO ({0})")]
    Io(#[from] io::Error),
}

impl ModuleImportError {
    fn destination(err: io::Error) -> Self {
        // A write-protected removable volume may report a raw Win32 error
        // even when the directory itself has no read-only attribute.
        if err.raw_os_error() == Some(ERROR_WRITE_PROTECT.0 as i32) {
            return Self::ReadOnlyLocation;
        }
        match err.kind() {
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                Self::ReadOnlyLocation
            }
            io::ErrorKind::InvalidData => Self::UnsafeDestination,
            _ => Self::Io(err),
        }
    }
}

/// Import the recognized subset of a PawnIO.Modules archive. The result
/// classifies each digest, with activation subject to a separate trust check.
pub fn import_pawnio_modules_zip(
    zip_path: &Path,
    exe_dir: &Path,
) -> Result<ModuleImportReport, ModuleImportError> {
    let files = read_zip(zip_path)?;
    let modules: Vec<_> = MODULES
        .into_iter()
        .filter_map(|(name, expected)| {
            let bytes = files.get(name)?;
            Some(module_info(name, bytes, expected))
        })
        .collect();
    if modules.is_empty() {
        return Err(ModuleImportError::NoModules);
    }
    publish::publish(exe_dir, &files)?;
    Ok(ModuleImportReport { modules })
}

fn module_info(name: &str, bytes: &[u8], expected: &str) -> PawnioModuleInfo {
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    let trust = if sha256 == expected {
        ModuleTrust::OfficialVerified
    } else {
        ModuleTrust::UnlistedVersion
    };
    PawnioModuleInfo {
        name: name.into(),
        sha256,
        trust,
    }
}

fn destination(leaf: &str) -> Result<Option<&'static str>, ModuleImportError> {
    if let Some((name, _)) = MODULES
        .into_iter()
        .find(|(name, _)| leaf.eq_ignore_ascii_case(name))
    {
        return Ok(Some(name));
    }
    if ["COPYING", "COPYING.txt", "LICENSE", "LICENSE.txt"]
        .iter()
        .any(|n| leaf.eq_ignore_ascii_case(n))
    {
        return Ok(Some(LICENSE));
    }
    if let Some((_, ext)) = leaf.rsplit_once('.')
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "exe" | "dll" | "sys" | "bat" | "ps1" | "com" | "cmd" | "msi" | "scr" | "vbs" | "js"
        )
    {
        return Err(ModuleImportError::Executable);
    }
    // Upstream ships many other hardware modules which pc-diag does not use.
    Ok(None)
}

fn read_zip(path: &Path) -> Result<Payload, ModuleImportError> {
    use ModuleImportError::{Duplicate, InvalidZip, SizeLimit};
    // Refuse concurrent writers and renames through the last CRC check.
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)?;
    let info = file.metadata()?;
    if !info.is_file() {
        return Err(InvalidZip);
    }
    if info.len() > MAX_ARCHIVE {
        return Err(SizeLimit);
    }
    let mut zip = checked_zip(file).map_err(|_| InvalidZip)?;
    let mut files = BTreeMap::new();
    let mut expanded = 0;
    for index in 0..zip.len() {
        let item = zip.by_index(index).map_err(|_| InvalidZip)?;
        let size = item.size();
        if size > MAX_FILE || size > MAX_ARCHIVE - expanded {
            return Err(SizeLimit);
        }
        expanded += size;
        if item.is_dir() {
            continue;
        }
        let leaf = item.name().rsplit(['/', '\\']).next().ok_or(InvalidZip)?;
        let Some(name) = destination(leaf)? else {
            continue;
        };
        if files.contains_key(name) {
            return Err(Duplicate);
        }
        // Read through EOF to check CRC, even when the uncompressed length
        // matches the untrusted directory. Stop at one extra byte.
        let mut bytes = Vec::with_capacity(size as usize);
        item.take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| InvalidZip)?;
        if size == 0 || bytes.len() as u64 != size {
            return Err(InvalidZip);
        }
        if name == LICENSE && (bytes.contains(&0) || std::str::from_utf8(&bytes).is_err()) {
            return Err(InvalidZip);
        }
        files.insert(name, bytes);
    }
    Ok(files)
}
