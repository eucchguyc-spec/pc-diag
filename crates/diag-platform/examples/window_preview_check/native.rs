//! A separate process lets the production picker retain its self-PID filter.
//! The parent pipe closing also stops the fixtures if the harness exits early.
use diag_model::CaptureWindowCandidate as Candidate;
use std::{
    io::Read,
    process::{Child, Command, Stdio},
    sync::OnceLock,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{
                GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetCurrentThreadId,
                GetGuiResources, GetProcessHandleCount,
            },
        },
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, w},
};

static CHILD_ID: OnceLock<u32> = OnceLock::new();

pub fn fixture(w: &Candidate) -> bool {
    CHILD_ID.get() == Some(&w.pid) && w.host_pid.is_none()
}

pub struct Fixtures(pub Child);
impl Fixtures {
    pub fn start() -> std::io::Result<Self> {
        let child = Self(
            Command::new(std::env::current_exe()?)
                .arg("--fixtures")
                .stdin(Stdio::piped())
                .spawn()?,
        );
        CHILD_ID.set(child.0.id()).expect("one child");
        Ok(child)
    }
}
impl Drop for Fixtures {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        for _ in 0..100 {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // This Child is exclusively the fixture process we just created.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn serve() -> Result<(), Box<dyn std::error::Error>> {
    // SAFETY: STATIC is a predefined window class. Titles are static,
    // NUL-terminated strings. No parent, menu or creation data is borrowed.
    // The system icon is shared and may not be destroyed by this process.
    unsafe {
        let shared = LoadIconW(None, IDI_APPLICATION)?;
        for (style, title, show) in [
            (
                WS_EX_APPWINDOW,
                w!("pc-diag preview test"),
                SW_SHOWNOACTIVATE,
            ),
            (
                WS_EX_APPWINDOW,
                w!("pc-diag minimized test"),
                SW_SHOWMINNOACTIVE,
            ),
            (
                WS_EX_TOOLWINDOW,
                w!("pc-diag tool window"),
                SW_SHOWNOACTIVATE,
            ),
        ] {
            let hwnd = CreateWindowExW(
                style | WS_EX_NOACTIVATE,
                w!("STATIC"),
                title,
                WS_OVERLAPPEDWINDOW,
                16,
                16,
                400,
                225,
                None,
                None,
                None,
                None,
            )?;
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(shared.0 as isize)),
            );
            let _ = ShowWindow(hwnd, show);
        }
    }
    // SAFETY: numeric ID of this window-owning thread with a message queue.
    let id = unsafe { GetCurrentThreadId() };
    std::thread::spawn(move || {
        let _ = std::io::stdin().read(&mut [0u8]);
        // SAFETY: the thread belongs to this child, no pointers are posted.
        let _ = unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) };
    });
    let mut msg = MSG::default();
    // SAFETY: GetMessage writes to the live MSG before dispatch. A quit
    // message or error breaks the loop; Windows destroys this thread's HWNDs.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

pub fn raw_order() -> windows::core::Result<Vec<usize>> {
    unsafe extern "system" fn visit(h: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows is synchronous and data is unique for this call.
        let order = unsafe { &mut *(data.0 as *mut Vec<usize>) };
        if order.try_reserve(1).is_err() {
            return false.into();
        }
        order.push(h.0 as usize);
        true.into()
    }
    let mut order: Vec<usize> = Vec::new();
    let data = LPARAM(std::ptr::from_mut(&mut order) as isize);
    // SAFETY: the callback only stores numeric handles in the borrowed vector.
    unsafe { EnumWindows(Some(visit), data) }?;
    Ok(order)
}

pub fn same_order(windows: &[Candidate]) -> windows::core::Result<bool> {
    let order = raw_order()?;
    let ids: std::collections::HashSet<_> = windows.iter().map(|w| w.hwnd_raw).collect();
    Ok(windows.windows(2).all(|w| w[0].z_order < w[1].z_order)
        && order
            .into_iter()
            .filter(|id| ids.contains(id))
            .eq(windows.iter().map(|w| w.hwnd_raw)))
}

pub fn report_desktop(windows: &[Candidate]) -> windows::core::Result<()> {
    let count =
        |test: fn(&Candidate) -> bool| windows.iter().filter(|w| !fixture(w) && test(w)).count();
    let browser = count(|w| {
        matches!(
            w.process_name.to_ascii_lowercase().as_str(),
            "chrome.exe" | "msedge.exe" | "firefox.exe" | "brave.exe" | "opera.exe"
        )
    });
    let explorer = count(|w| w.process_name.eq_ignore_ascii_case("explorer.exe"));
    let notepad = count(|w| w.process_name.eq_ignore_ascii_case("notepad.exe"));
    let game = count(|w| {
        matches!(
            w.process_name.to_ascii_lowercase().as_str(),
            "valorant-win64-shipping.exe"
                | "cs2.exe"
                | "fortniteclient-win64-shipping.exe"
                | "minecraft.windows.exe"
        )
    });
    let uwp = count(|w| w.is_uwp_core_window);
    let minimized = count(|w| w.is_minimized);
    let z_order = same_order(windows)?;
    println!(
        "metadata only, excluding fixtures: total={} browser={browser} explorer={explorer} notepad={notepad} known_game={game} UWP={uwp} minimized={minimized} same_order={z_order}",
        count(|_| true)
    );
    Ok(())
}

#[derive(Debug)]
pub struct Resources {
    pub gdi: u32,
    pub user: u32,
    pub handles: u32,
    pub working_kib: usize,
    pub private_kib: usize,
}
impl Resources {
    pub fn read() -> windows::core::Result<Self> {
        let mut handles = 0;
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size,
            ..Default::default()
        };
        // SAFETY: borrowed pseudo-handle, writable outputs and the exact byte
        // size of a PROCESS_MEMORY_COUNTERS_EX, which extends the base prefix.
        unsafe {
            let process = GetCurrentProcess();
            GetProcessHandleCount(process, &mut handles)?;
            GetProcessMemoryInfo(process, std::ptr::from_mut(&mut counters).cast(), size)?;
            Ok(Self {
                gdi: GetGuiResources(process, GR_GDIOBJECTS),
                user: GetGuiResources(process, GR_USEROBJECTS),
                handles,
                working_kib: counters.WorkingSetSize / 1024,
                private_kib: counters.PrivateUsage / 1024,
            })
        }
    }
}
