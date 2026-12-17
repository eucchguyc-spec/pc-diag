//! Per-HWND targets for the visual picker. The session's legacy process
//! ranking intentionally has different semantics (one largest window per PID).
use diag_model::CaptureWindowCandidate;
use std::{collections::HashMap, ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{
            EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW,
            GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect,
            GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
            IsWindowVisible, WINDOWPLACEMENT, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST,
        },
    },
    core::{BOOL, Owned, PWSTR},
};

const HOST: &str = "ApplicationFrameHost.exe";
const CORE: &str = "Windows.UI.Core.CoreWindow";

#[derive(Default)]
struct RawWindowMeta {
    window: CaptureWindowCandidate,
    class: String,
    style: u32,
    visible: bool,
    visible_owner: bool,
    cloaked: u32,
}

fn should_include_alt_tab_window(meta: &RawWindowMeta, own_pid: u32) -> bool {
    let w = &meta.window;
    if w.pid == 0
        || w.pid == own_pid
        || !meta.visible
        || meta.cloaked != 0
        || w.title.trim().is_empty()
        || meta.class.is_empty()
        || [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            CORE,
        ]
        .iter()
        .any(|class| meta.class.eq_ignore_ascii_case(class))
    {
        return false;
    }
    // Iconic windows are still candidates. APPWINDOW overrides style and
    // owner exclusions, but never visibility, DWM cloaking or shell filtering.
    meta.style & WS_EX_APPWINDOW.0 != 0
        || (!meta.visible_owner && meta.style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0)
}

fn core_pid(
    host: u32,
    own_pid: u32,
    children: impl IntoIterator<Item = (u32, String)>,
) -> Option<u32> {
    children.into_iter().find_map(|(pid, class)| {
        (pid != 0 && pid != own_pid && pid != host && class.eq_ignore_ascii_case(CORE))
            .then_some(pid)
    })
}

fn resolve(
    meta: RawWindowMeta,
    own_pid: u32,
    mut name: impl FnMut(u32) -> String,
    core: impl FnOnce() -> Option<u32>,
) -> Option<CaptureWindowCandidate> {
    if !should_include_alt_tab_window(&meta, own_pid) {
        return None;
    }
    let mut w = meta.window;
    w.process_name = name(w.pid);
    // A frame without a discoverable content PID is never a recording target.
    // Retain an ordinary window when access to the image path is restricted.
    if w.process_name.eq_ignore_ascii_case(HOST)
        || (w.process_name.is_empty() && meta.class.eq_ignore_ascii_case("ApplicationFrameWindow"))
    {
        w.host_pid = Some(w.pid);
        w.pid = core()?;
        w.process_name = name(w.pid);
        if w.process_name.eq_ignore_ascii_case(HOST) {
            return None;
        }
        w.is_uwp_core_window = true;
    }
    w.is_topmost = meta.style & WS_EX_TOPMOST.0 != 0;
    Some(w)
}

pub(super) fn process_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: no inherited handle or write access. OpenProcess returns a
    // unique handle; Owned closes it on success and every early return.
    let process =
        unsafe { Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?) };
    let mut path = vec![0u16; 32_768];
    let mut size = path.len() as u32;
    // SAFETY: the live process handle and writable WCHAR buffer cover the call.
    // On success size is the number of characters excluding the terminator.
    unsafe {
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut size,
        )
    }
    .ok()?;
    let path = OsString::from_wide(path.get(..size as usize)?);
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn handles(parent: Option<HWND>) -> Vec<HWND> {
    unsafe extern "system" fn append(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: the synchronous enumerator borrows the local vector
        // exclusively and never retains the pointer after returning.
        let items = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        if items.try_reserve(1).is_err() {
            return false.into();
        }
        items.push(hwnd);
        true.into()
    }
    let mut items = Vec::new();
    let data = LPARAM(std::ptr::from_mut(&mut items) as isize);
    // SAFETY: both APIs invoke append synchronously with the same live vector.
    // EnumChildWindows does not define a success return value.
    unsafe {
        if let Some(parent) = parent {
            let _ = EnumChildWindows(Some(parent), Some(append), data);
        } else if EnumWindows(Some(append), data).is_err() {
            items.clear();
        }
    }
    items
}

fn pid(hwnd: HWND) -> Option<u32> {
    let mut value = 0;
    // SAFETY: borrowed window handle and writable DWORD, used synchronously.
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut value)) };
    (tid != 0 && value != 0).then_some(value)
}

fn window_class(hwnd: HWND) -> String {
    let mut class = [0u16; 256];
    // SAFETY: the binding uses the supplied slice's capacity in WCHARs.
    let n = unsafe { GetClassNameW(hwnd, &mut class) };
    String::from_utf16_lossy(class.get(..n as usize).unwrap_or_default())
}

fn hosted_pid(hwnd: HWND, host: u32) -> Option<u32> {
    core_pid(
        host,
        std::process::id(),
        handles(Some(hwnd))
            .into_iter()
            .filter_map(|child| Some((pid(child)?, window_class(child)))),
    )
}

fn cloaking(hwnd: HWND) -> Option<u32> {
    let mut value = 0u32;
    // SAFETY: DWMWA_CLOAKED writes exactly one DWORD into value.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            std::ptr::from_mut(&mut value).cast(),
            size_of::<u32>() as u32,
        )
    }
    .ok()?;
    Some(value)
}

fn has_visible_owner(mut hwnd: HWND) -> bool {
    // Owner chains can change during enumeration. Bound the work even if
    // a handle is recycled into a cycle.
    for _ in 0..64 {
        // SAFETY: both APIs inspect borrowed windows. A missing owner
        // produces a null HWND and is mapped to Err by windows-rs.
        unsafe {
            let Ok(owner) = GetWindow(hwnd, GW_OWNER) else {
                return false;
            };
            if IsWindowVisible(owner).as_bool() {
                return true;
            }
            hwnd = owner;
        }
    }
    true
}

fn window_title(hwnd: HWND) -> Option<String> {
    // SAFETY: only foreign top-level windows reach this point. Guard the
    // allocation against changing or excessive caption lengths.
    let len = usize::try_from(unsafe { GetWindowTextLengthW(hwnd) }).ok()?;
    if len == 0 {
        return None;
    }
    let mut text = vec![0u16; len.min(32767) + 1];
    // SAFETY: writable buffer with capacity supplied by windows-rs.
    let count = usize::try_from(unsafe { GetWindowTextW(hwnd, &mut text) }).ok()?;
    Some(
        String::from_utf16_lossy(text.get(..count)?)
            .trim()
            .to_owned(),
    )
}

fn dimensions(r: RECT) -> (u32, u32) {
    let extent = |a: i32, b: i32| u32::try_from(i64::from(b) - i64::from(a)).unwrap_or_default();
    (extent(r.left, r.right), extent(r.top, r.bottom))
}

fn window_size(hwnd: HWND, minimized: bool) -> (u32, u32) {
    if minimized {
        let mut place = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: the placement record has the required size. An iconic
        // window's current RECT describes its icon rather than the app.
        return if unsafe { GetWindowPlacement(hwnd, &mut place) }.is_ok() {
            dimensions(place.rcNormalPosition)
        } else {
            (0, 0)
        };
    }
    let mut rect = RECT::default();
    // SAFETY: the call writes the bounds of a borrowed HWND to a local RECT.
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
        dimensions(rect)
    } else {
        (0, 0)
    }
}

/// Recheck identity before reading icons or pixels from a potentially
/// recycled HWND. The integer represents a window handle, never a pointer
/// to an object in the target process.
pub(super) fn still_matches(c: &CaptureWindowCandidate) -> bool {
    let hwnd = HWND(c.hwnd_raw as *mut _);
    let root = c.host_pid.unwrap_or(c.pid);
    let this = std::process::id();
    if hwnd.is_invalid() || c.pid == this || root == this || pid(hwnd) != Some(root) {
        return false;
    }
    // SAFETY: the borrowed window has just been checked against its owner.
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    visible
        && cloaking(hwnd) == Some(0)
        && c.host_pid
            .is_none_or(|host| hosted_pid(hwnd, host) == Some(c.pid))
}

/// Keep one row for each eligible top-level HWND, in enumeration order.
/// Neither duplicate executable names nor shared PIDs collapse distinct windows.
pub fn enumerate_alt_tab_windows() -> Vec<CaptureWindowCandidate> {
    let this = std::process::id();
    // SAFETY: borrowed, possibly null foreground HWND, used only for comparison.
    let foreground = unsafe { GetForegroundWindow() };
    let mut names = HashMap::new();
    let mut out = Vec::new();
    for hwnd in handles(None) {
        let Some(root) = pid(hwnd) else {
            continue;
        };
        // SAFETY: only inspect window metadata. Skip our process before
        // querying captions to avoid a synchronous call back into the UI.
        if root == this || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            continue;
        }
        let Some(title) = window_title(hwnd) else {
            continue;
        };
        let Some(cloaked) = cloaking(hwnd) else {
            continue;
        };
        // SAFETY: these APIs synchronously inspect borrowed HWNDs.
        let (style, is_minimized) = unsafe {
            (
                GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
                IsIconic(hwnd).as_bool(),
            )
        };
        let meta = RawWindowMeta {
            window: CaptureWindowCandidate {
                hwnd_raw: hwnd.0 as usize,
                z_order: out.len(),
                title,
                pid: root,
                is_minimized,
                is_foreground: foreground == hwnd,
                window_size: window_size(hwnd, is_minimized),
                ..Default::default()
            },
            class: window_class(hwnd),
            style,
            visible: true,
            visible_owner: style & WS_EX_APPWINDOW.0 == 0 && has_visible_owner(hwnd),
            cloaked,
        };
        let name = |pid| {
            names
                .entry(pid)
                .or_insert_with(|| {
                    process_path(pid)
                        .and_then(|path| {
                            path.file_name()
                                .map(|file| file.to_string_lossy().into_owned())
                        })
                        .unwrap_or_default()
                })
                .clone()
        };
        if let Some(window) = resolve(meta, this, name, || hosted_pid(hwnd, root))
            && pid(hwnd) == Some(root)
        {
            out.push(window);
        }
    }
    out
}

#[cfg(test)]
mod tests;
