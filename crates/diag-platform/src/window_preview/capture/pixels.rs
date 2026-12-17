//! Checked pixel conversions. Keep the source DIB local and only allocate
//! the small RGBA buffer that goes to the renderer.
use diag_model::RgbaThumbnail;

pub(super) const ICON_SIZE: u32 = 48;
const MAX_WIDTH: u32 = 320;
const MAX_HEIGHT: u32 = 180;

pub(super) fn dib_len(width: u32, height: u32) -> Option<usize> {
    // Cap the temporary allocation at 64 MiB per capture thread. Check
    // dimensions before narrowing for BITMAPINFOHEADER or doing any math.
    if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
        return None;
    }
    let pixels = width * height;
    (pixels <= 4096 * 4096).then_some(pixels as usize * 4)
}

/// Sample cell centers, including very small or narrow frames. Fully
/// transparent RGB garbage and a handful of noisy black-frame pixels are
/// common on surfaces that do not support PrintWindow.
pub fn is_frame_blank(rgba: &[u8], width: u32, height: u32) -> bool {
    if dib_len(width, height) != Some(rgba.len()) {
        return true;
    }
    let (cols, rows) = (width.min(16), height.min(9));
    let mut lit = 0;
    for j in 0..rows {
        let y = (2 * j + 1) * height / (2 * rows);
        for i in 0..cols {
            let x = (2 * i + 1) * width / (2 * cols);
            let p = ((y * width + x) * 4) as usize;
            let r = u32::from(rgba[p]);
            let g = u32::from(rgba[p + 1]);
            let b = u32::from(rgba[p + 2]);
            let alpha = u32::from(rgba[p + 3]);
            let brightness = (54 * r + 183 * g + 19 * b) * alpha;
            if brightness > 8 * 256 * 255 {
                lit += 1;
                if lit * 100 > cols * rows * 2 {
                    return false;
                }
            }
        }
    }
    true
}

fn dimensions(w: u32, h: u32) -> (u32, u32) {
    if w <= MAX_WIDTH && h <= MAX_HEIGHT {
        (w, h)
    } else if w * MAX_HEIGHT >= h * MAX_WIDTH {
        (MAX_WIDTH, ((h * MAX_WIDTH + w / 2) / w).max(1))
    } else {
        (((w * MAX_HEIGHT + h / 2) / h).max(1), MAX_HEIGHT)
    }
}

// Bilinear, pixel-center sampling with 8 fractional bits. Dimensions have
// already been bounded by dib_len and dimensions.
fn sample(i: u32, from: u32, to: u32) -> (usize, usize, u32) {
    let position = ((2 * i + 1) * from * 128 / to).saturating_sub(128);
    let lo = position >> 8;
    (lo as usize, (lo + 1).min(from - 1) as usize, position & 255)
}

pub(super) fn scale_bgrx(src: &[u8], w: u32, h: u32) -> Option<RgbaThumbnail> {
    if src.len() != dib_len(w, h)? {
        return None;
    }
    let (width, height) = dimensions(w, h);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    let stride = 4 * w as usize;
    for y in 0..height {
        let (top, bottom, fy) = sample(y, h, height);
        for x in 0..width {
            let (left, right, fx) = sample(x, w, width);
            for c in [2, 1, 0] {
                let row = |r: usize| {
                    let idx = r * stride + c;
                    u32::from(src[idx + left * 4]) * (256 - fx)
                        + u32::from(src[idx + right * 4]) * fx
                };
                rgba.push(((row(top) * (256 - fy) + row(bottom) * fy + 32768) >> 16) as u8);
            }
            // PrintWindow draws to BI_RGB. Its reserved fourth byte is
            // often zero even in a correctly rendered, opaque window.
            rgba.push(255);
        }
    }
    Some(RgbaThumbnail {
        width,
        height,
        rgba,
    })
}

/// Reconstruct straight alpha from two source-over composites. DrawIconEx
/// handles legacy AND/XOR masks as well as modern premultiplied icons.
/// The GDI destination's reserved high byte is not a reliable alpha channel.
pub(super) fn icon_rgba(black: &[u8], white: &[u8]) -> Option<RgbaThumbnail> {
    if black.len() != dib_len(ICON_SIZE, ICON_SIZE)? || black.len() != white.len() {
        return None;
    }
    let mut rgba = Vec::with_capacity(black.len());
    let mut visible = false;
    for (dark, light) in black
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white.as_chunks::<4>().0)
    {
        let background = (0..3).map(|i| light[i].saturating_sub(dark[i])).max()?;
        let alpha = 255 - background;
        if alpha == 0 {
            rgba.extend_from_slice(&[0; 4]);
        } else {
            visible = true;
            let a = u32::from(alpha);
            for c in [2, 1, 0] {
                rgba.push(((u32::from(dark[c]) * 255 + a / 2) / a).min(255) as u8);
            }
            rgba.push(alpha);
        }
    }
    visible.then_some(RgbaThumbnail {
        width: ICON_SIZE,
        height: ICON_SIZE,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_and_transparent_frames_are_blank_but_colours_are_not() {
        let count = 16 * 9;
        for px in [[0, 0, 0, 255], [6, 6, 6, 255], [255, 123, 200, 0]] {
            assert!(is_frame_blank(&px.repeat(count), 16, 9));
        }
        let mut scene = [0, 0, 0, 255].repeat(count);
        scene[..4].copy_from_slice(&[255, 255, 255, 255]);
        assert!(is_frame_blank(&scene, 16, 9));
        scene[4..].copy_from_slice(&[32, 80, 194, 255].repeat(count - 1));
        assert!(!is_frame_blank(&scene, 16, 9));
        assert!(!is_frame_blank(&[0, 0, 255, 255], 1, 1));
        assert!(is_frame_blank(&scene, 16, 10));
        assert!(is_frame_blank(&[], 0, 0));
        assert!(is_frame_blank(&[], u32::MAX, u32::MAX));
    }

    #[test]
    fn capture_limits_and_aspect_ratio_are_checked_before_allocating() {
        assert_eq!(dib_len(0, 8), None);
        assert_eq!(dib_len(4096, 4096), Some(64 << 20));
        assert_eq!(dib_len(16384, 16384), None);
        assert_eq!(dimensions(3840, 2160), (320, 180));
        assert_eq!(dimensions(1920, 1200), (288, 180));
        assert_eq!(dimensions(1000, 2000), (90, 180));
        assert_eq!(dimensions(5120, 1440), (320, 90));
        assert_eq!(dimensions(1, 16384), (1, 180));
        assert_eq!(dimensions(16, 9), (16, 9));
        assert!(scale_bgrx(&[1; 3], 1, 1).is_none());
    }

    #[test]
    fn bilinear_converts_bgrx_to_opaque_rgba_even_with_no_alpha() {
        let pixels = [0, 0, 255, 0, 255, 0, 0, 0].repeat(320 * 360);
        let image = scale_bgrx(&pixels, 640, 360).unwrap();
        assert_eq!((image.width, image.height), (320, 180));
        assert_eq!(image.rgba.len(), 320 * 180 * 4);
        assert!(
            image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [128, 0, 128, 255])
        );
        assert_eq!(
            scale_bgrx(&[17, 121, 81, 0], 1, 1).unwrap().rgba,
            [81, 121, 17, 255]
        );
    }

    #[test]
    fn icon_keeps_black_ink_transparency_and_unpremultiplies_edges() {
        let mut dark = vec![0; (ICON_SIZE * ICON_SIZE * 4) as usize];
        let mut light = vec![255; dark.len()];
        assert!(icon_rgba(&dark, &light).is_none());
        light[4..8].copy_from_slice(&[0, 0, 0, 0]);
        dark[8..12].copy_from_slice(&[0, 32, 128, 0]);
        light[8..12].copy_from_slice(&[127, 159, 255, 255]);
        let out = icon_rgba(&dark, &light).unwrap();
        assert_eq!(
            &out.rgba[..12],
            &[0, 0, 0, 0, 0, 0, 0, 255, 255, 64, 0, 128]
        );
    }
}
