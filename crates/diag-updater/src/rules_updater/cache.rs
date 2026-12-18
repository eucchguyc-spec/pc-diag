//! The signature authenticates the *manifest*, so retain its original bytes
//! beside the payload. Verify both links on every load, including offline.
use super::{MAX_RULES_BYTES, Reply, SIGNATURE_LIMIT, Signed, valid_etag};
use crate::{Error, Result, apply};
use diag_model::KnownErrorsDb;
use ed25519_dalek::VerifyingKey;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const DB: &str = "known-errors.json";
const MANIFEST: &str = "known-errors-manifest.json";
const SIGNATURE: &str = "known-errors.json.sig";
const ETAG: &str = "known-errors.etag";

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Unsafe rules cache file")
}

fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    if apply::is_link(&meta) || !meta.is_file() || meta.len() > limit {
        return Err(invalid());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if apply::is_link(&meta) || !meta.is_file() {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid());
    }
    Ok(bytes)
}

pub(super) fn load(
    root: &Path,
    current: u64,
    key: &VerifyingKey,
) -> Result<(KnownErrorsDb, Option<String>)> {
    let _root = apply::open_dir(root)?;
    let dir = root.join("data");
    let _dir = apply::open_dir(&dir)?;
    // Read the validator first. A concurrent commit must never let an older
    // payload borrow the ETag of a replacement and suppress its next fetch.
    let etag = read(&dir.join(ETAG), 512)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|tag| valid_etag(tag));
    let signed = Signed::authenticate(
        Reply {
            bytes: read(&dir.join(MANIFEST), crate::MANIFEST_LIMIT)?,
            etag: None,
        },
        read(&dir.join(SIGNATURE), SIGNATURE_LIMIT)?,
        key,
        current,
    )?;
    if signed.manifest.db_version <= current {
        return Err(Error::Version);
    }
    let db = signed.verify_db(&read(&dir.join(DB), MAX_RULES_BYTES)?)?;
    // Never send a validator from a missing, corrupt or stale cache.
    Ok((db, etag))
}

struct Stage {
    dest: PathBuf,
    temp: PathBuf,
    pending: bool,
}

impl Stage {
    fn new(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<Self> {
        let dest = dir.join(name);
        match fs::symlink_metadata(&dest) {
            Ok(meta)
                if apply::is_link(&meta) || !meta.is_file() || meta.permissions().readonly() =>
            {
                return Err(invalid());
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut temp = dir.join(format!("{name}.tmp"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let mut file = match options.open(&temp) {
            // A previous shutdown may have left the conventional name in
            // place. Do not open, truncate or remove an unowned temp file.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let mut nonce = [0u8; 16];
                getrandom::fill(&mut nonce)
                    .map_err(|_| io::Error::other("Rules temporary name unavailable"))?;
                temp = dir.join(format!("{name}.{:032x}.tmp", u128::from_le_bytes(nonce)));
                options.open(&temp)?
            }
            result => result?,
        };
        let stage = Self {
            dest,
            temp,
            pending: true,
        };
        let result = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        result?;
        Ok(stage)
    }
    fn publish(&mut self) -> io::Result<()> {
        fs::rename(&self.temp, &self.dest)?;
        self.pending = false;
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if self.pending {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

pub(super) fn save(root: &Path, signed: &Signed, bytes: &[u8], key: &VerifyingKey) -> Result<()> {
    let _root = apply::checked_install_dir(root)?;
    let dir = root.join("data");
    match fs::create_dir(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let _dir = apply::checked_install_dir(&dir)?;
    let _claim = apply::TemporaryFile::create(dir.join("known-errors.lock"))?;
    // A second desktop or CLI may have installed a newer version during I/O.
    if load(root, signed.manifest.db_version, key).is_ok() {
        return Err(Error::Changed);
    }

    let mut payload = Stage::new(&dir, DB, bytes)?;
    let mut staged = Vec::new();
    for (name, content, limit) in [
        (SIGNATURE, signed.signature.as_slice(), SIGNATURE_LIMIT),
        (MANIFEST, signed.raw.as_slice(), crate::MANIFEST_LIMIT),
        (
            ETAG,
            signed.etag.as_deref().unwrap_or_default().as_bytes(),
            512,
        ),
    ] {
        let path = dir.join(name);
        let previous = match fs::symlink_metadata(&path) {
            Ok(meta) if apply::is_link(&meta) || !meta.is_file() => return Err(invalid().into()),
            // An oversized sidecar can never be a usable cache. Recover by
            // replacing it without allocating a copy for rollback.
            Ok(meta) if meta.len() > limit => None,
            Ok(_) => Some(read(&path, limit)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        staged.push((name, Stage::new(&dir, name, content)?, previous));
    }
    // All writes are durable before any rename. Replace the large DB last,
    // keeping only small sidecars in memory for rollback on rename failure.
    // A crash mid-commit fails closed via load()'s signature and hash checks.
    let result = staged
        .iter_mut()
        .try_for_each(|(_, stage, _)| stage.publish())
        .and_then(|()| payload.publish());
    if let Err(e) = result {
        for (name, stage, previous) in staged.into_iter().rev() {
            if !stage.pending {
                let _ = match previous {
                    Some(old) => Stage::new(&dir, name, &old).and_then(|mut s| s.publish()),
                    None => fs::remove_file(&stage.dest),
                };
            }
        }
        return Err(e.into());
    }
    Ok(())
}
