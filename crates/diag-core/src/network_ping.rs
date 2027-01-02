//! The ICMP scheduler owns no UI, event log or file handles. Match observations
//! to submission times on a second thread, including events after a spike.
use crate::{
    DiagController, DiagEvent, DisplayClock, TaskHandle,
    ping_triage::{NearbyEvent, PingWindow},
};
use chrono::{DateTime, Utc};
use crossbeam_channel::{RecvTimeoutError, Sender, bounded};
use diag_model::{
    ActiveNetworkMedium as Medium, NavTab, PingRoute, PingTestConfig, PingTestMode, PingTestReport,
};
pub use diag_platform::network_ping::{detect, preview};
use diag_platform::wireless::watcher::PingRadio;
use std::{
    collections::{BTreeSet, VecDeque},
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

mod export;

fn now_ms() -> i64 {
    DateTime::<Utc>::from(SystemTime::now()).timestamp_millis()
}
fn local(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms).map_or_else(
        || ms.to_string(),
        |t| DisplayClock(true).plain(t, "%Y-%m-%d %H:%M:%S%.3f"),
    )
}

struct Evidence {
    radio: Option<PingRadio>,
    notifications: VecDeque<NearbyEvent>,
    wifi: bool,
    through: u64,
    warnings: BTreeSet<String>,
}
impl Evidence {
    fn new(route: &PingRoute) -> Self {
        let wifi = matches!(route.medium, Medium::Wifi { .. });
        let radio = wifi
            .then(|| PingRadio::start(route.interface_luid))
            .flatten();
        Self {
            wifi,
            radio,
            notifications: VecDeque::new(),
            through: 0,
            warnings: BTreeSet::new(),
        }
    }
    fn drain(&mut self) {
        if let Some(radio) = &self.radio {
            for (t, label) in radio.drain() {
                if self.notifications.len() >= 256 {
                    self.notifications.pop_front();
                }
                self.notifications.push_back(NearbyEvent {
                    timestamp_ms: t.timestamp_millis(),
                    label,
                    wifi_scan_or_roam: true,
                });
            }
        }
    }
    fn process(&mut self, window: &mut PingWindow, cutoff: i64) {
        let Some((min, max, last)) = window.pending_range(self.through, cutoff) else {
            return;
        };
        let (Some(start), Some(end)) = (
            DateTime::from_timestamp_millis(min),
            DateTime::from_timestamp_millis(max),
        ) else {
            return;
        };
        let (records, warnings) = diag_events::wireless::ping_window(start, end);
        for w in warnings {
            if (!w.contains("WLAN") || self.wifi) && self.warnings.len() < 16 {
                self.warnings.insert(w);
            }
        }
        let mut events: Vec<_> = records
            .iter()
            .map(|r| NearbyEvent {
                timestamp_ms: r.timestamp_utc.timestamp_millis(),
                label: format!(
                    "{} {}{}",
                    r.provider,
                    r.event_id,
                    r.event_record_id
                        .map_or_else(String::new, |id| format!(" #{id}"))
                ),
                wifi_scan_or_roam: diag_events::wireless::scan_or_roam(r),
            })
            .collect();
        self.drain();
        events.extend(
            self.notifications
                .iter()
                .filter(|n| (min..=max).contains(&n.timestamp_ms))
                .cloned(),
        );
        window.attach(self.through, last, &events);
        self.through = last;
    }
    fn report(&self, window: &PingWindow, elapsed: Duration, live: bool) -> PingTestReport {
        let mut report = window.report(elapsed.as_secs_f64(), live);
        report.warnings.extend(self.warnings.iter().cloned());
        report
    }
}

fn execute(
    cfg: PingTestConfig,
    mode: PingTestMode,
    duration: u64,
    cancel: &AtomicBool,
    finish: &AtomicBool,
    tx: &Sender<DiagEvent>,
) -> io::Result<DiagEvent> {
    if cancel.load(Ordering::Acquire) {
        return Ok(DiagEvent::Done);
    }
    let route = detect(&cfg).map_err(io::Error::other)?;
    let mut evidence = Evidence::new(&route);
    let mut window = PingWindow::new(cfg.clone(), route.clone(), mode, duration);
    let start = Instant::now();
    let mut last_publish = None;
    let mut last_query = start;
    let publish = |r: PingTestReport| {
        let _ = tx.send(DiagEvent::PingProgress(Arc::new(r)));
    };
    // Avoid an unbounded backlog on long runs, even if the desktop is minimized.
    let outcome = thread::scope(|scope| -> io::Result<()> {
        let (samples, rx) = bounded(256);
        let cfg = &cfg;
        let route = &route;
        let worker = thread::Builder::new()
            .name("diag-icmp".into())
            .spawn_scoped(scope, move || {
                diag_platform::network_ping::capture(
                    cfg,
                    route,
                    duration,
                    cancel,
                    finish,
                    move |sample, local| {
                        if samples.send((sample, local)).is_err() {
                            finish.store(true, Ordering::Release);
                        }
                    },
                )
            })?;
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok((sample, context)) => window.push(sample, context, local),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            evidence.drain();
            if cancel.load(Ordering::Acquire) {
                continue;
            }
            if last_query.elapsed() >= Duration::from_secs(2) {
                evidence.process(&mut window, now_ms() - 5000);
                last_query = Instant::now();
            }
            if tx.len() < 2
                && last_publish.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(250))
            {
                publish(evidence.report(&window, start.elapsed(), true));
                last_publish = Some(Instant::now());
            }
        }
        let result = worker
            .join()
            .map_err(|_| io::Error::other("PingWorkerPanic"))?;
        if !cancel.load(Ordering::Acquire) {
            result.map_err(io::Error::other)?;
        }
        Ok(())
    });
    let elapsed = start.elapsed();
    if let Some((_, through, _)) = window.pending_range(evidence.through, i64::MAX)
        && !cancel.load(Ordering::Acquire)
    {
        let mut waiting = evidence.report(&window, elapsed, true);
        waiting.collecting_events = true;
        publish(waiting);
        let tail = Instant::now();
        while now_ms() < through
            && tail.elapsed() < Duration::from_secs(5)
            && !cancel.load(Ordering::Acquire)
        {
            evidence.drain();
            thread::sleep(Duration::from_millis(50));
        }
        if !cancel.load(Ordering::Acquire) {
            evidence.process(&mut window, i64::MAX);
        }
    }
    let mut report = evidence.report(&window, elapsed, false);
    report.cancelled = cancel.load(Ordering::Acquire);
    if let Err(err) = outcome
        && !report.cancelled
    {
        if report.samples_total == 0 {
            return Err(err);
        }
        report.error = Some(err.to_string());
        report
            .warnings
            .push(format!("未完成測試，僅保留有效取樣 · {err}"));
        report.verdict.category = diag_model::PingDiagnosisCategory::MixedOrInconclusive;
        report.verdict.headline = "探測中斷 · 部分結果".into();
    }
    Ok(DiagEvent::PingReport(Arc::new(report)))
}

impl DiagController {
    pub fn start_ping(
        &self,
        cfg: PingTestConfig,
        mode: PingTestMode,
        duration_secs: Option<u64>,
        finish: Arc<AtomicBool>,
    ) -> io::Result<TaskHandle> {
        cfg.validate()?;
        let secs = duration_secs.unwrap_or(match mode {
            PingTestMode::Quick1Min => 60,
            PingTestMode::Standard3Min => 180,
            PingTestMode::BackgroundMonitor => 0,
        });
        if secs > 86400 || (secs == 0 && mode != PingTestMode::BackgroundMonitor) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Ping:Duration"));
        }
        self.start_test_job(NavTab::Ping, "diag-ping-triage", move |cancel, tx| {
            execute(cfg, mode, secs, cancel, &finish, tx)
        })
    }
}
