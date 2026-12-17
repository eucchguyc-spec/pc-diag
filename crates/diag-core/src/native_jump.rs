//! Explicit user-requested launches. All executable names are constants and
//! native Windows shell parameters are built only from validated components.
use diag_events::{EventSliceError, export_event_slice_evtx, strip_extended_prefix, valid_channel};
use diag_model::NativeJumpTarget;
pub use diag_platform::devices::valid_device_instance_id;
use std::{
    ffi::OsString,
    fs, io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use thiserror::Error;
use windows::{
    Win32::{
        System::SystemInformation::GetSystemDirectoryW,
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, w},
};

#[derive(Debug, Error)]
pub enum JumpError {
    #[error("Invalid event channel")]
    InvalidChannel,
    #[error("Invalid device instance ID")]
    InvalidDevice,
    #[error("Diagnostic file not found")]
    MissingFile,
    #[error("Expected a local .dmp or Report.wer path")]
    InvalidFile,
    #[error("Native jump I/O ({:?}, OS {:?})", .0.kind(), .0.raw_os_error())]
    Io(#[from] io::Error),
    #[error("ShellExecuteW failed ({0})")]
    Launch(isize),
}

#[derive(Debug, Clone)]
pub struct JumpOutcome {
    pub fallback_used: bool,
    pub record_missing: bool,
    pub record_id: Option<u64>,
    pub message: String,
    pub view_path: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
enum Tool {
    EventViewer,
    Explorer,
    Device(String),
    Services,
}

struct Launch {
    tool: Tool,
    parameters: String,
    outcome: JumpOutcome,
}

fn invalid_path() -> JumpError {
    io::Error::from(io::ErrorKind::InvalidInput).into()
}

fn shell_path(path: &Path) -> Result<String, JumpError> {
    let path = strip_extended_prefix(path.to_str().ok_or_else(invalid_path)?);
    if !Path::new(&path).is_absolute() || path.contains('"') || path.chars().any(char::is_control) {
        return Err(invalid_path());
    }
    Ok(path)
}

// EventData can contain arbitrary strings. Reject UNC, device namespaces,
// streams and non-diagnostic filenames before attempting filesystem access.
fn diagnostic_path(path: &Path) -> Result<(), JumpError> {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let disk = matches!(parts.next(), Some(Component::Prefix(p)) if
        matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
    if !disk
        || !path.is_absolute()
        || parts.any(|p| match p {
            Component::Normal(name) => name.to_string_lossy().contains([':', '"', '\0']),
            Component::RootDir => false,
            _ => true,
        })
        || !(path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("dmp"))
            || path
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("Report.wer")))
    {
        return Err(JumpError::InvalidFile);
    }
    Ok(())
}

fn live_parameters(channel: &str) -> String {
    if channel.contains(' ') {
        format!(r#"/c:"{channel}""#)
    } else {
        format!("/c:{channel}")
    }
}

fn prepare(
    target: &NativeJumpTarget,
    export: impl FnOnce(&str, u64, u64) -> Result<PathBuf, EventSliceError>,
) -> Result<Launch, JumpError> {
    use NativeJumpTarget::*;
    let mut fallback_used = false;
    let mut record_missing = false;
    let mut record_id = None;
    let mut view_path = None;
    let (tool, parameters, message) = match target {
        EventRecord { channel, .. } | EventChannel { channel } if !valid_channel(channel) => {
            return Err(JumpError::InvalidChannel);
        }
        EventRecord {
            channel,
            record_id: id,
            context_radius,
        } => {
            record_id = Some(*id);
            match export(channel, *id, *context_radius) {
                Ok(path) => {
                    let normal = shell_path(&path)?;
                    view_path = Some(PathBuf::from(&normal));
                    (
                        Tool::EventViewer,
                        format!(r#"/l:"{normal}""#),
                        format!("Opened {channel} event #{id} (±{context_radius})"),
                    )
                }
                Err(error) => {
                    fallback_used = true;
                    let reason = match error {
                        EventSliceError::InvalidChannel => return Err(JumpError::InvalidChannel),
                        EventSliceError::NotFound => {
                            record_missing = true;
                            "not found in live log".into()
                        }
                        e => format!("export failed ({e})"),
                    };
                    (
                        Tool::EventViewer,
                        live_parameters(channel),
                        format!("Event #{id} {reason} · opened {channel} channel"),
                    )
                }
            }
        }
        EventChannel { channel } => (
            Tool::EventViewer,
            live_parameters(channel),
            format!("Opened {channel} channel"),
        ),
        FileInExplorer { path } => {
            let input = Path::new(path);
            diagnostic_path(input)?;
            let file = fs::canonicalize(input).map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => JumpError::MissingFile,
                _ => JumpError::Io(e),
            })?;
            diagnostic_path(&file)?;
            if !file.metadata()?.is_file() {
                return Err(JumpError::MissingFile);
            }
            let normal = shell_path(&file)?;
            (
                Tool::Explorer,
                format!(r#"/select,"{normal}""#),
                "Selected diagnostic file in Explorer".into(),
            )
        }
        DeviceProperties { instance_id: id } => {
            let arguments = diag_platform::devices::device_properties_arguments(id)
                .map_err(|_| JumpError::InvalidDevice)?;
            (
                Tool::Device(id.clone()),
                arguments,
                "Opened device properties".into(),
            )
        }
        ServicesConsole => (
            Tool::Services,
            "services.msc".into(),
            "Opened Windows Services".into(),
        ),
    };
    Ok(Launch {
        tool,
        parameters,
        outcome: JumpOutcome {
            fallback_used,
            record_missing,
            record_id,
            message,
            view_path,
        },
    })
}

fn system_directory() -> Result<PathBuf, JumpError> {
    let mut buf = [0u16; 1024];
    // SAFETY: the binding receives the full writable WCHAR buffer and its length.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() || buf[..n].contains(&0) {
        return Err(invalid_path());
    }
    let path = PathBuf::from(OsString::from_wide(&buf[..n]));
    if !path.is_absolute() {
        return Err(invalid_path());
    }
    Ok(path)
}

fn execute(launch: &Launch) -> Result<(), JumpError> {
    let system = system_directory()?;
    let program = match &launch.tool {
        Tool::EventViewer => system.join("eventvwr.exe"),
        Tool::Explorer => system
            .parent()
            .ok_or_else(invalid_path)?
            .join("explorer.exe"),
        Tool::Device(id) => {
            return diag_platform::devices::open_device_properties_dialog(id)
                .map_err(JumpError::Io);
        }
        Tool::Services => system.join("mmc.exe"),
    };
    let file = HSTRING::from(program.as_os_str());
    let params = HSTRING::from(launch.parameters.as_str());
    let cwd = HSTRING::from(system.as_os_str());
    // SAFETY: the executable is absolute, the working directory is System32,
    // and all terminated input buffers live through the synchronous call.
    // The return value is a status code, not an owned handle.
    let result =
        unsafe { ShellExecuteW(None, w!("open"), &file, &params, &cwd, SW_SHOWNORMAL) }.0 as isize;
    if result <= 32 {
        return Err(JumpError::Launch(result));
    }
    Ok(())
}

/// Block only the caller while exporting and dispatching. Never wait for the
/// opened window to close. GUI callers invoke this on a short-lived worker.
pub fn open_target(target: &NativeJumpTarget) -> Result<JumpOutcome, JumpError> {
    let launch = prepare(target, export_event_slice_evtx)?;
    execute(&launch)?;
    Ok(launch.outcome)
}

#[cfg(test)]
mod tests;
