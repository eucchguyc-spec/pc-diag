use super::*;
use crate::hud::{Corner, native};
use diag_model::{SessionReport, SessionSample};

fn example_frame() -> Frame {
    let mut report = SessionReport {
        etw_present_active: true,
        ..Default::default()
    };
    report.config.interval_ms = 100;
    for i in 0..=100 {
        let t = i as f64;
        let bump = |at: f64, width: f64| (-(t - at).powi(2) / width).exp();
        let dip = bump(33., 5.) + 0.65 * bump(72., 1.7);
        let jitter = (t * 1.51).sin() * 0.6 + (t * 0.71).cos() * 0.4;
        report.samples.push(SessionSample {
            offset_ms: 25_000 + i * 100,
            target_pid: Some(8),
            frame_pid: Some(8),
            fps_avg: Some(136. + (t * 0.21).sin() * 5. + jitter * 5. - dip * 61.),
            frame_time_p99_ms: Some(
                8. + (t * 0.45).cos() + jitter * 1.7 + dip * 18. + bump(53., 0.9) * 8.,
            ),
            cpu_available: true,
            cpu_total_pct: (33. + (t * 0.37).sin() * 8. + jitter * 11. + bump(36., 29.) * 27.)
                as f32,
            gpu_3d_pct: Some((84. + (t * 0.19).cos() * 7. + jitter * 5. - dip * 30.) as f32),
            ..Default::default()
        });
    }
    let s = report.samples.last().unwrap();
    Frame {
        pid: 8,
        elapsed_ms: s.offset_ms,
        etw: true,
        fps: s.fps_avg,
        p99_ms: s.frame_time_p99_ms,
        cpu_pct: Some(s.cpu_total_pct),
        gpu_pct: s.gpu_3d_pct,
        gpu_temp_c: Some(63),
        vram_mib: Some(4126),
        waveform: Waveform::from_report(&report, 10),
    }
}

#[test]
fn actual_canvas_renders_all_four_traces_and_falls_back_to_numbers() {
    let f = example_frame();
    for dpi in [96, 144, 192] {
        let rect = RECT {
            left: 0,
            top: 0,
            right: 900,
            bottom: 650,
        };
        let expanded = native::placement(rect, Corner::TopLeft, dpi, true).unwrap();
        let compact = native::placement(rect, Corner::TopLeft, dpi, false).unwrap();
        let mut c = Canvas::new(expanded).unwrap();
        c.draw(&f);
        assert!(!c.fits(compact));
        for i in 0..4 {
            let start = c.px(90 + 27 * i);
            let x = c.px(170);
            let ink = (start..start + c.px(23)).any(|y| {
                // SAFETY: reading only our offscreen test bitmap.
                let pixel = unsafe { GetPixel(c.dc, x, y) };
                pixel.0.to_le_bytes()[..3].iter().any(|&v| v > 100)
            });
            assert!(ink, "lane {i}, dpi {dpi}");
        }
        let mut small = Canvas::new(compact).unwrap();
        small.draw(&f);
        assert!(small.graph.pixels.is_empty());

        if dpi == 192
            && let Some(path) = std::env::var_os("PC_DIAG_WAVE_PREVIEW")
        {
            use std::io::Write;
            let mut out = std::fs::File::create_new(path).unwrap();
            let mut bmp = vec![0_u8; 54];
            bmp[..2].copy_from_slice(b"BM");
            for (i, n) in [
                (2, 54 + c.width * c.height * 4),
                (10, 54),
                (14, 40),
                (18, c.width),
                (22, -c.height),
                (26, 1 + 32 * 65536),
            ] {
                bmp[i..i + 4].copy_from_slice(&n.to_le_bytes());
            }
            for y in 0..c.height {
                for x in 0..c.width {
                    // SAFETY: the synthetic fixture lives entirely in our own DC.
                    let [r, g, b, _] = unsafe { GetPixel(c.dc, x, y) }.0.to_le_bytes();
                    bmp.extend_from_slice(&[b, g, r, 255]);
                }
            }
            out.write_all(&bmp).unwrap();
        }
    }
}
