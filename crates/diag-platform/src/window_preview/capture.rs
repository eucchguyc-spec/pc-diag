//! Worker-only icon and single-frame preview retrieval. No desktop capture,
//! window activation, synthetic input or fallback to a monitor screenshot.
mod dib;
mod pixels;

use super::enumerate::{process_path, still_matches};
use diag_model::{CaptureWindowCandidate, RgbaThumbnail};
use dib::Dib;
pub use pixels::is_frame_blank;
use pixels::{ICON_SIZE, icon_rgba, scale_bgrx};
use std::os::windows::ffi::OsStrExt;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Storage::{
            FileSystem::GetDriveTypeW,
            Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        },
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
            WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
        },
        UI::{
            Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW},
            WindowsAndMessaging::{
                CopyIcon, DI_NORMAL, DrawIconEx, GCLP_HICON, GetClassLongPtrW,
                GetWindowDisplayAffinity, GetWindowRect, HICON, ICON_BIG, ICON_SMALL2, IsIconic,
                PW_RENDERFULLCONTENT, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT,
                SendMessageTimeoutW, WM_GETICON, WM_NULL,
            },
        },
    },
    core::{Owned, PCWSTR},
};

fn message(hwnd: HWND, msg: u32, param: u32) -> Option<usize> {
    let mut response = 0;
    // SAFETY: WM_GETICON and WM_NULL take only scalar input here. The
    // result is a local writable slot and the HWND is foreign, never ours.
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            msg,
            WPARAM(param as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            50,
            Some(&mut response),
        )
    };
    (ok.0 != 0).then_some(response)
}

fn draw(icon: &Owned<HICON>, background: u8) -> Option<Dib> {
    let mut dib = Dib::new(ICON_SIZE, ICON_SIZE, background)?;
    // SAFETY: live owned HICON and memory DC. The destination exactly
    // covers the selected bitmap and no background brush is supplied.
    unsafe {
        DrawIconEx(
            dib.dc(),
            0,
            0,
            **icon,
            ICON_SIZE as i32,
            ICON_SIZE as i32,
            0,
            None,
            DI_NORMAL,
        )
    }
    .ok()?;
    Some(dib)
}

fn rasterize(icon: Owned<HICON>) -> Option<RgbaThumbnail> {
    let black = draw(&icon, 0)?;
    let white = draw(&icon, 255)?;
    icon_rgba(black.pixels()?, white.pixels()?)
}

fn borrowed_icon(raw: usize) -> Option<RgbaThumbnail> {
    let handle = HICON(raw as *mut _);
    if handle.is_invalid() {
        return None;
    }
    // SAFETY: WM_GETICON and the class icon return borrowed handles.
    // CopyIcon validates the handle and makes a private copy for drawing.
    let copy = unsafe { CopyIcon(handle) }.ok()?;
    // SAFETY: the copy alone must be destroyed by this caller.
    rasterize(unsafe { Owned::new(copy) })
}

struct ComScope;
impl Drop for ComScope {
    fn drop(&mut self) {
        // SAFETY: balances this thread's successful CoInitializeEx, including S_FALSE.
        unsafe { CoUninitialize() };
    }
}

fn shell_icon(pid: u32) -> Option<RgbaThumbnail> {
    let path = process_path(pid)?;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // Never request an icon over the network or pass a truncated MAX_PATH.
    if path.len() < 5 || path.len() > 260 || path[1] != b':' as u16 || path[2] != b'\\' as u16 {
        return None;
    }
    let root = [path[0], path[1], path[2], 0];
    // SAFETY: the drive root is a live nul-terminated string.
    let drive = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
    if !matches!(drive, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK) {
        return None;
    }
    // SAFETY: this worker thread invokes shell APIs synchronously. Pair
    // success with CoUninitialize even on later early returns.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .ok()?;
    let _com = ComScope;
    let mut info = SHFILEINFOW::default();
    // SAFETY: the path and correctly sized result both remain live for the call.
    let result = unsafe {
        SHGetFileInfoW(
            PCWSTR(path.as_ptr()),
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if result == 0 || info.hIcon.is_invalid() {
        return None;
    }
    // SAFETY: SHGFI_ICON transfers ownership to the caller.
    rasterize(unsafe { Owned::new(info.hIcon) })
}

pub(super) fn icon(c: &CaptureWindowCandidate) -> Option<RgbaThumbnail> {
    // The worker validates the window identity before and after this call.
    let hwnd = HWND(c.hwnd_raw as *mut _);
    for variant in [ICON_BIG, ICON_SMALL2] {
        if let Some(icon) = message(hwnd, WM_GETICON, variant).and_then(borrowed_icon) {
            return Some(icon);
        }
    }
    // SAFETY: GCLP_HICON is a borrowed icon handle, not a pointer to follow.
    let class_icon = unsafe { GetClassLongPtrW(hwnd, GCLP_HICON) };
    borrowed_icon(class_icon).or_else(|| shell_icon(c.pid))
}

const UNAVAILABLE: &str = "ProtectedOrFullscreen";

fn check_surface(c: &CaptureWindowCandidate, hwnd: HWND) -> Result<(), &'static str> {
    if !still_matches(c) {
        return Err("WindowClosed");
    }
    // SAFETY: transient queries against the revalidated window. Display
    // affinity is unavailable on some non-layered windows.
    if c.is_minimized || unsafe { IsIconic(hwnd) }.as_bool() {
        return Err("Minimized");
    }
    let mut affinity = 0;
    // SAFETY: the affinity output lives for this synchronous call.
    if unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) }.is_ok() && affinity != 0 {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

pub(super) fn thumbnail(c: &CaptureWindowCandidate) -> Result<RgbaThumbnail, &'static str> {
    let hwnd = HWND(c.hwnd_raw as *mut _);
    check_surface(c, hwnd)?;
    let mut rect = RECT::default();
    // SAFETY: obtain the actual extent again in case the user resized the window.
    unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|_| UNAVAILABLE)?;
    let width = rect.right.abs_diff(rect.left);
    let height = rect.bottom.abs_diff(rect.top);
    for flags in [PW_RENDERFULLCONTENT, 0] {
        // PrintWindow itself is synchronous with no timeout. Avoid calling
        // an already unresponsive target. The worker pool remains bounded.
        message(hwnd, WM_NULL, 0).ok_or(UNAVAILABLE)?;
        let mut dib = Dib::new(width, height, 0).ok_or(UNAVAILABLE)?;
        check_surface(c, hwnd)?;
        // SAFETY: the borrowed target draws only to a thread-owned memory
        // DC, which remains valid for the duration of PrintWindow.
        if !unsafe { PrintWindow(hwnd, dib.dc(), PRINT_WINDOW_FLAGS(flags)) }.as_bool() {
            continue;
        }
        check_surface(c, hwnd)?;
        let image =
            scale_bgrx(dib.pixels().ok_or(UNAVAILABLE)?, width, height).ok_or(UNAVAILABLE)?;
        if is_frame_blank(&image.rgba, image.width, image.height) {
            return Err("BlankFrame");
        }
        return Ok(image);
    }
    Err(UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};

    #[test]
    fn drawing_icon_copies_preserves_the_borrowed_source() {
        // SAFETY: IDI_APPLICATION names a shared stock icon. Own only the copy.
        let shared = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap();
        // SAFETY: CopyIcon returns an independently owned icon for this test.
        let original = unsafe { Owned::new(CopyIcon(shared).unwrap()) };
        for _ in 0..20 {
            let image = borrowed_icon(original.0 as usize).unwrap();
            assert_eq!((image.width, image.height), (ICON_SIZE, ICON_SIZE));
            assert!(image.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 0));
        }
    }
}
