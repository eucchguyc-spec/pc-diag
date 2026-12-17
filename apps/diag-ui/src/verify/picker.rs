//! Entirely synthetic, including the pixels. Never request native previews in QA.
use crate::state::{PickerPreview, State};
use diag_model::{CaptureWindowCandidate, RgbaThumbnail, WindowTargetInfo, WindowThumbnailPayload};
use eframe::egui;

pub(super) fn fixture(ctx: &egui::Context, state: &mut State, index: usize) {
    let l = state.lang;
    let apps = [
        ("Summit Drive", "Summit.exe", 14820, (2560, 1440)),
        (
            l.t("下載 · 檔案總管", "Downloads · Explorer"),
            "explorer.exe",
            4220,
            (1440, 900),
        ),
        (
            "Night Signals · Audio Lab",
            "AudioLab.exe",
            8032,
            (1280, 720),
        ),
        ("Neon Circuit", "Circuit.exe", 9264, (1920, 1080)),
        ("render.rs · Studio", "Studio.exe", 5304, (1920, 1080)),
        (
            l.t("待辦事項 · 記事本", "To-do · Notepad"),
            "Notepad.exe",
            9632,
            (960, 720),
        ),
        (
            l.t("效能 · 系統監視器", "Performance · Monitor"),
            "Monitor.exe",
            6044,
            (1600, 900),
        ),
        ("Movie Room", "Cinema.exe", 13848, (1920, 1080)),
    ];
    state.windows = apps
        .into_iter()
        .enumerate()
        .map(|(i, (title, exe, pid, size))| CaptureWindowCandidate {
            z_order: i,
            title: title.into(),
            process_name: exe.into(),
            pid,
            window_size: size,
            hwnd_raw: i + 1,
            host_pid: (i == 2).then_some(7020),
            is_uwp_core_window: i == 2,
            is_minimized: i == 5,
            is_foreground: i == 0,
            is_topmost: false,
        })
        .collect();
    let payloads = state
        .windows
        .iter()
        .map(|w| {
            let i = w.z_order;
            let why = match i {
                5 => Some("Minimized"),
                7 => Some("BlankFrame"),
                _ => None,
            };
            WindowThumbnailPayload {
                generation_id: 1,
                hwnd_raw: w.hwnd_raw,
                thumbnail: why.is_none().then(|| {
                    let width = if i == 1 { 288 } else { 320 };
                    image(width, 180, |x, y| (scene(i, x, y) << 8) | 255)
                }),
                icon: Some(image(48, 48, |x, y| icon(i, x - 24, y - 24))),
                preview_unavailable_reason: why.map(str::to_owned),
            }
        })
        .collect();
    state.select_candidate(&state.windows[if index == 0 { 3 } else { 0 }].clone());
    state
        .gallery
        .preview_fixture(ctx, &state.windows, payloads, index == 0);
    state.picker = (index == 2).then(|| {
        let w = &state.windows[3];
        PickerPreview::Click(Some(WindowTargetInfo {
            hwnd: w.hwnd_raw as u64,
            pid: w.pid,
            exe_name: w.process_name.clone(),
            window_title: w.title.clone(),
            width: w.window_size.0,
            height: w.window_size.1,
            is_fullscreen_like: true,
            is_foreground: false,
        }))
    });
}

/// Exercise the real renderer and its texture frees without touching other
/// applications. Three warm-up runs precede the measured twenty cycles.
pub(super) fn cycle(ctx: &egui::Context, state: &mut State, frame: u32) -> bool {
    // Keep the final closed frame observable before the native window exits.
    if frame >= 23 * 6 {
        return frame >= 23 * 6 + 3;
    }
    let run = frame / 6 + 1;
    match frame % 6 {
        0 => {
            state.page = crate::state::Page::Session;
            fixture(ctx, state, 0);
        }
        3 => {
            state.gallery.dismiss();
            state.select_auto();
            state.windows.clear();
        }
        2 | 5 => {
            let manager = ctx.tex_manager();
            let textures = manager.read();
            let count = textures
                .allocated()
                .filter(|(_, m)| m.name.starts_with("preview-") || m.name.starts_with("app-"))
                .count();
            if frame % 6 == 2 {
                assert_eq!(count, 14);
            } else {
                assert_eq!(count, 0);
                println!("picker cycle {run} textures after close={count}");
            }
        }
        _ => {}
    }
    false
}

fn image(width: u32, height: u32, pixel: impl Fn(i32, i32) -> u32) -> RgbaThumbnail {
    let rgba = (0..width * height)
        .flat_map(|n| pixel((n % width) as i32, (n / width) as i32).to_be_bytes())
        .collect();
    RgbaThumbnail {
        width,
        height,
        rgba,
    }
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0., 1.)) as u8;
    let [_, r, g, b1] = a.to_be_bytes();
    let [_, u, v, w] = b.to_be_bytes();
    u32::from_be_bytes([0, channel(r, u), channel(g, v), channel(b1, w)])
}

fn icon(i: usize, x: i32, y: i32) -> u32 {
    let (u, v) = (x.abs(), y.abs());
    if (u - 13).max(0).pow(2) + (v - 13).max(0).pow(2) > 100 {
        return 0;
    }
    let tint = [
        0xff6d38, 0xe39b24, 0x0acbb0, 0x8959ff, 0x2589ff, 0x1da98e, 0x32abc6, 0xef4876,
    ][i];
    let mark = match i {
        0 => u < 16 && (y - u + 6).abs() < 3,
        1 => u < 14 && ((-5..10).contains(&y) || (x < 0 && (-9..-5).contains(&y))),
        2 => u < 15 && (u + 2) % 6 < 4 && v < 15 - u / 2,
        3 => ((x + y / 2).abs() - 7).abs() < 3 && v < 13,
        4 => v < 11 && (u + v - 13).abs() < 3,
        5 => u < 11 && v <= 10 && (y + 10) % 8 < 4,
        6 => u < 15 && (y - (x as f32 * 0.25).sin().mul_add(8., 0.) as i32).abs() < 3,
        _ => x >= -8 && v * 2 < 14 - x,
    };
    let color = if mark {
        0xffffff
    } else {
        mix(tint, 0x162141, (x + y + 45) as f32 / 180.)
    };
    (color << 8) | 255
}

// Two tracks share the same perspective. Daylight uses overlapping sawtooth
// ridges, while the evening skyline is built from illuminated towers.
fn track(night: bool, x: i32, y: i32) -> u32 {
    let d = y - 113;
    if d >= 0 {
        let u = (x - 160).abs();
        if u > 2 * d + 5 {
            return if night { 0x1d113c } else { 0x633d54 };
        }
        if (u - d * 2).abs() < 3 {
            return if night { 0xf159fa } else { 0xffc674 };
        }
        if u <= d / 18 && (d * d / 85) % 4 < 2 {
            return 0xffefbe;
        }
        return if night { 0x171836 } else { 0x313146 };
    }
    let sky = if night {
        mix(0x110936, 0xf051ba, y as f32 / 115.)
    } else {
        mix(0x557cca, 0xffb578, y as f32 / 82.)
    };
    if night {
        let depth = (x / 13 * 37 + 5) % 59;
        if x.abs_diff(160) > 34 && d > -depth - 8 {
            return if x % 13 < 10 && x % 4 < 2 && y % 7 < 3 && (x + y) % 5 < 2 {
                0x5186fc
            } else {
                0x221749
            };
        }
        if (x - 160).pow(2) + (y - 78).pow(2) < 750 && y % 7 < 5 {
            return 0xff8a9c;
        }
    } else {
        let valley = (x - 160).abs();
        for (width, offset, color) in [
            (67, 118, 0x393460),
            (92, 103, 0x665282),
            (123, 84, 0xbc7e8a),
        ] {
            if y > offset - valley / 4 + ((x + offset) % width - width / 2).abs() / 2 {
                return color;
            }
        }
        if (x - 192).pow(2) + (y - 55).pow(2) < 430 {
            return 0xfff5c6;
        }
    }
    sky
}

fn scene(i: usize, x: i32, y: i32) -> u32 {
    if matches!(i, 0 | 3) {
        return track(i == 3, x, y);
    }
    if y < 17 {
        return if y > 6 && y < 11 && (12..90).contains(&x) {
            0x56667f
        } else {
            0x2a3247
        };
    }
    if x < 63 {
        if (37..50).contains(&y) {
            return 0x385283;
        }
        return if x > 9 && x < 49 && y % 16 < 3 {
            0x70819d
        } else {
            0x212a3d
        };
    }
    let (u, v) = (x - 65, y - 17);
    match i {
        1 => {
            let (a, b) = (u % 55, v % 54);
            if (12..43).contains(&a) && ((14..34).contains(&b) || (a < 26 && (10..14).contains(&b)))
            {
                return if b < 17 { 0xd88b35 } else { 0xffcb64 };
            }
            if (10..45).contains(&a) && (40..43).contains(&b) {
                return 0xadbbd3;
            }
        }
        2 => {
            if (31..112).contains(&v) && u % 4 < 2 {
                let amp = (u * 29 % 41) as f32 * (u as f32 / 24.).sin().abs();
                if (v - 70).abs() <= amp as i32 {
                    return mix(0x00f5c8, 0x8967ff, u as f32 / 235.);
                }
            }
            if (v - 136).abs() < 2 && (14..234).contains(&u) {
                return if u < 95 { 0x23d7bb } else { 0x43516b };
            }
        }
        4 => {
            let row = v / 10;
            let col = u - 12 - (row % 5) * 9;
            if v % 10 < 4 && col > 0 && col < 170 - row * 7 % 85 && col % 27 < 23 {
                return [0xda9df6, 0x6fc1fc, 0x7bd7cf, 0xf6b77e][((col / 27 + row) % 4) as usize];
            }
        }
        _ => {
            let f = u as f32;
            let line = (87. + 22. * (f / 26.).sin() + 9. * (f / 5.).cos()) as i32;
            if (v - line).abs() < 2 {
                return 0x56d8f2;
            }
            if v > line {
                return mix(0x206894, 0x161f30, (v - line) as f32 / 85.);
            }
            if v % 20 == 0 || u % 25 == 0 {
                return 0x29384d;
            }
        }
    }
    0x161f30
}
