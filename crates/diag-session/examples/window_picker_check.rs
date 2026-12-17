//! Local smoke check. No titles, PIDs or executable names are logged.
//! Run with --countdown for the optional foreground probe.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use diag_session::{PickerUpdate, enumerate_visible_windows, start_delayed_foreground_capture};
    use std::{
        cmp::Reverse,
        collections::HashSet,
        time::{Duration, Instant},
    };
    let start = Instant::now();
    let windows = enumerate_visible_windows();
    let mut seen = HashSet::new();
    for w in &windows {
        assert_ne!(w.pid, std::process::id());
        assert!(w.hwnd != 0 && w.pid != 0 && seen.insert(w.pid));
        assert!(w.width >= 120 && w.height >= 80 && !w.window_title.trim().is_empty());
        assert!(
            !w.exe_name.is_empty() && !w.exe_name.eq_ignore_ascii_case("ApplicationFrameHost.exe")
        );
    }
    assert!(windows.is_sorted_by_key(|w| (
        !w.is_fullscreen_like,
        Reverse(u64::from(w.width) * u64::from(w.height)),
        w.window_title.to_lowercase(),
    )));
    println!(
        "Visible={} FS={} Unique={} EnumerationMs={}",
        windows.len(),
        windows.iter().filter(|w| w.is_fullscreen_like).count(),
        seen.len(),
        start.elapsed().as_millis()
    );
    if std::env::args_os().any(|s| s == "--countdown") {
        let start = Instant::now();
        let session = start_delayed_foreground_capture(3)?;
        let mut counts = Vec::new();
        loop {
            match session.updates.recv_timeout(Duration::from_secs(5))? {
                PickerUpdate::Countdown(n) => counts.push(n),
                PickerUpdate::Picked(w) => {
                    assert!(w.pid != 0 && w.pid != std::process::id() && w.hwnd != 0);
                    assert_eq!(counts, [3, 2, 1, 0]);
                    println!(
                        "Countdown={counts:?} Picked=true Listed={} ElapsedMs={}",
                        seen.contains(&w.pid),
                        start.elapsed().as_millis()
                    );
                    break;
                }
                PickerUpdate::Unavailable => {
                    assert_eq!(counts, [3, 2, 1, 0]);
                    println!("Countdown={counts:?} No eligible foreground window");
                    break;
                }
                PickerUpdate::Cancelled => {
                    println!("Cancelled");
                    break;
                }
                _ => unreachable!(),
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
