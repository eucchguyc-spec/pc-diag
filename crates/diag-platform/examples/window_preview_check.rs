//! Opt-in desktop smoke test. By default only the two child process windows
//! receive preview requests. --include-apps adds anonymized enumeration
//! counts and an order check for the rest of the desktop, never their pixels.
//! --new-apps instead tests freshly opened, explicitly allowlisted QA windows.
#[cfg(windows)]
#[path = "window_preview_check/native.rs"]
mod native;
#[cfg(windows)]
#[path = "window_preview_check/new_apps.rs"]
mod new_apps;

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use diag_platform::window_preview::{WindowPreviewWorker, enumerate_alt_tab_windows};
    use native::{Resources, fixture};
    use std::time::{Duration, Instant};

    let include_apps = match std::env::args().nth(1).as_deref() {
        Some("--fixtures") => return native::serve(),
        Some("--include-apps") => true,
        Some("--new-apps") => return new_apps::run(),
        None => false,
        Some(_) => {
            return Err(
                "Usage: window_preview_check [--include-apps | --new-apps [qa-folder-name]]".into(),
            );
        }
    };
    let mut child = native::Fixtures::start()?;
    let start = Instant::now();
    loop {
        let windows = enumerate_alt_tab_windows();
        let count = windows.iter().filter(|w| fixture(w)).count();
        if count == 2 && windows.iter().any(|w| fixture(w) && w.is_minimized) {
            if include_apps {
                native::report_desktop(&windows)?;
            }
            break;
        }
        if child.0.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(8) {
            return Err("Expected one normal and one minimized test window".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Warm up USER/GDI, shell and allocator caches before taking a baseline.
    for _ in 0..3 {
        cycle(WindowPreviewWorker::new()?)?;
    }
    std::thread::sleep(Duration::from_millis(250));
    let before = Resources::read()?;
    let mut samples = Vec::with_capacity(20);
    for _ in 0..20 {
        samples.push(cycle(WindowPreviewWorker::new()?)?);
    }
    std::thread::sleep(Duration::from_millis(250));
    let after = Resources::read()?;
    println!(
        "20 cycles, each refresh/cancel/reopen/drop, 40 icons, 20 previews, 20 minimized, 20 native order checks"
    );
    for (col, name) in ["refresh call", "candidate list", "first pixels", "finished"]
        .into_iter()
        .enumerate()
    {
        let mut us: Vec<_> = samples.iter().map(|s| s[col]).collect();
        us.sort_unstable();
        println!("{name} (µs) median={} max={}", us[9], us[19]);
    }
    println!("before {before:?}\nafter  {after:?}");
    println!(
        "working set delta={} KiB, private delta={} KiB",
        after.working_kib as i64 - before.working_kib as i64,
        after.private_kib as i64 - before.private_kib as i64
    );
    if after.gdi > before.gdi || after.user > before.user || after.handles > before.handles + 2 {
        return Err("Check resource growth after 20 preview cycles".into());
    }
    Ok(())
}

#[cfg(windows)]
fn cycle(
    worker: diag_platform::window_preview::WindowPreviewWorker,
) -> Result<[u128; 4], Box<dyn std::error::Error>> {
    use diag_platform::window_preview::PreviewUpdate;
    use std::time::{Duration, Instant};

    let first = worker.refresh_filtered(native::fixture);
    worker.cancel();
    let start = Instant::now();
    let generation = worker.refresh_filtered(native::fixture);
    assert_ne!(generation, first);
    let request_us = start.elapsed().as_micros();
    let mut list_us = None;
    let mut first_pixels = None;
    let mut normal = None;
    let mut minimized = None;
    let mut icons = std::collections::HashSet::new();
    let mut valid_frame = false;
    let mut valid_minimized = false;
    loop {
        let update = worker
            .updates()
            .recv_deadline(start + Duration::from_secs(12))?;
        let elapsed = start.elapsed().as_micros();
        match update {
            PreviewUpdate::Candidates {
                generation_id,
                windows,
            } if generation_id == generation => {
                list_us = Some(elapsed);
                assert_eq!(windows.len(), 2);
                assert!(windows.iter().all(native::fixture));
                assert!(native::same_order(&windows)?);
                for w in windows {
                    if w.is_minimized {
                        minimized = Some(w.hwnd_raw);
                    } else {
                        normal = Some(w.hwnd_raw);
                    }
                }
                assert!(normal.is_some() && minimized.is_some() && normal != minimized);
            }
            PreviewUpdate::Pixels(p) if p.generation_id == generation => {
                let handle = Some(p.hwnd_raw);
                assert!(
                    handle == normal || handle == minimized,
                    "Unknown preview handle"
                );
                if let Some(icon) = p.icon {
                    assert!(icon.width > 0 && icon.height > 0);
                    assert_eq!(
                        icon.rgba.len(),
                        icon.width as usize * icon.height as usize * 4
                    );
                    assert!(icon.rgba.as_chunks::<4>().0.iter().any(|v| v[3] != 0));
                    icons.insert(p.hwnd_raw);
                    first_pixels.get_or_insert(elapsed);
                }
                if let Some(frame) = p.thumbnail {
                    assert_eq!(handle, normal);
                    assert!((1..=320).contains(&frame.width) && (1..=180).contains(&frame.height));
                    assert_eq!(
                        frame.rgba.len(),
                        frame.width as usize * frame.height as usize * 4
                    );
                    assert!(!diag_platform::window_preview::is_frame_blank(
                        &frame.rgba,
                        frame.width,
                        frame.height
                    ));
                    valid_frame = true;
                    first_pixels.get_or_insert(elapsed);
                }
                if let Some(reason) = p.preview_unavailable_reason {
                    assert_eq!(
                        handle, minimized,
                        "Unexpected normal preview failure: {reason}"
                    );
                    assert_eq!(reason, "Minimized");
                    valid_minimized = true;
                }
            }
            PreviewUpdate::Finished { generation_id } if generation_id == generation => break,
            _ => {} // A cancelled generation must never update the active view.
        }
    }
    let finished = start.elapsed().as_micros();
    worker.cancel();
    assert_eq!(icons.len(), 2);
    assert!(valid_frame && valid_minimized);
    Ok([
        request_us,
        list_us.unwrap(),
        first_pixels.unwrap(),
        finished,
    ])
}

#[cfg(not(windows))]
fn main() {}
