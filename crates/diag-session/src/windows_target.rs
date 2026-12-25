//! Shared target policy for the window list, cursor and delayed foreground pickers.
//! Keep the visible frame's title and geometry even when a child owns rendering.
mod native;
#[cfg(test)]
mod tests;

use diag_model::WindowTargetInfo;
pub(crate) use native::{frame_child_pid, process_names, root_identity};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};
use windows::Win32::Foundation::{HWND, RECT};

const FRAME_HOST: &str = "ApplicationFrameHost.exe";

fn eligible_style(visible: bool, minimized: bool, owned: bool, tool: bool) -> bool {
    visible && !minimized && !owned && !tool
}

fn exposed_application(class: &str, cloak: u32) -> bool {
    cloak == 0
        && !class.is_empty()
        && ![
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "MultitaskingViewFrame",
            "TaskSwitcherWnd",
            "Windows.UI.Core.CoreWindow",
        ]
        .iter()
        .any(|name| name.eq_ignore_ascii_case(class))
}

fn dimensions(rect: RECT, title: &str) -> Option<(u32, u32)> {
    let width = u32::try_from(i64::from(rect.right) - i64::from(rect.left)).ok()?;
    let height = u32::try_from(i64::from(rect.bottom) - i64::from(rect.top)).ok()?;
    (width >= 120 && height >= 80 && !title.trim().is_empty()).then_some((width, height))
}

fn covers(window: RECT, area: RECT) -> bool {
    area.left < area.right
        && area.top < area.bottom
        && window.left <= area.left
        && window.top <= area.top
        && window.right >= area.right
        && window.bottom >= area.bottom
}

fn application_pid(
    names: &HashMap<u32, String>,
    frame: u32,
    child: impl FnOnce() -> Option<u32>,
) -> Option<(u32, &str)> {
    let name = names.get(&frame)?;
    if !name.eq_ignore_ascii_case(FRAME_HOST) {
        return (!name.is_empty()).then_some((frame, name));
    }
    // A suspended or disappearing frame may have no content process. Avoid
    // accidentally sampling the shared host in that case.
    let pid = child()?;
    let name = names.get(&pid)?;
    (!name.is_empty() && !name.eq_ignore_ascii_case(FRAME_HOST)).then_some((pid, name))
}

fn area(w: &WindowTargetInfo) -> u64 {
    u64::from(w.width) * u64::from(w.height)
}

fn rank(mut windows: Vec<WindowTargetInfo>) -> Vec<WindowTargetInfo> {
    // Resolve duplicates before fullscreen priority. A smaller fullscreen
    // window on another monitor cannot displace the largest one for a PID.
    windows.sort_unstable_by_key(|w| {
        (
            Reverse(area(w)),
            !w.is_fullscreen_like,
            !w.is_foreground,
            w.hwnd,
        )
    });
    let mut seen = HashSet::new();
    windows.retain(|w| seen.insert(w.pid));
    windows.sort_by_cached_key(|w| {
        (
            !w.is_fullscreen_like,
            Reverse(area(w)),
            w.window_title.to_lowercase(),
            w.pid,
        )
    });
    windows
}

fn resolve(
    hwnd: HWND,
    foreground: HWND,
    frame: u32,
    names: &HashMap<u32, String>,
) -> Option<WindowTargetInfo> {
    let (rect, title) = native::visible_surface(hwnd)?;
    let (width, height) = dimensions(rect, &title)?;
    let (pid, exe) = application_pid(names, frame, || frame_child_pid(hwnd, frame))?;
    let fullscreen = native::monitor_bounds(hwnd)
        .is_some_and(|(screen, work)| covers(rect, screen) || covers(rect, work));
    // A window may close and its handle may be recycled during the scan.
    if root_identity(hwnd) != Some(frame) {
        return None;
    }
    Some(WindowTargetInfo {
        hwnd: hwnd.0 as usize as u64,
        pid,
        exe_name: exe.to_owned(),
        window_title: title.trim().to_owned(),
        width,
        height,
        is_fullscreen_like: fullscreen,
        is_foreground: foreground == hwnd,
    })
}

pub(crate) fn resolve_root(hwnd: HWND) -> Option<WindowTargetInfo> {
    let frame = root_identity(hwnd)?;
    let names = process_names()?;
    resolve(hwnd, native::foreground(), frame, &names)
}

/// Enumerate visible application windows, with a single process snapshot for
/// the whole scan. HWNDs stay local to the enumerating thread.
pub fn enumerate_visible_windows() -> Vec<WindowTargetInfo> {
    let Some(names) = process_names() else {
        return Vec::new();
    };
    let foreground = native::foreground();
    rank(
        native::roots()
            .into_iter()
            .filter_map(|hwnd| resolve(hwnd, foreground, root_identity(hwnd)?, &names))
            .collect(),
    )
}
