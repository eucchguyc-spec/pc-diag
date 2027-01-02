use crate::{AppConfig, PortablePaths, TaskProgress, capture};
use crossbeam_channel::{Receiver, Sender};
use diag_model::{
    DriveStorageReport, NavTab, ScanMode, SessionConfig, SessionReport, SessionSample,
    SessionSpikeEvent, SystemSnapshot, TestCompletionSummary,
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};

#[derive(Debug)]
pub enum DiagEvent {
    PingProgress(Arc<diag_model::PingTestReport>),
    PingReport(Arc<diag_model::PingTestReport>),
    AiGpuProgress(Box<diag_model::AiGpuReport>),
    AiGpuReport(Box<diag_model::AiGpuReport>),
    RmaDisks(Vec<diag_model::RmaDiskInfo>),
    RmaProgress(Box<diag_model::RmaCloneProgress>),
    RmaReport(Box<diag_model::RmaCloneReport>),
    RmaPicked(diag_model::RmaPathKind, std::path::PathBuf),
    WirelessInspected(Arc<diag_model::WirelessDiagnosticsReport>),
    WirelessStatus(Arc<diag_model::WirelessDiagnosticsReport>),
    WirelessIncident(Arc<diag_model::WirelessIncident>),
    TestCompleted(TestCompletionSummary),
    RamProgress(Box<diag_model::RamProgress>),
    RamReport(Arc<diag_model::RamTestReport>),
    ImportedMemtest86(Arc<diag_model::ImportedMemtest86Report>),
    UpdateStatusChanged(Box<diag_model::UpdateState>),
    KnownErrorsDbUpdated {
        db_version: u64,
        entry_count: usize,
        source: String,
    },
    DevicesDriversUpdated(Arc<diag_model::DevicesDriversReport>),
    CpuTopology(Box<(diag_model::CpuTopologyMap, diag_model::MicrocodeAssessment)>),
    CpuProgress(Box<diag_model::CpuDegradationProgress>),
    CpuReport(Box<diag_model::CpuDegradationReport>),
    KernelSensorStatusChanged(diag_model::PawnioStatus),
    KernelSensorSample(Box<diag_model::KernelSensorSnapshot>),
    Surface(Arc<crate::SurfaceMap>),
    Volumes(u32, Vec<diag_model::DriveVolume>),
    BenchProgress(Box<diag_model::BenchProgress>),
    Benchmark(Box<diag_model::DriveBenchmarkReport>),
    Test(Box<DriveStorageReport>, diag_model::SelfTestRecord),
    Files(Vec<std::path::PathBuf>),
    Picked(usize, std::path::PathBuf),
    #[cfg(windows)]
    Processes(Vec<crate::ProcessInfo>),
    #[cfg(windows)]
    Windows(Vec<diag_model::WindowTargetInfo>),
    Saved(std::path::PathBuf),
    Diff(Box<diag_model::SnapshotDiff>),
    Done,
    Progress(TaskProgress),
    Sample(Box<SessionSample>),
    #[cfg(windows)]
    SessionCountdown(u32),
    #[cfg(windows)]
    SessionTarget(diag_model::WindowTargetInfo),
    #[cfg(windows)]
    SessionNotice(String),
    #[cfg(windows)]
    SessionTick {
        samples: Vec<SessionSample>,
        present: bool,
        dpc: bool,
    },
    Spike(SessionSpikeEvent),
    Snapshot(Box<SystemSnapshot>),
    Session(Box<SessionReport>),
    Scan(Box<DriveStorageReport>),
    Failed(String),
}

#[derive(Clone)]
struct CompletionListener(Arc<dyn Fn(&TestCompletionSummary) + Send + Sync>);

impl std::fmt::Debug for CompletionListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CompletionListener")
    }
}

struct TestRun {
    id: u64,
    tab: NavTab,
    started: std::time::Instant,
    listener: CompletionListener,
}

impl TestRun {
    fn finish(&self, event: &DiagEvent, cancelled: bool) -> Option<TestCompletionSummary> {
        crate::completion::summarize(
            self.id,
            self.tab,
            event,
            cancelled,
            self.started.elapsed().as_secs_f64(),
            crate::DisplayClock(true).plain(std::time::SystemTime::now().into(), "%H:%M:%S"),
        )
    }
}

/// One independent job. Cancellation only signals the worker; join waits for
/// native resources and checkpoints. Dropping also cancels and joins as a
/// last resort, so the owner cannot abandon a live trace during shutdown.
pub struct TaskHandle {
    pub events: Receiver<DiagEvent>,
    cancelled: Arc<AtomicBool>,
    pause: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl TaskHandle {
    /// Deliver a terminal event without spawning a no-op worker.
    #[cfg(windows)]
    pub(crate) fn completed(event: DiagEvent) -> Self {
        let (sender, events) = crossbeam_channel::bounded(1);
        let _ = sender.send(event);
        Self {
            events,
            cancelled: Arc::new(AtomicBool::new(false)),
            pause: None,
            worker: None,
        }
    }

    pub(crate) fn start(
        name: &str,
        job: impl FnOnce(&AtomicBool, &Sender<DiagEvent>) -> io::Result<DiagEvent> + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_with(name, None, job)
    }

    fn start_with(
        name: &str,
        test: Option<TestRun>,
        job: impl FnOnce(&AtomicBool, &Sender<DiagEvent>) -> io::Result<DiagEvent> + Send + 'static,
    ) -> io::Result<Self> {
        // Jobs must be able to finish even if the caller joins before reading.
        let (sender, events) = crossbeam_channel::unbounded();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        let worker = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&flag, &sender)))
                        .unwrap_or_else(|_| Err(io::Error::other("TaskPanic")));
                let (event, outcome) = match result {
                    Ok(event) => (event, Ok(())),
                    Err(err) => (DiagEvent::Failed(err.to_string()), Err(err)),
                };
                // Optional desktop notifications must never replace the original
                // report or change the worker's success/failure result.
                let summary = test.as_ref().and_then(|run| {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run.finish(&event, flag.load(Ordering::Acquire))
                    }))
                    .ok()
                    .flatten()
                });
                let _ = sender.send(event);
                if let (Some(run), Some(summary)) = (test, summary)
                    && sender
                        .send(DiagEvent::TestCompleted(summary.clone()))
                        .is_ok()
                {
                    // A minimised window may not draw frames or drain events.
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        (run.listener.0)(&summary)
                    }));
                }
                outcome
            })?;
        Ok(Self {
            events,
            cancelled,
            pause: None,
            worker: Some(worker),
        })
    }

    pub fn pause(&self, paused: bool) {
        if let Some(flag) = &self.pause {
            flag.store(paused, Ordering::Release);
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    fn wait(&mut self) -> io::Result<()> {
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| io::Error::other("TaskPanic"))??;
        }
        Ok(())
    }

    pub fn join(mut self) -> io::Result<()> {
        self.wait()
    }
}

impl Drop for TaskHandle {
    fn drop(&mut self) {
        self.cancel();
        let _ = self.wait();
    }
}

#[derive(Clone, Debug)]
pub struct DiagController {
    test_listener: Option<CompletionListener>,
    #[cfg(windows)]
    pub(crate) updates: Arc<crate::update::UpdateSession>,
    pub(crate) rules: Arc<std::sync::OnceLock<crate::rules_scheduler::RulesScheduler>>,
    #[cfg(windows)]
    pub(crate) ram: Arc<crate::ram::RamState>,
    pub(crate) config: AppConfig,
    pub(crate) paths: PortablePaths,
    #[cfg(windows)]
    pub(crate) sensors: Arc<crate::kernel_sensors::Sensors>,
    #[cfg(windows)]
    pub(crate) tree: Arc<crate::sensor_tree::TreeMonitor>,
    #[cfg(windows)]
    pub(crate) cpu: Arc<crate::cpu_diag::CpuState>,
    #[cfg(windows)]
    pub(crate) devices: Arc<crate::devices::DeviceMonitor>,
}

impl DiagController {
    pub fn new(config: AppConfig, paths: PortablePaths) -> Self {
        Self {
            test_listener: None,
            #[cfg(windows)]
            updates: Arc::new(crate::update::UpdateSession::new(&config.update)),
            rules: Arc::default(),
            #[cfg(windows)]
            ram: Arc::default(),
            config,
            paths,
            #[cfg(windows)]
            sensors: Arc::default(),
            #[cfg(windows)]
            tree: Arc::default(),
            #[cfg(windows)]
            cpu: Arc::default(),
            #[cfg(windows)]
            devices: Arc::default(),
        }
    }

    /// Opt in to completion events and a short wake-up callback on the worker.
    /// Headless clients retain the original event stream.
    pub fn set_test_completion_listener(
        &mut self,
        listener: impl Fn(&TestCompletionSummary) + Send + Sync + 'static,
    ) {
        self.test_listener = Some(CompletionListener(Arc::new(listener)));
    }

    pub(crate) fn start_test_job(
        &self,
        tab: NavTab,
        name: &str,
        job: impl FnOnce(&AtomicBool, &Sender<DiagEvent>) -> io::Result<DiagEvent> + Send + 'static,
    ) -> io::Result<TaskHandle> {
        static NEXT_RUN: AtomicU64 = AtomicU64::new(1);
        let Some(listener) = self.test_listener.clone() else {
            return TaskHandle::start(name, job);
        };
        let id = NEXT_RUN
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| io::Error::other("TestRunIdExhausted"))?;
        TaskHandle::start_with(
            name,
            Some(TestRun {
                id,
                tab,
                started: std::time::Instant::now(),
                listener,
            }),
            job,
        )
    }

    pub fn paths(&self) -> &PortablePaths {
        &self.paths
    }

    pub fn start_snapshot(&self) -> io::Result<TaskHandle> {
        self.snapshot(self.config.events.lookback_days, false)
    }

    pub fn snapshot(&self, days: u32, detailed: bool) -> io::Result<TaskHandle> {
        let mut config = self.config.clone();
        config.events.lookback_days = days;
        #[cfg(windows)]
        let sources = (
            self.sensors.clone(),
            self.tree.clone(),
            self.devices.clone(),
        );
        #[cfg(windows)]
        let (cpu, ram) = (self.cpu.clone(), self.ram.clone());
        TaskHandle::start("diag-snapshot", move |cancel, sender| {
            let report = capture::collect(
                &config,
                detailed,
                cancel,
                #[cfg(windows)]
                Some((&sources.0, &sources.1, &sources.2)),
                |progress| {
                    let _ = sender.send(DiagEvent::Progress(progress));
                },
            )?;
            #[cfg(windows)]
            let report = ram.attach(cpu.attach(report));
            Ok(DiagEvent::Snapshot(Box::new(report)))
        })
    }

    pub fn start_session_record(&self, config: SessionConfig) -> io::Result<TaskHandle> {
        self.start_selected_session_record(config, None)
    }

    /// Check a picker selection on the worker, before opening ETW or the GPU.
    /// CLI PID-only and foreground captures retain their original semantics.
    pub fn start_selected_session_record(
        &self,
        config: SessionConfig,
        expected_exe: Option<String>,
    ) -> io::Result<TaskHandle> {
        config.validate()?;
        #[cfg(windows)]
        let lease = crate::heavy::HeavyLease::shared()?;
        TaskHandle::start("diag-session", move |cancel, sender| {
            #[cfg(windows)]
            let _lease = lease;
            let report =
                diag_session::record_selected(config, expected_exe.as_deref(), cancel, |update| {
                    let event = match update {
                        diag_session::Update::Sample(sample) => DiagEvent::Sample(sample),
                        diag_session::Update::Spike(spike) => DiagEvent::Spike(spike),
                    };
                    // A stalled consumer can skip previews. The final message is lossless.
                    if sender.len() < 256 {
                        let _ = sender.send(event);
                    }
                })?;
            Ok(DiagEvent::Session(Box::new(report)))
        })
    }

    #[cfg(windows)]
    pub fn start_surface_scan(
        &self,
        drive_index: u32,
        mode: ScanMode,
        resume: bool,
    ) -> io::Result<TaskHandle> {
        self.scan_task(drive_index, None, mode, resume)
    }
    #[cfg(windows)]
    pub fn scan_selected(
        &self,
        selected: DriveStorageReport,
        mode: ScanMode,
        resume: bool,
    ) -> io::Result<TaskHandle> {
        self.scan_task(selected.device_index, Some(selected), mode, resume)
    }
    #[cfg(windows)]
    fn scan_task(
        &self,
        drive_index: u32,
        selected: Option<DriveStorageReport>,
        mode: ScanMode,
        resume: bool,
    ) -> io::Result<TaskHandle> {
        use std::time::{Duration, Instant};
        self.config.validate()?;
        let lease = Self::acquire_drive(drive_index)?;
        let settings = self.config.storage.clone();
        let paths = self.paths.clone();
        let pause = Arc::new(AtomicBool::new(false));
        let paused = pause.clone();
        let tab = NavTab::StorageScan;
        let mut task = self.start_test_job(tab, "diag-scan", move |cancel, sender| {
            let _lease = lease;
            let selected = match selected {
                Some(drive) => drive,
                None => diag_storage::inspect(drive_index)?,
            };
            let mut map: Option<Arc<crate::SurfaceMap>> = None;
            let mut last_map = None;
            let dir = paths.prepare_scans()?;
            let mut previous = None;
            let mut last_sent = Instant::now();
            let drive = diag_storage::scan_selected(
                diag_storage::ScanRequest {
                    index: drive_index,
                    expected: Some(&selected),
                    mode,
                    resume,
                    timeout_ms: settings.block_timeout_ms,
                    cancelled: cancel,
                },
                &dir,
                |kind| Some(settings.limit(kind)),
                |state, temperature_c| {
                    let terminal = matches!(
                        state.status,
                        diag_model::ScanStatus::Complete | diag_model::ScanStatus::Interrupted
                    );
                    while !terminal
                        && paused.load(Ordering::Acquire)
                        && !cancel.load(Ordering::Acquire)
                    {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    let keep_going = !cancel.load(Ordering::Acquire);
                    if terminal
                        || !keep_going
                        || previous != Some(state.status)
                        || last_sent.elapsed() >= Duration::from_millis(100)
                    {
                        if (last_map
                            .is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(220))
                            && sender.len() < 4)
                            || terminal
                            || !keep_going
                            || previous != Some(state.status)
                        {
                            let next = Arc::new(crate::SurfaceMap::build(
                                state,
                                Some(&selected),
                                temperature_c,
                                map.as_deref(),
                            ));
                            let _ = sender.send(DiagEvent::Surface(next.clone()));
                            map = Some(next);
                            last_map = Some(Instant::now());
                        }
                        if sender.len() < 16 {
                            let _ = sender.send(DiagEvent::Progress(TaskProgress::SurfaceScan {
                                drive_index,
                                status: state.status,
                                bytes_processed: state.bytes_processed,
                                bytes_scanned: state.bytes_scanned,
                                bytes_total: state.bytes_total,
                                temperature_c,
                                elapsed_ms: state.elapsed_ms,
                            }));
                        }
                        previous = Some(state.status);
                        last_sent = Instant::now();
                    }
                    keep_going
                },
            )?;
            Ok(DiagEvent::Scan(Box::new(drive)))
        })?;
        task.pause = Some(pause);
        Ok(task)
    }

    #[cfg(not(windows))]
    pub fn start_surface_scan(&self, _: u32, _: ScanMode, _: bool) -> io::Result<TaskHandle> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
impl DiagController {
    pub fn same_drive(a: &DriveStorageReport, b: &DriveStorageReport) -> bool {
        diag_storage::verify_drive(a, b).is_ok()
    }

    pub fn apply_scan(
        snapshot: &mut SystemSnapshot,
        mut updated: DriveStorageReport,
    ) -> io::Result<()> {
        let current = snapshot
            .storage
            .as_mut()
            .and_then(|list| list.iter_mut().find(|d| Self::same_drive(d, &updated)))
            .ok_or_else(|| io::Error::other("Storage:DriveChanged"))?;
        updated.last_benchmark = current.last_benchmark.take();
        updated.linked_event_counts = current.linked_event_counts.take();
        if let Some(binding) = &mut updated.linked_event_counts {
            binding.smart_unsafe_shutdowns =
                updated.nvme_smart.as_ref().and_then(|v| v.unsafe_shutdowns);
            binding.unsafe_shutdowns = binding.smart_unsafe_shutdowns;
            if let Some(row) = snapshot.correlations.as_mut().and_then(|c| {
                c.drives
                    .iter_mut()
                    .find(|r| r.device_index == updated.device_index && r.serial == updated.serial)
            }) {
                *row = binding.clone();
            }
        }
        diag_storage::health::evaluate(&mut updated);
        let prefix = format!("Storage[{}]:", updated.device_index);
        snapshot.warnings.retain(|w| !w.starts_with(&prefix));
        snapshot
            .warnings
            .extend(updated.warnings.iter().map(|w| format!("{prefix}{w}")));
        snapshot.warnings.sort();
        snapshot.warnings.dedup();
        *current = updated;
        Ok(())
    }
}

#[test]
#[cfg(windows)]
fn refresh_after_scan_keeps_event_link_and_refuses_reused_disk_number() {
    use diag_model::{DiagnosticTag, DriveEventBinding};
    let mut snap = SystemSnapshot::new(std::time::SystemTime::now().into(), 14, None);
    let mut drive = DriveStorageReport {
        serial: "A".into(),
        ..Default::default()
    };
    snap.storage = Some(vec![DriveStorageReport {
        linked_event_counts: Some(DriveEventBinding {
            whea_17: 1,
            ..Default::default()
        }),
        ..drive.clone()
    }]);
    snap.warnings = vec!["Storage[0]:old".into(), "Gpu:Keep".into()];
    drive.warnings.push("new".into());
    DiagController::apply_scan(&mut snap, drive.clone()).unwrap();
    assert!(snap.warnings.iter().any(|w| w == "Storage[0]:new"));
    assert!(snap.warnings.iter().any(|w| w == "Gpu:Keep"));
    assert!(!snap.warnings.iter().any(|w| w == "Storage[0]:old"));
    drive.serial = "B".into();
    assert!(DiagController::apply_scan(&mut snap, drive).is_err());
    let d = &snap.storage.unwrap()[0];
    assert!(d.tags.contains(&DiagnosticTag::InterfaceLink));
    assert_eq!(d.serial, "A");
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::{RamTestReport, RamTestResult, TestCompletionVerdict as Verdict};
    use std::time::Duration;

    fn ram_pass() -> DiagEvent {
        DiagEvent::RamReport(Arc::new(RamTestReport {
            result: RamTestResult::Pass,
            passes_completed: 3,
            allocated_mib: 64,
            ..Default::default()
        }))
    }

    fn observed_controller() -> (DiagController, Receiver<TestCompletionSummary>) {
        let mut ctrl = DiagController::new(AppConfig::default(), PortablePaths::new("unused"));
        let (send, callbacks) = crossbeam_channel::unbounded();
        ctrl.set_test_completion_listener(move |summary| {
            let _ = send.send(summary.clone());
        });
        (ctrl, callbacks)
    }

    #[test]
    fn headless_test_job_keeps_original_event_stream() {
        let ctrl = DiagController::new(AppConfig::default(), PortablePaths::new("unused"));
        let task = ctrl
            .start_test_job(NavTab::Ram, "diag-test", |_, _| Ok(ram_pass()))
            .unwrap();
        let events = task.events.clone();
        task.join().unwrap();
        assert!(matches!(events.try_recv(), Ok(DiagEvent::RamReport(_))));
        assert!(events.is_empty());
    }

    #[test]
    fn desktop_test_job_joins_before_read_and_delivers_report_then_one_summary() {
        let (ctrl, callbacks) = observed_controller();
        let mut previous = 0;
        for _ in 0..2 {
            let task = ctrl
                .start_test_job(NavTab::Ram, "diag-test", |_, _| Ok(ram_pass()))
                .unwrap();
            let events = task.events.clone();
            // A minimized client may not consume any events until after the worker exits.
            task.join().unwrap();
            assert!(matches!(events.try_recv(), Ok(DiagEvent::RamReport(_))));
            let DiagEvent::TestCompleted(summary) = events.try_recv().unwrap() else {
                panic!("expected completion after the report");
            };
            assert_eq!(summary.verdict, Verdict::Passed);
            assert_eq!(summary.target_tab, NavTab::Ram);
            assert!(summary.run_id > previous);
            previous = summary.run_id;
            assert_eq!(callbacks.try_recv().unwrap(), summary);
            assert!(callbacks.is_empty());
            assert!(events.is_empty());
        }
    }

    #[test]
    fn failed_test_job_preserves_error_and_emits_failure_summary() {
        let (ctrl, callbacks) = observed_controller();
        let task = ctrl
            .start_test_job(NavTab::StorageScan, "diag-test", |_, _| {
                Err(io::Error::other("ReadError"))
            })
            .unwrap();
        let events = task.events.clone();
        assert_eq!(task.join().unwrap_err().to_string(), "ReadError");
        assert!(matches!(events.try_recv(), Ok(DiagEvent::Failed(e)) if e == "ReadError"));
        let DiagEvent::TestCompleted(summary) = events.try_recv().unwrap() else {
            panic!("expected completion after the error");
        };
        assert_eq!(summary.verdict, Verdict::Failed);
        assert_eq!(callbacks.try_recv().unwrap(), summary);
        assert!(callbacks.is_empty());
        assert!(events.is_empty());
    }

    #[test]
    fn explicit_stop_suppresses_popups_for_early_done_and_io_error() {
        let (ctrl, _callbacks) = observed_controller();
        for interrupted in [false, true] {
            // Release the worker only after cancel(), independent of thread scheduling.
            let (release, gate) = crossbeam_channel::bounded(1);
            let task = ctrl
                .start_test_job(NavTab::Ram, "diag-test", move |_, _| {
                    gate.recv().unwrap();
                    if interrupted {
                        Err(io::ErrorKind::Interrupted.into())
                    } else {
                        Ok(DiagEvent::Done)
                    }
                })
                .unwrap();
            let events = task.events.clone();
            task.cancel();
            release.send(()).unwrap();
            assert_eq!(task.join().is_err(), interrupted);
            assert!(matches!(
                (interrupted, events.try_recv().unwrap()),
                (false, DiagEvent::Done) | (true, DiagEvent::Failed(_))
            ));
            let DiagEvent::TestCompleted(summary) = events.try_recv().unwrap() else {
                panic!("expected cancellation summary");
            };
            assert_eq!(summary.verdict, Verdict::CancelledByUser);
            assert!(!crate::completion::should_show_completion_popup(
                &summary, true, None
            ));
            assert!(events.is_empty());
        }
    }

    #[test]
    fn controller_stream_cancels_and_joins_without_waiting_for_reader() {
        let task = TaskHandle::start("diag-test", |cancel, tx| {
            let _ = tx.send(DiagEvent::Sample(Box::default()));
            while !cancel.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(1));
            }
            let _ = tx.send(DiagEvent::Spike(SessionSpikeEvent::default()));
            Ok(DiagEvent::Session(Box::new(SessionReport {
                cancelled: true,
                ..Default::default()
            })))
        })
        .unwrap();
        let events = task.events.clone();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(2)),
            Ok(DiagEvent::Sample(_))
        ));
        task.cancel();
        task.join().unwrap();
        assert!(matches!(events.recv(), Ok(DiagEvent::Spike(_))));
        assert!(matches!(events.recv(), Ok(DiagEvent::Session(r)) if r.cancelled));
        assert!(events.recv().is_err());
    }

    #[test]
    fn worker_errors_are_visible_to_both_ui_and_join() {
        let task =
            TaskHandle::start("diag-test", |_, _| Err(io::Error::other("SourceError"))).unwrap();
        assert!(matches!(task.events.recv(), Ok(DiagEvent::Failed(e)) if e == "SourceError"));
        assert_eq!(task.join().unwrap_err().to_string(), "SourceError");
    }
}
