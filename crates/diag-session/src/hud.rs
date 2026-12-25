//! Read-only session display. The recorder publishes samples without waiting
//! for the desktop UI, a paint operation or the game's message loop.
mod native;
mod paint;
mod waveform;
pub use waveform::Waveform;
#[cfg(test)]
mod tests;

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded};
use std::{
    io,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub pid: u32,
    pub elapsed_ms: u64,
    pub fps: Option<f64>,
    pub p99_ms: Option<f64>,
    pub cpu_pct: Option<f32>,
    pub gpu_pct: Option<f32>,
    pub gpu_temp_c: Option<i32>,
    pub vram_mib: Option<u64>,
    pub etw: bool,
    /// Actual timestamped bins, independent of the held numeric FPS.
    pub waveform: Option<Waveform>,
}

type Tick = (Instant, Frame);

pub struct Hud {
    tx: Option<Sender<Tick>>,
    pending: Receiver<Tick>,
    worker: Option<JoinHandle<()>>,
}

impl Hud {
    pub fn start(corner: Corner) -> io::Result<Self> {
        let (tx, pending) = bounded(1);
        let rx = pending.clone();
        let (init, ready) = bounded(1);
        let worker = thread::Builder::new()
            .name("diag-session-hud".into())
            .spawn(move || match native::Window::open() {
                Ok(window) => {
                    if init.send(Ok(())).is_ok() {
                        run(window, corner, rx);
                    }
                }
                Err(error) => {
                    let _ = init.send(Err(error));
                }
            })?;
        if let Err(error) = ready
            .recv()
            .unwrap_or_else(|_| Err(io::Error::other("HUD thread stopped")))
        {
            let _ = worker.join();
            return Err(error);
        }
        Ok(Self {
            tx: Some(tx),
            pending,
            worker: Some(worker),
        })
    }

    /// Keep just the newest tick. In particular, a slow desktop compositor
    /// cannot delay measurement or accumulate a queue of stale game data.
    pub fn show(&self, frame: Frame) {
        if let Some(tx) = &self.tx
            && let Err(TrySendError::Full(tick)) = tx.try_send((Instant::now(), frame))
        {
            let _ = self.pending.try_recv();
            let _ = tx.try_send(tick);
        }
    }
}

impl Drop for Hud {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(mut window: native::Window, corner: Corner, rx: Receiver<Tick>) {
    let mut tick = None;
    while native::pump() {
        let changed = match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(incoming) => {
                let changed = tick.as_ref().is_none_or(|(_, old)| old != &incoming.1);
                tick = Some(incoming);
                changed
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Some((at, frame)) = &tick
            && (at.elapsed() >= Duration::from_secs(2) || !window.present(corner, frame, changed))
        {
            window.hide();
            // A return from Alt+Tab must wait for a fresh sample.
            tick = None;
        }
    }
}
