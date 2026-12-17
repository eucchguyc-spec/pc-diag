//! On-demand Alt+Tab picker. Only data and opaque numeric HWND identities
//! cross the thread boundary. Native resources never leave the capturing thread.
mod capture;
mod enumerate;

pub use capture::is_frame_blank;
use crossbeam_channel::{Receiver, SendTimeoutError, Sender, bounded};
use diag_model::{CaptureWindowCandidate as Candidate, RgbaThumbnail, WindowThumbnailPayload};
pub use enumerate::enumerate_alt_tab_windows;
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

#[derive(Debug)]
pub enum PreviewUpdate {
    Candidates {
        generation_id: u64,
        windows: Vec<Candidate>,
    },
    /// Icon-only messages can precede the final thumbnail or failure reason.
    Pixels(WindowThumbnailPayload),
    Finished {
        generation_id: u64,
    },
}

/// Single-frame boundary for a future, explicitly requested capture backend.
/// No fallback to desktop capture when a surface is protected or blank.
pub trait WindowCaptureBackend: Send + Sync {
    fn frame(&self, window: &Candidate) -> Result<RgbaThumbnail, &'static str>;
}

struct Native;
impl WindowCaptureBackend for Native {
    fn frame(&self, window: &Candidate) -> Result<RgbaThumbnail, &'static str> {
        capture::thumbnail(window)
    }
}

#[derive(Clone, Copy)]
enum Filter {
    Windows(fn(&Candidate) -> bool),
    Icon(usize, u32),
}
struct Request {
    generation: u64,
    filter: Filter,
}
struct Job {
    generation: u64,
    icon_only: bool,
    window: Candidate,
    remaining: Arc<AtomicUsize>,
}

#[derive(Default)]
struct Control {
    generation: AtomicU64,
    pending: Mutex<Option<Request>>,
}

impl Control {
    fn current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::Acquire) == generation
    }

    // Sleep under backpressure. Closing a busy picker can always invalidate
    // queued work without the UI waiting for a slow native window.
    fn send<T>(&self, generation: u64, tx: &Sender<T>, mut item: T) -> bool {
        while self.current(generation) {
            match tx.send_timeout(item, Duration::from_millis(25)) {
                Ok(()) => return true,
                Err(SendTimeoutError::Disconnected(_)) => return false,
                Err(SendTimeoutError::Timeout(v)) => item = v,
            }
        }
        false
    }
}

fn dispatch(control: &Control, request: Request, tx: &Sender<PreviewUpdate>, jobs: &Sender<Job>) {
    let generation_id = request.generation;
    if !control.current(generation_id) {
        return;
    }
    let mut windows = enumerate_alt_tab_windows();
    windows.retain(|w| match request.filter {
        Filter::Windows(predicate) => predicate(w),
        Filter::Icon(hwnd, pid) => w.hwnd_raw == hwnd && w.pid == pid,
    });
    if !control.send(
        generation_id,
        tx,
        PreviewUpdate::Candidates {
            generation_id,
            windows: windows.clone(),
        },
    ) {
        return;
    }
    if windows.is_empty() {
        control.send(generation_id, tx, PreviewUpdate::Finished { generation_id });
        return;
    }
    let remaining = Arc::new(AtomicUsize::new(windows.len()));
    for window in windows {
        if !control.send(
            generation_id,
            jobs,
            Job {
                generation: generation_id,
                icon_only: matches!(request.filter, Filter::Icon(..)),
                window,
                remaining: remaining.clone(),
            },
        ) {
            break;
        }
    }
}

fn process(
    control: &Control,
    task: Job,
    tx: &Sender<PreviewUpdate>,
    backend: &dyn WindowCaptureBackend,
) {
    let generation_id = task.generation;
    let window = &task.window;
    let hwnd_raw = window.hwnd_raw;
    let packet = |thumbnail, icon, preview_unavailable_reason| {
        PreviewUpdate::Pixels(WindowThumbnailPayload {
            generation_id,
            hwnd_raw,
            thumbnail,
            icon,
            preview_unavailable_reason,
        })
    };
    if !control.current(generation_id) {
        return;
    }
    let valid = enumerate::still_matches(window);
    let icon = if valid { capture::icon(window) } else { None };
    if !control.current(generation_id) {
        return;
    }
    let result = if !valid || !enumerate::still_matches(window) {
        packet(None, None, Some("WindowClosed".into()))
    } else if task.icon_only {
        packet(None, icon, None)
    } else if window.is_minimized {
        packet(None, icon, Some("Minimized".into()))
    } else {
        if icon.is_some() && !control.send(generation_id, tx, packet(None, icon, None)) {
            return;
        }
        if !control.current(generation_id) {
            return;
        }
        let frame = backend.frame(window);
        if !control.current(generation_id) {
            return;
        }
        if !enumerate::still_matches(window) {
            packet(None, None, Some("WindowClosed".into()))
        } else {
            match frame {
                Ok(image) => packet(Some(image), None, None),
                Err(why) => packet(None, None, Some(why.into())),
            }
        }
    };
    if control.send(generation_id, tx, result) && task.remaining.fetch_sub(1, Ordering::AcqRel) == 1
    {
        control.send(generation_id, tx, PreviewUpdate::Finished { generation_id });
    }
}

/// Keep one worker for the lifetime of the picker owner. Enumeration has its
/// own thread so a blocked PrintWindow never prevents a fresh text list.
/// Two consumers bound simultaneous full-resolution DIBs across all refreshes.
pub struct WindowPreviewWorker {
    control: Arc<Control>,
    wake: Sender<()>,
    updates: Receiver<PreviewUpdate>,
}

impl WindowPreviewWorker {
    pub fn new() -> io::Result<Self> {
        let control = Arc::new(Control::default());
        let (wake, rx) = bounded(1);
        let (tx, updates) = bounded(10);
        let (submit, jobs) = bounded(4);
        for n in 0..2 {
            let (jobs, tx, control) = (jobs.clone(), tx.clone(), control.clone());
            thread::Builder::new()
                .name(format!("diag-preview-{n}"))
                .spawn(move || {
                    for job in jobs {
                        process(&control, job, &tx, &Native);
                    }
                })?;
        }
        let signal = control.clone();
        thread::Builder::new()
            .name("diag-window-list".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    let latest = signal
                        .pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take();
                    if let Some(request) = latest {
                        dispatch(&signal, request, &tx, &submit);
                    }
                }
            })?;
        Ok(Self {
            control,
            wake,
            updates,
        })
    }

    pub fn updates(&self) -> &Receiver<PreviewUpdate> {
        &self.updates
    }

    pub fn refresh(&self) -> u64 {
        self.refresh_filtered(|_| true)
    }

    /// Optional pre-capture whitelist, also used by the native resource probe.
    pub fn refresh_filtered(&self, filter: fn(&Candidate) -> bool) -> u64 {
        self.replace(Some(Filter::Windows(filter)))
    }
    /// Click and delayed foreground picks do not require a window screenshot.
    pub fn request_icon(&self, hwnd: usize, pid: u32) -> u64 {
        self.replace(Some(Filter::Icon(hwnd, pid)))
    }
    pub fn cancel(&self) {
        self.replace(None);
    }

    fn replace(&self, filter: Option<Filter>) -> u64 {
        let mut request = self
            .control
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let generation = self
            .control
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        *request = filter.map(|filter| Request { generation, filter });
        while self.updates.try_recv().is_ok() {}
        if filter.is_some() {
            let _ = self.wake.try_send(());
        }
        generation
    }
}

impl Drop for WindowPreviewWorker {
    fn drop(&mut self) {
        // Closing the sender wakes the enumerator, which drops the job sender.
        // Never join a thread blocked inside another window's PrintWindow.
        self.cancel();
    }
}
