use super::{Corner, Frame, paint::Canvas};
use crate::windows_target::{frame_child_pid, root_identity};
use std::io;
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{
                ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
                MonitorFromWindow,
            },
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, w},
};

pub(super) fn pump() -> bool {
    let mut msg = MSG::default();
    // SAFETY: the MSG is local to this thread's queue. Bound the batch so a
    // stream of messages cannot starve the stop check.
    unsafe {
        for _ in 0..64 {
            if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                break;
            }
            if msg.message == WM_QUIT {
                return false;
            }
            DispatchMessageW(&msg);
        }
    }
    true
}

// SAFETY: registered only on the HUD thread. No Rust state, callbacks into the
// target application, or raw pointers to the recorder are stored on the HWND.
unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        // The worker is the sole owner of window destruction.
        WM_CLOSE => LRESULT(0),
        // SAFETY: forward the system's original message to the default handler.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Placement {
    pub origin: POINT,
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
}

pub(super) const COMPACT_HEIGHT: i32 = 84;
pub(super) const GRAPH_HEIGHT: i32 = 218;

pub(super) fn placement(bounds: RECT, corner: Corner, dpi: u32, graphs: bool) -> Option<Placement> {
    let dpi = dpi.clamp(96, 480);
    let scale = |n| (n * dpi as i32 + 48) / 96;
    let available = bounds.bottom.checked_sub(bounds.top)?;
    let height = if graphs && available >= scale(GRAPH_HEIGHT) {
        scale(GRAPH_HEIGHT)
    } else {
        scale(COMPACT_HEIGHT)
    };
    let (width, margin) = (scale(268), scale(12));
    let dx = bounds.right.checked_sub(bounds.left)?.checked_sub(width)?;
    let dy = bounds.bottom.checked_sub(bounds.top)?.checked_sub(height)?;
    if dx < 0 || dy < 0 {
        return None;
    }
    let mx = margin.min(dx / 2);
    let my = margin.min(dy / 2);
    let x = match corner {
        Corner::TopLeft | Corner::BottomLeft => bounds.left + mx,
        _ => bounds.right - width - mx,
    };
    let y = match corner {
        Corner::TopLeft | Corner::TopRight => bounds.top + my,
        _ => bounds.bottom - height - my,
    };
    Some(Placement {
        origin: POINT { x, y },
        width,
        height,
        dpi,
    })
}

fn foreground(pid: u32) -> Option<HWND> {
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    // SAFETY: foreground windows are borrowed and can disappear at any time.
    // Failed reads and own-process windows are treated as an immediate hide.
    unsafe {
        let hwnd = GetForegroundWindow();
        let owner = root_identity(hwnd)?;
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut class = [0u16; 128];
        let n = GetClassNameW(hwnd, &mut class);
        if n <= 0 {
            return None;
        }
        let class = &class[..n as usize];
        if [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ]
        .iter()
        .any(|name| class.iter().copied().eq(name.encode_utf16()))
        {
            return None;
        }
        let content = if class
            .iter()
            .copied()
            .eq("ApplicationFrameWindow".encode_utf16())
        {
            frame_child_pid(hwnd, owner)?
        } else {
            owner
        };
        if content != pid {
            return None;
        }
        let mut cloak = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            std::ptr::from_mut(&mut cloak).cast(),
            size_of::<u32>() as u32,
        )
        .ok()?;
        (cloak == 0 && root_identity(hwnd) == Some(owner)).then_some(hwnd)
    }
}

pub(super) struct Window {
    hwnd: HWND,
    class: HSTRING,
    instance: HINSTANCE,
    canvas: Option<Canvas>,
    shown: Option<Placement>,
}

impl Window {
    pub(super) fn open() -> io::Result<Self> {
        // SAFETY: this dedicated thread owns the class, popup and message loop.
        // The module is borrowed for the process lifetime. No game HWND is
        // used as parent or owner and no input is registered.
        unsafe {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let instance: HINSTANCE = GetModuleHandleW(None).map_err(io::Error::other)?.into();
            let class = HSTRING::from(format!("pc-diag.Hud.{}", GetCurrentThreadId()));
            let wc = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: windows::core::PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut window = Self {
                hwnd: HWND::default(),
                class,
                instance,
                canvas: None,
                shown: None,
            };
            window.hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST,
                &window.class,
                w!("pc-diag FPS"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )
            .map_err(io::Error::other)?;
            Ok(window)
        }
    }

    pub(super) fn hide(&mut self) {
        if self.shown.take().is_some() {
            // SAFETY: borrowed popup owned by the current thread.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    fn locate(&mut self, target: HWND, corner: Corner, graphs: bool) -> Option<Placement> {
        // SAFETY: queries borrow the target, monitor info and writable caller
        // buffers. Only our own hidden HUD is moved to obtain its actual DPI.
        unsafe {
            let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return None;
            }
            let screen = info.rcMonitor;
            let mut client = RECT::default();
            GetClientRect(target, &mut client).ok()?;
            let mut from = POINT::default();
            let mut to = POINT {
                x: client.right,
                y: client.bottom,
            };
            if !ClientToScreen(target, &mut from).as_bool()
                || !ClientToScreen(target, &mut to).as_bool()
            {
                return None;
            }
            if MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) != monitor {
                self.hide();
                SetWindowPos(
                    self.hwnd,
                    None,
                    screen.left,
                    screen.top,
                    1,
                    1,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
                .ok()?;
            }
            placement(
                RECT {
                    left: from.x.max(screen.left),
                    top: from.y.max(screen.top),
                    right: to.x.min(screen.right),
                    bottom: to.y.min(screen.bottom),
                },
                corner,
                GetDpiForWindow(self.hwnd),
                graphs,
            )
        }
    }

    pub(super) fn present(&mut self, corner: Corner, frame: &Frame, changed: bool) -> bool {
        let Some(target) = foreground(frame.pid) else {
            return false;
        };
        let Some(at) = self.locate(target, corner, frame.waveform.is_some()) else {
            return false;
        };
        if !changed && self.shown == Some(at) {
            return true;
        }
        if self.canvas.as_ref().is_none_or(|c| !c.fits(at)) {
            self.canvas = Canvas::new(at);
        }
        let Some(canvas) = &mut self.canvas else {
            return false;
        };
        canvas.draw(frame);
        // Recheck the identity after rendering. Never show the game metrics
        // on a newly focused window or while the display is being torn down.
        if foreground(frame.pid) != Some(target) || !canvas.publish(self.hwnd, at) {
            return false;
        }
        if self.shown.is_none() {
            // SAFETY: popup and dimensions are owned by the HUD thread.
            let show = unsafe {
                SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            };
            if show.is_err() {
                return false;
            }
        }
        self.shown = Some(at);
        true
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: destroy before unregistering the private class on its
        // creating thread, including partial initialization failures.
        unsafe {
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
            let _ = UnregisterClassW(&self.class, Some(self.instance));
        }
    }
}

#[test]
fn hidden_popup_owns_no_input_and_is_destroyed_on_its_thread() {
    std::thread::spawn(|| {
        let mut window = Window::open().unwrap();
        let hwnd = window.hwnd;
        // SAFETY: inspecting this worker's private, hidden test popup only.
        unsafe {
            let styles = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let required = WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST;
            assert_eq!(styles & required.0, required.0);
            assert!(!IsWindowVisible(hwnd).as_bool());
        }
        let frame = Frame {
            pid: std::process::id(),
            ..Default::default()
        };
        assert!(!window.present(Corner::TopLeft, &frame, true));
        let place = placement(
            RECT {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720,
            },
            Corner::TopLeft,
            96,
            false,
        )
        .unwrap();
        let mut canvas = Canvas::new(place).unwrap();
        canvas.draw(&frame);
        assert!(canvas.publish(hwnd, place));
        drop(window);
        // SAFETY: IsWindow accepts stale handles and does not dereference them in Rust.
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    })
    .join()
    .unwrap();
}
