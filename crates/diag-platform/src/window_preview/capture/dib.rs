//! Thread-confined top-down 32-bit DIB. No screen DC, disk file, or pixel
//! pointer leaves the worker.
use super::pixels::dib_len;
use std::ptr::{self, NonNull};
use windows::{
    Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
    },
    core::Owned,
};

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: owned memory DC, created with CreateCompatibleDC on this thread.
        let _ = unsafe { DeleteDC(self.0) };
    }
}

pub(super) struct Dib {
    // Drop order is intentional. After restoring the old selection, destroy
    // the DC before the bitmap, even if restoration itself failed.
    dc: MemoryDc,
    _bitmap: Owned<HBITMAP>,
    previous: HGDIOBJ,
    bits: NonNull<u8>,
    len: usize,
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: previous is the borrowed GDI object returned by the same
        // still-live memory DC when our bitmap was selected into it.
        unsafe { SelectObject(self.dc.0, self.previous) };
    }
}

impl Dib {
    pub(super) fn new(width: u32, height: u32, background: u8) -> Option<Self> {
        let len = dib_len(width, height)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: None requests a new thread-local screen-compatible memory DC.
        let raw = unsafe { CreateCompatibleDC(None) };
        if raw.is_invalid() {
            return None;
        }
        let dc = MemoryDc(raw);
        let mut pixels = ptr::null_mut();
        // SAFETY: the bounded header describes one uncompressed top-down
        // surface, with a writable out pointer and system-owned backing memory.
        let bitmap =
            unsafe { CreateDIBSection(Some(dc.0), &info, DIB_RGB_COLORS, &mut pixels, None, 0) }
                .ok()?;
        // SAFETY: the fresh HBITMAP is uniquely owned and freed by DeleteObject.
        let bitmap = unsafe { Owned::new(bitmap) };
        let bits = NonNull::new(pixels.cast::<u8>())?;
        // SAFETY: fresh 32-bit DIB rows require no padding. Initialize every
        // byte before drawing, including any portions a window leaves untouched.
        unsafe { bits.as_ptr().write_bytes(background, len) };
        // SAFETY: both handles are live, and the bitmap isn't selected elsewhere.
        let previous = unsafe { SelectObject(dc.0, (*bitmap).into()) };
        if previous.is_invalid() {
            return None;
        }
        Some(Self {
            dc,
            _bitmap: bitmap,
            previous,
            bits,
            len,
        })
    }

    pub(super) fn dc(&mut self) -> HDC {
        self.dc.0
    }

    pub(super) fn pixels(&self) -> Option<&[u8]> {
        // SAFETY: flush this thread's GDI batch before any CPU access. All
        // drawing calls have returned, and this slice cannot outlive the DIB.
        if !unsafe { GdiFlush() }.as_bool() {
            return None;
        }
        // SAFETY: initialized, contiguous top-down 32-bit storage, owned by
        // self._bitmap. The caller does not draw while the slice is live.
        Some(unsafe { std::slice::from_raw_parts(self.bits.as_ptr(), self.len) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offscreen_dibs_are_contiguous_initialized_and_reusable() {
        for i in 0..24 {
            let d = Dib::new(17, 9, i).unwrap();
            assert_eq!(d.pixels().unwrap(), [i; 17 * 9 * 4]);
        }
    }
}
