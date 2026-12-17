use super::{build_event_xpath, strip_extended_prefix, valid_channel};
use crate::eventlog::native::exported_record_exists;
use std::{
    env, fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime},
};
use thiserror::Error;
use windows::{
    Win32::{
        Foundation::{
            ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE, WIN32_ERROR,
        },
        System::EventLog::{EvtExportLog, EvtExportLogChannelPath},
    },
    core::HSTRING,
};

const LIFETIME: Duration = Duration::from_secs(24 * 3600);
const MAX_VIEWS: usize = 20;
static WRITER: Mutex<()> = Mutex::new(());

#[derive(Debug, Error)]
pub enum EventSliceError {
    #[error("Invalid channel")]
    InvalidChannel,
    #[error("record not found")]
    NotFound,
    #[error("view file {kind:?}", kind = .0.kind())]
    Io(#[from] io::Error),
    #[error("{0} 0x{1:08X}")]
    Windows(&'static str, i32),
}

fn reparse_point(meta: &fs::Metadata) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn view_dir() -> io::Result<PathBuf> {
    let exe = env::current_exe()?;
    let root = fs::canonicalize(exe.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    if root.ancestors().any(|p| {
        p.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("AppData"))
    }) || ["APPDATA", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(env::var_os)
        .filter_map(|p| fs::canonicalize(p).ok())
        .any(|p| root.starts_with(p))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut dir = root.clone();
    for name in ["data", "tmp_views"] {
        dir.push(name);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || reparse_point(&meta) || fs::canonicalize(&dir)? != dir {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(dir)
}

fn view_name(channel: &str, id: u64) -> String {
    let clean = channel.replace(['/', ' '], "_");
    format!("jump_{clean}_{id}.evtx")
}

fn is_view(name: &str) -> bool {
    name.strip_prefix("jump_")
        .and_then(|s| s.strip_suffix(".evtx"))
        .and_then(|s| s.rsplit_once('_'))
        .is_some_and(|(channel, id)| {
            // A dot cannot occur in a sanitized channel. Only accept the
            // canonical, bounded slot numbers actually emitted by prepare.
            let channel = if let Some((base, slot)) = channel.rsplit_once(".view") {
                if slot.starts_with('0')
                    || !slot.bytes().all(|c| c.is_ascii_digit())
                    || !slot
                        .parse::<usize>()
                        .is_ok_and(|n| (1..MAX_VIEWS).contains(&n))
                {
                    return false;
                }
                base
            } else {
                channel
            };
            !channel.is_empty()
                && channel
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                && !id.is_empty()
                && id.bytes().all(|c| c.is_ascii_digit())
                && id.parse::<u64>().is_ok()
        })
}

// Reserve one slot for the next write. Expiry must never prevent a jump
// when an existing view is still being used by the Event Viewer.
fn prune(dir: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut views = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(is_view) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || reparse_point(&meta) {
            continue;
        }
        let Ok(stamp) = meta.modified() else { continue };
        views.push((stamp, entry.path()));
    }
    views.sort_unstable_by(|a, b| b.cmp(a));
    for (i, (stamp, file)) in views.into_iter().enumerate() {
        if i >= MAX_VIEWS - 1 || now.duration_since(stamp).is_ok_and(|d| d > LIFETIME) {
            let _ = fs::remove_file(file);
        }
    }
}

fn clear_previous(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !reparse_point(&meta) => fs::remove_file(path),
        Ok(_) => Err(io::ErrorKind::PermissionDenied.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn locked(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| WIN32_ERROR(code as u32)),
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_USER_MAPPED_FILE)
    )
}

fn prepare(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let (stem, tail) = name
        .rsplit_once('_')
        .filter(|(stem, _)| !stem.contains('.') && is_view(name))
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut path = dir.join(name);
    let mut slot = 0;
    // MMC may hold the previous radius open. EvtExportLog requires a fresh
    // file, so try bounded alternate slots only for a genuine sharing error.
    while let Err(error) = clear_previous(&path) {
        slot += 1;
        if slot >= MAX_VIEWS || !locked(&error) {
            return Err(error);
        }
        path = dir.join(format!("{stem}.view{slot}_{tail}"));
    }
    prune(dir, SystemTime::now());
    Ok(path)
}

/// Export one record or its numeric neighbourhood to a portable, temporary EVTX.
/// The returned absolute path is verified to contain the exact requested ID.
pub fn export_event_slice_evtx(
    channel: &str,
    record_id: u64,
    context_radius: u64,
) -> Result<PathBuf, EventSliceError> {
    if !valid_channel(channel) {
        return Err(EventSliceError::InvalidChannel);
    }
    let _guard = WRITER.lock().unwrap_or_else(|p| p.into_inner());
    let dir = view_dir()?;
    let path = prepare(&dir, &view_name(channel, record_id))?;
    let path = strip_extended_prefix(
        path.to_str()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?,
    );
    if !Path::new(&path).is_absolute() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
    }
    let file = HSTRING::from(path.as_str());
    let source = HSTRING::from(channel);
    let query = HSTRING::from(build_event_xpath(record_id, context_radius));
    // SAFETY: local channel session, terminated inputs valid until return, no
    // mutable aliases. EvtExportLog creates an archive and leaves the log intact.
    unsafe { EvtExportLog(None, &source, &query, &file, EvtExportLogChannelPath.0) }
        .map_err(|e| EventSliceError::Windows("EvtExportLog", e.code().0))?;
    let exact = build_event_xpath(record_id, 0);
    let failure = match exported_record_exists(&file, &exact) {
        Ok(true) => return Ok(path.into()),
        Ok(false) => EventSliceError::NotFound,
        Err(e) => EventSliceError::Windows("EVTX verification", e.code().0),
    };
    let _ = fs::remove_file(path);
    Err(failure)
}

#[cfg(test)]
mod tests;
