//! GDI only. No swap chain or GPU Present stream of our own.
use super::{
    Frame, Waveform,
    native::{GRAPH_HEIGHT, Placement},
    waveform::Metric,
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow},
    },
    core::{Owned, PCWSTR, w},
};

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}
const BG: COLORREF = rgb(18, 18, 21);
const RULE: COLORREF = rgb(58, 58, 64);
const LABEL: COLORREF = rgb(170, 172, 182);
const TEXT: COLORREF = rgb(245, 245, 248);
const REC: COLORREF = rgb(234, 99, 99);
const AMBER: COLORREF = rgb(230, 178, 85);

#[cfg(test)]
mod tests;

impl Metric {
    fn color(self) -> COLORREF {
        match self {
            Self::Fps => rgb(97, 211, 186),
            Self::P99 => AMBER,
            Self::Cpu => rgb(115, 174, 247),
            Self::Gpu => rgb(191, 159, 244),
        }
    }
}

// CPU-rasterized strips keep GDI handle usage constant and retain narrow
// spikes when more than one sample falls into the same physical column.
#[derive(Default)]
struct Graph {
    columns: Vec<Option<(f32, f32)>>,
    pixels: Vec<u32>,
}

impl Graph {
    fn render(
        &mut self,
        wave: &Waveform,
        metric: Metric,
        limit: f32,
        w: usize,
        h: usize,
        dpi: u32,
    ) {
        self.columns.resize(w, None);
        self.pixels.resize(w * h, 0);
        wave.columns(metric, limit, &mut self.columns);
        let [red, green, blue, _] = metric.color().0.to_le_bytes();
        let tint = |base: u8, alpha: f32| {
            let channel =
                |color: u8| (f32::from(base) + (f32::from(color) - f32::from(base)) * alpha) as u8;
            u32::from_le_bytes([channel(blue), channel(green), channel(red), 0])
        };
        let radius = 0.77 * dpi as f32 / 96.;
        let bottom = h as f32 - 1. - radius;
        let project = |level: f32| bottom - level * (bottom - radius);
        let last = self.columns.iter().rposition(Option::is_some);
        for (x, col) in self.columns.iter().enumerate() {
            let line = col.map(|(lo, hi)| (project(hi), project(lo)));
            let vertical = [1, 2, 3].iter().any(|tick| x == tick * (w - 1) / 4);
            for y in 0..h {
                let base = if vertical {
                    41
                } else if y == h / 2 && x % 4 < 2 {
                    36
                } else {
                    25
                };
                let mut pixel = rgb(base, base, base + 4).0.swap_bytes() >> 8;
                if let Some((high, low)) = line {
                    let py = y as f32;
                    let distance = (high - py).max(py - low);
                    let stroke = (radius + 0.5 - distance).clamp(0., 1.);
                    let fill = if py > low {
                        0.22 * (1. - (py - low) / h as f32)
                    } else {
                        0.
                    };
                    let dot = if last == Some(x) {
                        (2. * radius + 0.5 - distance).clamp(0., 1.)
                    } else {
                        0.
                    };
                    pixel = tint(base, stroke.max(fill).max(dot));
                }
                self.pixels[y * w + x] = pixel;
            }
        }
    }

    fn blit(&self, dc: HDC, x: i32, y: i32, width: i32, height: i32) {
        assert!(width > 0 && height > 0 && self.pixels.len() == width as usize * height as usize);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: one DWORD per top-down BGRX pixel, naturally aligned.
        // GDI consumes the exact validated dimensions before returning.
        unsafe {
            SetDIBitsToDevice(
                dc,
                x,
                y,
                width as u32,
                height as u32,
                0,
                0,
                0,
                height as u32,
                self.pixels.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
            );
        }
    }
}

pub(super) struct Canvas {
    dc: HDC,
    _surface: Owned<HBITMAP>,
    main: Owned<HFONT>,
    caption: Owned<HFONT>,
    data: Owned<HFONT>,
    scale_font: Owned<HFONT>,
    graph: Graph,
    dpi: u32,
    width: i32,
    height: i32,
}

fn scale(n: i32, dpi: u32) -> i32 {
    (n * dpi as i32 + 48) / 96
}

fn font(height: i32, name: PCWSTR, weight: FONT_WEIGHT) -> Option<Owned<HFONT>> {
    // SAFETY: only static NUL-terminated font family names are supplied.
    let handle = unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            DEFAULT_PITCH.0 as u32,
            name,
        )
    };
    if handle.is_invalid() {
        return None;
    }
    // SAFETY: transfer ownership of this newly created, unselected font.
    Some(unsafe { Owned::new(handle) })
}

pub(super) fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 36000 {
        format!("{}h{:02}m", s / 3600, s / 60 % 60)
    } else if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}
pub(super) fn percent(value: Option<f32>) -> String {
    value
        .filter(|x| (0.0..=100.0).contains(x))
        .map(|v| format!("{v:.0}%"))
        .unwrap_or_else(|| "—".into())
}

pub(super) fn fps_text(f: &Frame) -> (String, bool) {
    if !f.etw {
        return ("ETW OFF".into(), false);
    }
    match f.fps.filter(|n| n.is_finite() && *n >= 0.) {
        Some(v) => (format!("{v:.0}"), true),
        None => ("WAITING".into(), false),
    }
}

impl Canvas {
    pub(super) fn new(at: Placement) -> Option<Self> {
        let dpi = at.dpi;
        let main = font(scale(28, dpi), w!("Consolas"), FW_BOLD)?;
        let caption = font(scale(12, dpi), w!("Segoe UI"), FW_SEMIBOLD)?;
        let data = font(scale(14, dpi), w!("Consolas"), FW_SEMIBOLD)?;
        let scale_font = font(scale(11, dpi), w!("Consolas"), FW_NORMAL)?;
        // SAFETY: screen DC is used only for matching the pixel format. No
        // screen pixels are read. It is released on all paths before return.
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return None;
            }
            let bitmap = CreateCompatibleBitmap(screen, at.width, at.height);
            let _ = ReleaseDC(None, screen);
            if bitmap.is_invalid() {
                return None;
            }
            let surface = Owned::new(bitmap);
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return None;
            }
            if SelectObject(dc, bitmap.into()).is_invalid() {
                let _ = DeleteDC(dc);
                return None;
            }
            let _ = SetBkMode(dc, TRANSPARENT);
            Some(Self {
                dc,
                _surface: surface,
                main,
                caption,
                data,
                scale_font,
                graph: Graph::default(),
                dpi,
                width: at.width,
                height: at.height,
            })
        }
    }

    fn px(&self, n: i32) -> i32 {
        scale(n, self.dpi)
    }

    fn write(
        &self,
        span: (i32, i32),
        y: i32,
        font: HFONT,
        ink: COLORREF,
        flags: DRAW_TEXT_FORMAT,
        s: &str,
    ) {
        let mut words = s.encode_utf16().collect::<Vec<_>>();
        let mut r = RECT {
            left: self.px(span.0),
            right: self.px(span.1),
            top: self.px(y - 18),
            bottom: self.px(y + 18),
        };
        // SAFETY: all fonts and DC are owned for this canvas's lifetime.
        // DrawTextW reads only the supplied WCHAR slice without DT_MODIFYSTRING.
        unsafe {
            SelectObject(self.dc, font.into());
            SetTextColor(self.dc, ink);
            DrawTextW(
                self.dc,
                &mut words,
                &mut r,
                flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
        }
    }

    pub(super) fn fits(&self, at: Placement) -> bool {
        (self.width, self.height, self.dpi) == (at.width, at.height, at.dpi)
    }

    pub(super) fn draw(&mut self, f: &Frame) {
        let px = |x| self.px(x);
        // SAFETY: only the selected private bitmap is painted. Stock objects
        // are borrowed, live throughout the process and must not be deleted.
        unsafe {
            let brush = GetStockObject(DC_BRUSH);
            SelectObject(self.dc, brush);
            SelectObject(self.dc, GetStockObject(NULL_PEN));
            SetDCBrushColor(self.dc, BG);
            FillRect(
                self.dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: self.width,
                    bottom: self.height,
                },
                HBRUSH(brush.0),
            );
            SetDCBrushColor(self.dc, RULE);
            FillRect(
                self.dc,
                &RECT {
                    left: px(118),
                    top: px(11),
                    right: px(119),
                    bottom: px(73),
                },
                HBRUSH(brush.0),
            );
            SetDCBrushColor(self.dc, REC);
            let _ = Ellipse(self.dc, px(12), px(12), px(19), px(19));
        }
        self.write((24, 52), 15, *self.caption, TEXT, DT_LEFT, "REC");
        self.write(
            (51, 108),
            15,
            *self.data,
            LABEL,
            DT_RIGHT,
            &clock(f.elapsed_ms),
        );
        let (fps, number) = fps_text(f);
        if number {
            self.write((10, 81), 41, *self.main, TEXT, DT_LEFT, &fps);
            self.write((83, 111), 44, *self.caption, LABEL, DT_LEFT, "FPS");
        } else {
            self.write((12, 110), 41, *self.data, AMBER, DT_LEFT, &fps);
        }
        let p99 = f
            .p99_ms
            .filter(|v| f.etw && v.is_finite() && *v > 0.)
            .map(|v| {
                if v >= 1000. {
                    format!("{:.2} s", v / 1000.)
                } else {
                    format!("{v:.1} ms")
                }
            })
            .unwrap_or_else(|| "—".to_owned());
        self.write((12, 40), 68, *self.caption, LABEL, DT_LEFT, "P99");
        self.write((39, 108), 68, *self.data, TEXT, DT_RIGHT, &p99);
        for (y, label) in [(17, "CPU"), (42, "GPU"), (67, "VRAM")] {
            self.write((130, 173), y, *self.caption, LABEL, DT_LEFT, label);
        }
        self.write(
            (173, 255),
            17,
            *self.data,
            TEXT,
            DT_RIGHT,
            &percent(f.cpu_pct),
        );
        let gpu = percent(f.gpu_pct);
        if let Some(c) = f.gpu_temp_c {
            self.write((166, 202), 42, *self.data, TEXT, DT_RIGHT, &gpu);
            self.write(
                (203, 255),
                42,
                *self.data,
                TEXT,
                DT_RIGHT,
                &format!("{c}°C"),
            );
        } else {
            self.write((173, 255), 42, *self.data, TEXT, DT_RIGHT, &gpu);
        }
        let vram = f
            .vram_mib
            .map(|v| format!("{v} MiB"))
            .unwrap_or_else(|| "—".to_owned());
        self.write((166, 255), 67, *self.data, TEXT, DT_RIGHT, &vram);
        if self.height == self.px(GRAPH_HEIGHT)
            && let Some(history) = &f.waveform
        {
            self.draw_graphs(history);
        }
    }

    fn draw_graphs(&mut self, history: &Waveform) {
        let x = self.px(60);
        let width = self.px(256) - x;
        let height = self.px(23);
        // SAFETY: the bitmap is selected into this canvas's private DC.
        // The stock brush is borrowed only for this synchronous fill.
        unsafe {
            SetDCBrushColor(self.dc, RULE);
            let line = RECT {
                left: self.px(12),
                right: self.px(256),
                top: self.px(83),
                bottom: self.px(84),
            };
            FillRect(self.dc, &line, HBRUSH(GetStockObject(DC_BRUSH).0));
        }
        for (i, metric) in Metric::ALL.into_iter().enumerate() {
            let top = 90 + 27 * i as i32;
            let ceiling = metric.ceiling(history);
            let color = metric.color();
            self.write(
                (12, 59),
                top + 5,
                *self.caption,
                color,
                DT_LEFT,
                metric.label(),
            );
            let limit = match metric {
                Metric::Fps => format!("0–{ceiling:.0}"),
                Metric::P99 if ceiling >= 1000. => format!("0–{:.1}s", ceiling / 1000.),
                Metric::P99 => format!("0–{ceiling:.0}ms"),
                Metric::Cpu | Metric::Gpu => "0–100%".to_string(),
            };
            self.write((12, 59), top + 18, *self.scale_font, LABEL, DT_LEFT, &limit);
            let y = self.px(top);
            self.graph.render(
                history,
                metric,
                ceiling,
                width as usize,
                height as usize,
                self.dpi,
            );
            self.graph.blit(self.dc, x, y, width, height);
        }
        self.write(
            (60, 110),
            206,
            *self.scale_font,
            LABEL,
            DT_LEFT,
            &format!("-{}s", history.seconds),
        );
        self.write(
            (132, 184),
            206,
            *self.scale_font,
            LABEL,
            DT_CENTER,
            &format!("-{}s", f32::from(history.seconds) * 0.5),
        );
        self.write((204, 256), 206, *self.scale_font, LABEL, DT_RIGHT, "NOW");
    }

    pub(super) fn publish(&self, hwnd: HWND, at: Placement) -> bool {
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let source = POINT::default();
        // Constant alpha keeps the GDI text intact without relying on the
        // undefined high byte of pixels drawn by GDI in a 32-bit bitmap.
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 235,
            AlphaFormat: 0,
        };
        // SAFETY: hwnd, dc, selected bitmap and stack arguments are all
        // valid on this thread during the synchronous update.
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&at.origin),
                Some(&size),
                Some(self.dc),
                Some(&source),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
        .is_ok()
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: deleting the memory DC deselects the bitmap and fonts
        // before their Owned handles are dropped.
        unsafe {
            let _ = DeleteDC(self.dc);
        }
    }
}
