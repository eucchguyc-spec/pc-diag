//! Treat even signed archives as untrusted input. Validate the entire
//! directory first, then stream regular files to a fresh, private payload.
use super::*;
use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom};
use zip::{HasZipMetadata, ZipArchive};

const MAX_ENTRIES: usize = 512;
const MAX_ENTRY: u64 = 128 * 1024 * 1024;
const MAX_EXPANDED: u64 = 256 * 1024 * 1024;
const MODULE_DOCUMENTS: [&str; 3] = [
    "COPYING-Modules.txt",
    "THIRD_PARTY_NOTICES.md",
    "PawnIO.Modules-0.2.12-source.zip",
];

fn valid_part(part: &str) -> bool {
    if part.is_empty()
        || part.len() > 180
        || part.starts_with(['.', ' '])
        || part.ends_with(['.', ' '])
        || part.contains("..")
        || !part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-()+".contains(&b))
    {
        return false;
    }
    let base = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(base.as_str(), "CON" | "AUX" | "PRN" | "NUL")
        && !base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
}

fn checked_name(name: &str, directory: bool) -> io::Result<String> {
    let normalized = name.replace('\\', "/");
    let name = normalized.strip_suffix('/').unwrap_or(&normalized);
    if name.len() > 512
        || name.split('/').count() > MAX_DEPTH
        || !name.split('/').all(valid_part)
        || (!directory && normalized.ends_with('/'))
    {
        return Err(invalid("Update:UnsafeZipPath"));
    }
    Ok(name.to_owned())
}

// None means a validated directory or an explicitly preserved subtree.
// Never silently sanitize a dangerous component into an allowed file name.
pub(super) fn destination(name: &str, directory: bool) -> io::Result<Option<PathBuf>> {
    let name = checked_name(name, directory)?;
    let parts: Vec<_> = name.split('/').collect();
    let bad = || invalid("Update:UnsafeZipPath");
    let top = parts[0];
    if DEFAULT_PRESERVED_PATHS
        .iter()
        .any(|p| top.eq_ignore_ascii_case(p.trim_end_matches('/')))
        || top.eq_ignore_ascii_case("data")
    {
        return Ok(None);
    }
    if !directory
        && parts.len() == 1
        && let Some(allowed) = ROOT_FILES.iter().find(|s| top.eq_ignore_ascii_case(s))
    {
        return Ok(Some(PathBuf::from(allowed)));
    }
    if top.eq_ignore_ascii_case("redist") {
        return match (directory, name.as_str()) {
            (true, "redist") => Ok(None),
            (false, INSTALLER) => Ok(Some(PathBuf::from(INSTALLER))),
            _ => Err(bad()),
        };
    }
    if !top.eq_ignore_ascii_case("drivers")
        || parts
            .get(1)
            .is_some_and(|s| !s.eq_ignore_ascii_case("pawnio"))
    {
        return Err(bad());
    }
    if directory {
        return Ok(None);
    }
    if parts.len() < 3 || name.to_ascii_lowercase().ends_with(".old") {
        return Err(bad());
    }
    let mut out = PathBuf::from("drivers").join("pawnio");
    out.extend(&parts[2..]);
    Ok(Some(out))
}

fn zip_error(_: zip::result::ZipError) -> io::Error {
    invalid("Update:InvalidZip")
}

// zip 6 indexes by name, so a duplicate central entry can otherwise hide an
// earlier unsafe one. The release format is a small, single-disk non-ZIP64 ZIP.
fn declared_count(file: &mut File) -> io::Result<usize> {
    let len = file.metadata()?.len();
    let size = len.min(22 + u64::from(u16::MAX));
    file.seek(SeekFrom::Start(len - size))?;
    let mut tail = vec![0; size as usize];
    file.read_exact(&mut tail)?;
    file.rewind()?;
    let trailer = tail
        .windows(22)
        .enumerate()
        .rev()
        .find_map(|(offset, row)| {
            let comment = usize::from(u16::from_le_bytes([row[20], row[21]]));
            (row.starts_with(b"PK\x05\x06") && offset + 22 + comment == tail.len()).then_some(row)
        })
        .ok_or_else(|| invalid("Update:MissingZipDirectory"))?;
    let count = usize::from(u16::from_le_bytes([trailer[10], trailer[11]]));
    if count == 0
        || count > MAX_ENTRIES
        || trailer[4..8] != [0; 4]
        || trailer[8..10] != trailer[10..12]
    {
        return Err(invalid("Update:ZipDirectoryLimit"));
    }
    Ok(count)
}

// ZipArchive resolves names from the central directory. Also reject local
// headers that name a different file, even though we would never use it.
fn check_local_name(file: &mut File, offset: u64, central: &[u8]) -> io::Result<()> {
    let mut header = [0; 30];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut header)?;
    let size = usize::from(u16::from_le_bytes([header[26], header[27]]));
    if !header.starts_with(b"PK\x03\x04") || size != central.len() || size > 513 {
        return Err(invalid("Update:ZipHeaderMismatch"));
    }
    let mut local = [0u8; 513];
    file.read_exact(&mut local[..size])?;
    if &local[..size] != central {
        return Err(invalid("Update:ZipHeaderMismatch"));
    }
    Ok(())
}

/// Shared structural preflight for releases and user-selected module archives.
/// Each caller supplies its own allowlist before writing anything to disk.
pub fn checked_zip(mut file: File) -> io::Result<ZipArchive<File>> {
    let count = declared_count(&mut file)?;
    // Duplicate the already opened handle. Never reopen by pathname.
    let mut local = file.try_clone()?;
    let mut zip = ZipArchive::new(file).map_err(zip_error)?;
    if count != zip.len() {
        return Err(invalid("Update:DuplicateZipPath"));
    }
    let mut total = 0;
    let mut names = BTreeSet::new();
    let mut ranges = Vec::new();
    let end = zip.central_directory_start();
    for index in 0..zip.len() {
        let item = zip.by_index_raw(index).map_err(zip_error)?;
        let attributes = item.get_metadata().external_attributes;
        let mode = (attributes >> 16) & 0o170000;
        if item.encrypted()
            || item.is_symlink()
            || attributes & 0x400 != 0
            || !matches!(mode, 0 | 0o100000 | 0o040000)
            || item.enclosed_name().is_none()
            || item.name().as_bytes() != item.name_raw()
        {
            return Err(invalid("Update:UnsafeZipEntry"));
        }
        check_local_name(&mut local, item.header_start(), item.name_raw())?;
        let start = item.data_start();
        let length = item.compressed_size();
        if start > end
            || length > end - start
            || item.size() > MAX_ENTRY
            || (item.is_dir() && item.size() != 0)
        {
            return Err(invalid("Update:ZipSizeLimit"));
        }
        total += item.size();
        if total > MAX_EXPANDED {
            return Err(invalid("Update:ZipSizeLimit"));
        }
        let key = checked_name(item.name(), item.is_dir())?.to_ascii_lowercase();
        if !names.insert(key) {
            return Err(invalid("Update:DuplicateZipPath"));
        }
        ranges.push((item.header_start(), start + length));
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|pair| pair[1].0 < pair[0].1) {
        return Err(invalid("Update:OverlappingZipEntries"));
    }
    Ok(zip)
}

// The full distribution is a distinct contract. Legacy signed archives
// without an installer keep their existing nested-file update semantics.
fn check_bundle(files: &[(usize, PathBuf)]) -> io::Result<()> {
    let mut kit = 0;
    for (_, path) in files {
        if !path.starts_with("drivers") {
            continue;
        }
        if path.parent() != Some(Path::new("drivers/pawnio"))
            || !(module_hash(path, &diag_model::PAWNIO_MODULES).is_some()
                || path
                    .file_name()
                    .is_some_and(|n| MODULE_DOCUMENTS.iter().any(|name| n == *name)))
        {
            return Err(invalid("Update:UnexpectedPawnioFile"));
        }
        kit += 1;
    }
    // checked_zip has already excluded duplicates. Installer-only packages
    // are supported, but partial kits and missing notices are not.
    if kit != 0 && kit != diag_model::PAWNIO_MODULES.len() + MODULE_DOCUMENTS.len() {
        return Err(invalid("Update:IncompletePawnioBundle"));
    }
    Ok(())
}

fn unpack(
    verified: File,
    exe_dir: &Path,
    installer_pin: &str,
    modules: &[(&str, &str); 6],
) -> io::Result<VerifiedPayload> {
    let mut zip = checked_zip(verified)?;
    let mut files = Vec::new();
    let mut redist = false;
    for index in 0..zip.len() {
        let item = zip.by_index_raw(index).map_err(zip_error)?;
        redist |= item.name().split(['/', '\\']).next() == Some("redist");
        if let Some(relative) = destination(item.name(), item.is_dir())? {
            files.push((index, relative));
        }
    }
    if files.is_empty() {
        return Err(invalid("Update:NoPayload"));
    }
    if redist {
        if !files.iter().any(|(_, path)| path == Path::new(INSTALLER)) {
            return Err(invalid("Update:MissingPawnioInstaller"));
        }
        check_bundle(&files)?;
    }
    let stage = exe_dir.join(STAGING);
    let payload = stage.join(PAYLOAD);
    let mut dirs = Directories::default();
    dirs.pin(exe_dir, false)?;
    dirs.pin(&stage, false)?;
    fs::create_dir(&payload)?;
    let mut paths = Vec::with_capacity(files.len());
    for (index, relative) in files {
        dirs.parents(&payload, &relative, true)?;
        let entry = zip.by_index(index).map_err(zip_error)?;
        let expected = entry.size();
        if redist && relative.components().count() > 1 && expected == 0 {
            return Err(invalid("Update:EmptyPawnioAsset"));
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use windows::Win32::Storage::FileSystem::{
                DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            };
            options
                .access_mode(DELETE.0 | FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0)
                .share_mode(FILE_SHARE_READ.0);
        }
        let mut dst = options.open(payload.join(&relative))?;
        // Read one byte beyond the stated length, both to observe the CRC
        // check at EOF and to cap a dishonest compressed stream.
        let written = io::copy(&mut entry.take(expected + 1), &mut dst)?;
        if written != expected {
            return Err(invalid("Update:ZipLengthMismatch"));
        }
        if redist {
            let pin = if relative == Path::new(INSTALLER) {
                Some(installer_pin)
            } else {
                module_hash(&relative, modules)
            };
            if let Some(digest) = pin
                && !matches_digest(&dst, digest)?
            {
                return Err(invalid("Update:PawnioHashMismatch"));
            }
        }
        dst.sync_all()?;
        paths.push((relative, dst));
    }
    Ok(VerifiedPayload {
        members: paths,
        _pins: dirs,
    })
}

pub(crate) fn extract_zip_safely(verified: File, exe_dir: &Path) -> io::Result<VerifiedPayload> {
    let result = unpack(
        verified,
        exe_dir,
        diag_model::PAWNIO_INSTALLER_SHA256,
        &diag_model::PAWNIO_MODULES,
    );
    if result.is_err() {
        discard_staging(exe_dir)
    }
    result
}

#[cfg(test)]
pub(super) fn synthetic_bundle(verified: File, exe_dir: &Path) -> io::Result<VerifiedPayload> {
    use sha2::{Digest, Sha256};
    let installer = format!("{:x}", Sha256::digest(b"official setup"));
    let module = format!("{:x}", Sha256::digest(b"official module"));
    let pins = diag_model::PAWNIO_MODULES.map(|(name, _)| (name, module.as_str()));
    unpack(verified, exe_dir, &installer, &pins)
}
