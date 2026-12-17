//! Interactive QA only. After READY open an isolated Edge about:blank,
//! empty Notepad, Explorer in the named test folder and Calculator. Keep
//! them unchanged until the report. No application is started or closed.
//! For tabbed Notepad --existing-test-note also permits exactly the named
//! pc-diag-preview-qa.txt test tab, including on a reused HWND.
use super::native;
use diag_model::CaptureWindowCandidate as Candidate;
use diag_platform::window_preview::{
    PreviewUpdate, WindowPreviewWorker, enumerate_alt_tab_windows,
};
use std::{
    collections::{BTreeMap, HashSet},
    io::Write,
    sync::OnceLock,
    time::{Duration, Instant},
};

static ALLOWED: OnceLock<Vec<Candidate>> = OnceLock::new();

fn approved(w: &Candidate) -> bool {
    ALLOWED.get().is_some_and(|list| {
        list.iter().any(|old| {
            old.hwnd_raw == w.hwnd_raw
                && old.pid == w.pid
                && old.host_pid == w.host_pid
                && old.process_name == w.process_name
                && old.title == w.title
        })
    })
}

#[derive(Default)]
struct Counts {
    new: usize,
    selected: usize,
    iconic: usize,
    uwp: usize,
    icons: usize,
    frames: usize,
    fallback: usize,
    min_fallback: usize,
}

fn app(w: &Candidate) -> Option<&'static str> {
    match w.process_name.to_ascii_lowercase().as_str() {
        "msedge.exe" => Some("Edge"),
        "notepad.exe" => Some("Notepad"),
        "explorer.exe" => Some("Explorer"),
        "calculatorapp.exe" | "calculator.exe" | "calc.exe" => Some("Calculator"),
        _ => None,
    }
}

fn dedicated(app: &str, title: &str, folder: &str) -> bool {
    let head = title.split(" - ").next().unwrap_or("").trim();
    match app {
        "Edge" => matches!(
            head.to_ascii_lowercase().as_str(),
            "about:blank" | "blank page" | "空白頁" | "空白页"
        ),
        "Notepad" => {
            head.eq_ignore_ascii_case(&format!("{folder}.txt"))
                || matches!(
                    head.to_ascii_lowercase().as_str(),
                    "untitled" | "未命名" | "無標題" | "无标题"
                )
        }
        "Explorer" => head
            .rsplit(['\\', '/'])
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(folder)),
        "Calculator" => true,
        _ => false,
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "pc-diag-preview-qa".into());
    if folder.trim().is_empty() || folder.contains(['\\', '/']) {
        return Err("Expected a QA folder basename".into());
    }
    // An existing cloaked UWP shell HWND can acquire a *new* app after
    // activation. Compare visible identities, including the actual child.
    let baseline: HashSet<_> = enumerate_alt_tab_windows()
        .into_iter()
        .map(|w| (w.hwnd_raw, w.pid))
        .collect();
    println!("READY 15 seconds");
    std::io::stdout().flush()?;
    std::thread::sleep(Duration::from_secs(15));

    let test_note = std::env::args().nth(3).as_deref() == Some("--existing-test-note");
    let mut totals = BTreeMap::<_, Counts>::new();
    let mut allowed = Vec::new();
    for w in enumerate_alt_tab_windows() {
        let qa_note = test_note
            && app(&w) == Some("Notepad")
            && w.title.split(" - ").next() == Some("pc-diag-preview-qa.txt");
        let new = !baseline.contains(&(w.hwnd_raw, w.pid));
        if !new && !qa_note {
            continue;
        }
        if let Some(kind) = app(&w) {
            totals.entry(kind).or_default().new += usize::from(new);
            if dedicated(kind, &w.title, &folder) {
                allowed.push(w);
            }
        }
    }
    if ALLOWED.set(allowed).is_err() {
        return Err("One interactive run per process".into());
    }
    let worker = WindowPreviewWorker::new()?;
    let start = Instant::now();
    let generation = worker.refresh_filtered(approved);
    let mut categories = BTreeMap::new();
    loop {
        match worker
            .updates()
            .recv_deadline(start + Duration::from_secs(15))?
        {
            PreviewUpdate::Candidates {
                generation_id,
                windows,
            } if generation_id == generation => {
                let order = native::same_order(&windows)?;
                println!(
                    "new approved={} same_order={} list_ms={}",
                    windows.len(),
                    order,
                    start.elapsed().as_millis()
                );
                for w in windows {
                    if !approved(&w) {
                        return Err("Unexpected candidate".into());
                    }
                    let kind = app(&w).ok_or("Unexpected app")?;
                    let n = totals.get_mut(kind).ok_or("Unexpected category")?;
                    n.selected += 1;
                    n.iconic += usize::from(w.is_minimized);
                    n.uwp += usize::from(
                        w.is_uwp_core_window && w.host_pid.is_some_and(|host| host != w.pid),
                    );
                    categories.insert(w.hwnd_raw, kind);
                }
            }
            PreviewUpdate::Pixels(p) if p.generation_id == generation => {
                let kind = categories
                    .get(&p.hwnd_raw)
                    .ok_or("Unexpected pixel source")?;
                let n = totals.get_mut(*kind).ok_or("Unexpected category")?;
                n.icons += usize::from(p.icon.is_some());
                n.frames += usize::from(p.thumbnail.is_some());
                n.fallback += usize::from(p.preview_unavailable_reason.is_some());
                n.min_fallback +=
                    usize::from(p.preview_unavailable_reason.as_deref() == Some("Minimized"));
            }
            PreviewUpdate::Finished { generation_id } if generation_id == generation => break,
            _ => {}
        }
    }
    worker.cancel();
    for (kind, n) in totals {
        println!(
            "{kind} new={} picked={} icons={} previews={} minimized={} UWP={} fallback={} minimized_fallback={}",
            n.new, n.selected, n.icons, n.frames, n.iconic, n.uwp, n.fallback, n.min_fallback
        );
        if n.frames + n.fallback != n.selected {
            return Err("Missing final preview status".into());
        }
    }
    println!("finished_ms={}", start.elapsed().as_millis());
    Ok(())
}
