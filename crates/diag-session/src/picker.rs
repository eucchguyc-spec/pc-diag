//! A picker is active only after an explicit request. All HWNDs stay local to
//! its worker. The UI receives copied, platform-independent data.
use crate::windows_target::{resolve_root, root_identity};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use diag_model::WindowTargetInfo;
use std::{
    io, thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VIRTUAL_KEY, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
        },
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, WindowFromPoint,
        },
    },
};

const POLL: Duration = Duration::from_millis(30);
const REFRESH: Duration = Duration::from_millis(360);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerUpdate {
    Hover(WindowTargetInfo),
    /// Pointer no longer over an eligible window.
    Cleared,
    Countdown(u32),
    Picked(WindowTargetInfo),
    /// Deadline reached over the desktop, this app or another excluded target.
    Unavailable,
    Cancelled,
}

pub struct WindowPickerSession {
    pub updates: Receiver<PickerUpdate>,
    cancel: Sender<()>,
    worker: thread::JoinHandle<()>,
}

impl WindowPickerSession {
    pub fn cancel(&self) {
        let _ = self.cancel.try_send(());
    }

    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
}

impl Drop for WindowPickerSession {
    fn drop(&mut self) {
        // Wake even a worker sleeping between polls. A UI thread must never
        // wait for a window query. Dropping its receiver discards late replies.
        self.cancel();
    }
}

pub fn start_click_window_picker() -> io::Result<WindowPickerSession> {
    launch(None)
}

pub fn start_delayed_foreground_capture(delay_secs: u32) -> io::Result<WindowPickerSession> {
    launch(Some(delay_secs))
}

fn launch(delay: Option<u32>) -> io::Result<WindowPickerSession> {
    let (tx, updates) = unbounded();
    let (cancel, stop) = unbounded();
    let worker = thread::Builder::new()
        .name("diag-window-picker".into())
        .spawn(move || run(delay, &stop, &tx, down))?;
    Ok(WindowPickerSession {
        updates,
        cancel,
        worker,
    })
}

fn down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: no pointers. Only the high bit indicates current physical state.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

fn at_cursor() -> Option<HWND> {
    let mut pt = POINT::default();
    // SAFETY: pt is writable. Both HWNDs are borrowed references and may
    // disappear before the next call, in which case the result is invalid.
    unsafe {
        GetCursorPos(&mut pt).ok()?;
        let child = WindowFromPoint(pt);
        if child.is_invalid() {
            return None;
        }
        let root = GetAncestor(child, GA_ROOT);
        (!root.is_invalid()).then_some(root)
    }
}

#[derive(Default)]
struct HoverCache {
    key: Option<(HWND, u32)>,
    checked: Option<Instant>,
    value: Option<WindowTargetInfo>,
}

impl HoverCache {
    fn probe(&mut self, force: bool) -> Option<WindowTargetInfo> {
        let key = at_cursor().and_then(|hwnd| Some((hwnd, root_identity(hwnd)?)));
        // Avoid a process snapshot on every poll. Refresh an unchanged frame
        // periodically (title or hosted PID may change) and always on click.
        if force || self.key != key || self.checked.is_none_or(|t| t.elapsed() >= REFRESH) {
            self.key = key;
            self.checked = Some(Instant::now());
            self.value = key.and_then(|(hwnd, _)| resolve_root(hwnd));
        }
        self.value.clone()
    }
}

#[derive(Default)]
struct ClickState {
    armed: bool,
    hover: Option<WindowTargetInfo>,
}

impl ClickState {
    fn step(
        &mut self,
        left: bool,
        probe: impl FnOnce(bool) -> Option<WindowTargetInfo>,
    ) -> Option<PickerUpdate> {
        // Arm only after observing a released button. A drag that began on
        // an invalid window must never capture another window on the way out.
        let press = self.armed && left;
        self.armed = !left;
        let current = probe(press);
        if press && let Some(item) = current {
            return Some(PickerUpdate::Picked(item));
        }
        if self.hover == current {
            return None;
        }
        self.hover = current.clone();
        Some(current.map_or(PickerUpdate::Cleared, PickerUpdate::Hover))
    }
}

fn remaining(delay_secs: u32, elapsed: Duration) -> u32 {
    u64::from(delay_secs).saturating_sub(elapsed.as_secs()) as u32
}

// During Alt+Tab the foreground can briefly be null or point at the
// switcher. Only accept a window that still has focus after PID resolution.
fn foreground_pick(
    delay: u32,
    elapsed: Duration,
    target: Option<WindowTargetInfo>,
    still_foreground: bool,
) -> Option<PickerUpdate> {
    if let Some(target) = target.filter(|t| t.is_foreground && still_foreground) {
        return Some(PickerUpdate::Picked(target));
    }
    let deadline = Duration::from_secs(u64::from(delay)) + Duration::from_millis(1500);
    (elapsed >= deadline).then_some(PickerUpdate::Unavailable)
}

fn cancel_requested(delay: Option<u32>, key_down: &impl Fn(VIRTUAL_KEY) -> bool) -> bool {
    // Right-click belongs to the game during a foreground countdown.
    key_down(VK_ESCAPE) || (delay.is_none() && key_down(VK_RBUTTON))
}

fn run(
    delay: Option<u32>,
    stop: &Receiver<()>,
    tx: &Sender<PickerUpdate>,
    key_down: impl Fn(VIRTUAL_KEY) -> bool,
) {
    let started = Instant::now();
    let mut click = ClickState::default();
    let mut cache = HoverCache::default();
    let mut last_count = None;
    loop {
        let now = Instant::now();
        if !stop.is_empty() || cancel_requested(delay, &key_down) {
            break;
        }
        if let Some(secs) = delay {
            let n = remaining(secs, started.elapsed());
            if last_count != Some(n) {
                last_count = Some(n);
                if tx.send(PickerUpdate::Countdown(n)).is_err() {
                    return;
                }
            }
            if n == 0 {
                // SAFETY: no ownership transfer. Revalidate in the same
                // resolver as the pointer picker, including hosted windows.
                let hwnd = unsafe { GetForegroundWindow() };
                let target = resolve_root(hwnd);
                // SAFETY: borrowed HWND, compared without dereferencing.
                let same = unsafe { GetForegroundWindow() } == hwnd;
                if let Some(event) = foreground_pick(secs, started.elapsed(), target, same) {
                    let _ = tx.send(event);
                    return;
                }
                match stop.recv_timeout(Duration::from_millis(100)) {
                    Err(RecvTimeoutError::Timeout) => continue,
                    _ => break,
                }
            }
        } else if let Some(event) = click.step(key_down(VK_LBUTTON), |force| cache.probe(force)) {
            let picked = matches!(event, PickerUpdate::Picked(_));
            if tx.send(event).is_err() || picked {
                return;
            }
        }
        match stop.recv_timeout(POLL.saturating_sub(now.elapsed())) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => break,
        }
    }
    let _ = tx.send(PickerUpdate::Cancelled);
}

#[cfg(test)]
mod tests;
