//! Read-only window metadata. Toolhelp snapshots provide executable names
//! without opening the target processes.
use super::{eligible_style, exposed_application};
use std::collections::HashMap;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::GetCurrentProcessId,
        },
        UI::WindowsAndMessaging::{
            EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW,
            GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
            GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_TOOLWINDOW,
        },
    },
    core::{BOOL, Owned},
};

pub(crate) fn process_names() -> Option<HashMap<u32, String>> {
    // SAFETY: read-only system process snapshot. No target handle is needed.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    // SAFETY: unique ownership of the fresh snapshot, closed on all exits.
    let snapshot = unsafe { Owned::new(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot is live and the sized output structure is writable.
    unsafe { Process32FirstW(*snapshot, &mut entry) }.ok()?;
    let mut names = HashMap::new();
    loop {
        let text = entry
            .szExeFile
            .split(|&c| c == 0)
            .next()
            .unwrap_or_default();
        names.insert(entry.th32ProcessID, String::from_utf16_lossy(text));
        // SAFETY: same live snapshot and writable process record.
        if unsafe { Process32NextW(*snapshot, &mut entry) }.is_err() {
            break;
        }
    }
    Some(names)
}

pub(super) fn roots() -> Vec<HWND> {
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: roots passes the unique, live Vec pointer for this callback.
        let list = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        if list.try_reserve(1).is_err() {
            return false.into();
        }
        list.push(hwnd);
        true.into()
    }
    let mut list = Vec::new();
    let data = LPARAM(std::ptr::from_mut(&mut list) as isize);
    // SAFETY: synchronous enumeration does not retain the pointer. The
    // callback only collects borrowed handles for immediate use here.
    if unsafe { EnumWindows(Some(collect), data) }.is_err() {
        list.clear();
    }
    list
}

pub(super) fn foreground() -> HWND {
    // SAFETY: borrowed handle, possibly null when focus is changing.
    unsafe { GetForegroundWindow() }
}

/// Query only the top-level owner PID, including a possible UWP frame host.
/// Skip this process before any window text requests.
pub(crate) fn root_identity(hwnd: HWND) -> Option<u32> {
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: writable DWORD output and borrowed window handle. Both
    // functions are local and neither retains the pointer.
    let (thread, this) = unsafe {
        (
            GetWindowThreadProcessId(hwnd, Some(&mut pid)),
            GetCurrentProcessId(),
        )
    };
    (thread != 0 && pid != 0 && pid != this).then_some(pid)
}

pub(crate) fn frame_child_pid(hwnd: HWND, host_pid: u32) -> Option<u32> {
    struct Child {
        host: u32,
        pid: Option<u32>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: frame_child_pid lends its local Child exclusively while
        // EnumChildWindows synchronously walks the descendants.
        let child = unsafe { &mut *(data.0 as *mut Child) };
        child.pid = root_identity(hwnd).filter(|&pid| pid != child.host);
        child.pid.is_none().into()
    }
    if hwnd.is_invalid() {
        return None;
    }
    let mut child = Child {
        host: host_pid,
        pid: None,
    };
    let data = LPARAM(std::ptr::from_mut(&mut child) as isize);
    // SAFETY: non-null parent HWND, state pointer valid through enumeration.
    // Stopping at the first suitable child is an intentional early return.
    let _ = unsafe { EnumChildWindows(Some(hwnd), Some(visit), data) };
    child.pid
}

pub(super) fn visible_surface(hwnd: HWND) -> Option<(RECT, String)> {
    // SAFETY: these APIs inspect a borrowed top-level window only. The
    // binding maps the null GW_OWNER handle of an unowned window to Err.
    let eligible = unsafe {
        eligible_style(
            IsWindowVisible(hwnd).as_bool(),
            IsIconic(hwnd).as_bool(),
            GetWindow(hwnd, GW_OWNER).is_ok(),
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0,
        )
    };
    if !eligible {
        return None;
    }
    let mut class = [0u16; 256];
    // SAFETY: windows-rs passes the full writable WCHAR count.
    let n = usize::try_from(unsafe { GetClassNameW(hwnd, &mut class) }).ok()?;
    let mut cloak = 0u32;
    let mut rect = RECT::default();
    // SAFETY: DWMWA_CLOAKED writes one DWORD. The RECT and DWORD outputs
    // are initialized and their lifetimes cover the calls.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            std::ptr::from_mut(&mut cloak).cast(),
            size_of::<u32>() as u32,
        )
        .ok()?;
        GetWindowRect(hwnd, &mut rect).ok()?;
    }
    if !exposed_application(&String::from_utf16_lossy(class.get(..n)?), cloak) {
        return None;
    }
    // SAFETY: the window belongs to another process. A disappeared window
    // or empty caption produces a zero length.
    let len = usize::try_from(unsafe { GetWindowTextLengthW(hwnd) }).ok()?;
    if len == 0 {
        return None;
    }
    // Bound the allocation even if a window reports an unreasonable length.
    let mut text = vec![0u16; len.min(32767) + 1];
    // SAFETY: windows-rs derives the capacity from the writable WCHAR slice.
    let n = usize::try_from(unsafe { GetWindowTextW(hwnd, &mut text) }).ok()?;
    Some((rect, String::from_utf16_lossy(text.get(..n)?)))
}

pub(super) fn monitor_bounds(hwnd: HWND) -> Option<(RECT, RECT)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: borrowed monitor and sized MONITORINFO. All rectangles use
    // the same virtual desktop coordinates, including negative offsets.
    let valid = unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    };
    valid.then_some((info.rcMonitor, info.rcWork))
}
