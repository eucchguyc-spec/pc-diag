//! Time-aligned, read-only session diagnostics.
#[cfg(windows)]
pub mod hud;
#[cfg(windows)]
mod pdh;
#[cfg(windows)]
mod windows_target;
#[cfg(windows)]
pub use windows_target::enumerate_visible_windows;
#[cfg(windows)]
mod picker;
#[cfg(windows)]
pub use picker::{
    PickerUpdate, WindowPickerSession, start_click_window_picker, start_delayed_foreground_capture,
};

use diag_model::{SessionConfig, SessionReport, SessionSample, SessionSpikeEvent};
use std::{io, sync::atomic::AtomicBool};

pub enum Update {
    Sample(Box<SessionSample>),
    Spike(SessionSpikeEvent),
}
#[cfg(any(windows, test))]
mod etw;
#[cfg(windows)]
mod evidence;
#[cfg(any(windows, test))]
mod rules;
#[cfg(windows)]
mod runtime;

/// Blocking recording loop. DiagController runs this on a dedicated worker.
pub fn record(
    config: SessionConfig,
    cancel: &AtomicBool,
    emit: impl FnMut(Update),
) -> io::Result<SessionReport> {
    record_selected(config, None, cancel, emit)
}

/// A selected window can disappear or have its PID recycled between listing
/// and capture. The executable is an identity check only, never a PID fallback.
pub fn record_selected(
    config: SessionConfig,
    expected_exe: Option<&str>,
    cancel: &AtomicBool,
    emit: impl FnMut(Update),
) -> io::Result<SessionReport> {
    record_observed(config, expected_exe, cancel, emit, |_, _| {})
}

/// The observer runs on the sampler thread after late ETW events have been
/// applied. Its index is the first changed sample, including the new tick.
pub fn record_observed(
    config: SessionConfig,
    expected_exe: Option<&str>,
    cancel: &AtomicBool,
    emit: impl FnMut(Update),
    observe: impl FnMut(&SessionReport, usize),
) -> io::Result<SessionReport> {
    config.validate()?;
    #[cfg(windows)]
    {
        if !cancel.load(std::sync::atomic::Ordering::Acquire) {
            pdh::verify_selection(
                config.target_pid,
                expected_exe,
                windows_target::process_names,
            )?;
        }
        Ok(runtime::capture(
            config,
            expected_exe,
            cancel,
            emit,
            observe,
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = (expected_exe, cancel, emit, observe);
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}
