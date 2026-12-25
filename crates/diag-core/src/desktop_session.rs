//! Recording and persistence must make progress even when the UI receives
//! no paint events for the lifetime of the game.
use crate::{DiagController, DiagEvent, PortablePaths, TaskHandle, heavy::HeavyLease};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use diag_model::{SessionConfig, SessionReport, SystemSnapshot, WindowTargetInfo};
use diag_session::{
    PickerUpdate, Update,
    hud::{Corner, Frame, Hud, Waveform},
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, SystemTime},
};

fn wait_for_game(
    updates: &Receiver<PickerUpdate>,
    cancel: &AtomicBool,
    events: &Sender<DiagEvent>,
) -> io::Result<WindowTargetInfo> {
    while !cancel.load(Ordering::Acquire) {
        match updates.recv_timeout(Duration::from_millis(40)) {
            Ok(PickerUpdate::Countdown(n)) => {
                let _ = events.send(DiagEvent::SessionCountdown(n));
            }
            Ok(PickerUpdate::Picked(target)) if !cancel.load(Ordering::Acquire) => {
                return Ok(target);
            }
            Ok(PickerUpdate::Unavailable) => return Err(io::Error::other("Session:NoForeground")),
            Ok(PickerUpdate::Cancelled) => break,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("Session:PickerClosed"));
            }
            _ => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Interrupted,
        "Session:CountdownCancelled",
    ))
}

fn frame(report: &SessionReport, graph_secs: u8) -> Option<Frame> {
    let latest = report.samples.last()?;
    if latest.target_missing {
        return None;
    }
    let pid = latest.target_pid?;
    let recent = report.recent_frame();
    Some(Frame {
        pid,
        elapsed_ms: latest.offset_ms,
        etw: report.etw_present_active,
        fps: recent.and_then(|s| s.fps_avg),
        p99_ms: recent.and_then(|s| s.frame_time_p99_ms),
        cpu_pct: latest.cpu_available.then_some(latest.cpu_total_pct),
        gpu_pct: latest.gpu_3d_pct,
        gpu_temp_c: latest.gpu_core_temp_c,
        vram_mib: latest.gpu_adapter_dedicated_bytes.map(|v| v >> 20),
        waveform: Waveform::from_report(report, graph_secs),
    })
}

fn filename(paths: &PortablePaths) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = chrono::DateTime::<chrono::Utc>::from(SystemTime::now());
    paths.sessions().join(format!(
        "session-{}-{}-{}.json",
        now.format("%Y%m%dT%H%M%S%.9fZ"),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn save(paths: &PortablePaths, path: &Path, report: &SessionReport) -> io::Result<()> {
    let mut snapshot = SystemSnapshot::new(report.ended_at_utc, 0, None);
    snapshot.session = Some(report.clone());
    paths.save(path, |writer| -> io::Result<()> {
        serde_json::to_writer_pretty(&mut *writer, &snapshot)?;
        writeln!(writer)
    })
}

fn checkpoint(report: &SessionReport) -> SessionReport {
    let mut partial = report.clone();
    if let Some(last) = partial.samples.last() {
        partial.ended_at_utc = last.timestamp_utc;
    }
    partial.summary.sample_count = partial.samples.len();
    partial.degraded_reasons.push("Session:Incomplete".into());
    partial
}

fn finish(
    paths: &PortablePaths,
    path: PathBuf,
    mut report: SessionReport,
    events: &Sender<DiagEvent>,
) -> io::Result<DiagEvent> {
    if report.samples.is_empty() {
        return Err(io::Error::other("Session:NoSamples"));
    }
    match save(paths, &path, &report) {
        Ok(()) => {
            let _ = events.send(DiagEvent::Saved(path));
        }
        Err(e) => {
            // The final report is still usable for manual export.
            let reason = format!("Session:SaveFailed:{}:{e}", path.display());
            report.degraded_reasons.push(reason.clone());
            let _ = events.send(DiagEvent::SessionNotice(reason));
        }
    }
    Ok(DiagEvent::Session(Box::new(report)))
}

impl DiagController {
    /// Desktop-only lifecycle. CLI output remains under the caller's control.
    pub fn start_desktop_session(
        &self,
        config: SessionConfig,
        expected_exe: Option<String>,
        lock_after_3s: bool,
        corner: Option<Corner>,
    ) -> io::Result<TaskHandle> {
        self.start_desktop_session_with_graph(config, expected_exe, lock_after_3s, corner, 10)
    }

    pub fn start_desktop_session_with_graph(
        &self,
        mut config: SessionConfig,
        mut expected_exe: Option<String>,
        lock_after_3s: bool,
        corner: Option<Corner>,
        graph_secs: u8,
    ) -> io::Result<TaskHandle> {
        config.validate()?;
        let lease = HeavyLease::shared()?;
        let paths = self.paths.clone();
        TaskHandle::start("diag-desktop-session", move |cancel, events| {
            let _lease = lease;
            if lock_after_3s {
                let picker = diag_session::start_delayed_foreground_capture(3)?;
                let target = wait_for_game(&picker.updates, cancel, events)?;
                config.target_pid = Some(target.pid);
                config.target_exe = None;
                config.target_window_title = Some(target.window_title.clone());
                expected_exe = Some(target.exe_name.clone());
                let _ = events.send(DiagEvent::SessionTarget(target));
            }
            let path = filename(&paths);
            let hud = match corner.map(Hud::start).transpose() {
                Ok(hud) => hud,
                Err(e) => {
                    let _ = events.send(DiagEvent::SessionNotice(format!("HUD:{e}")));
                    None
                }
            };
            let report = std::thread::scope(|scope| -> io::Result<SessionReport> {
                // A single waiting snapshot at most. Slow removable media
                // must never block the PDH/ETW sampling thread.
                let (tx, rx) = bounded::<SessionReport>(1);
                let writer = std::thread::Builder::new()
                    .name("diag-session-checkpoint".into())
                    .spawn_scoped(scope, || {
                        for partial in rx {
                            if let Err(err) = save(&paths, &path, &partial) {
                                let _ = events.send(DiagEvent::SessionNotice(format!(
                                    "Session:CheckpointFailed:{err}"
                                )));
                                break;
                            }
                        }
                    })?;
                let mut next_save = 0;
                let result = diag_session::record_observed(
                    config,
                    expected_exe.as_deref(),
                    cancel,
                    |update| {
                        if let Update::Spike(spike) = update
                            && events.len() < 256
                        {
                            let _ = events.send(DiagEvent::Spike(spike));
                        }
                    },
                    move |live, first| {
                        if let Some(hud) = &hud {
                            hud.show(frame(live, graph_secs).unwrap_or_default());
                        }
                        let latest = live.samples.last().expect("nonempty tick");
                        if latest.offset_ms >= next_save && !tx.is_full() {
                            let _ = tx.try_send(checkpoint(live));
                            next_save = latest.offset_ms.saturating_add(5000);
                        }
                        if events.len() < 256 {
                            let _ = events.send(DiagEvent::SessionTick {
                                samples: live.samples[first..].to_vec(),
                                present: live.etw_present_active,
                                dpc: live.etw_dpc_active,
                            });
                        }
                    },
                );
                // Do not let a late checkpoint replace the final replay.
                if writer.join().is_err() {
                    let _ =
                        events.send(DiagEvent::SessionNotice("Session:CheckpointWorker".into()));
                }
                result
            })?;
            finish(&paths, path, report, events)
        })
    }
}

#[cfg(test)]
mod tests;
