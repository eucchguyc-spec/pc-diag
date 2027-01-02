use crate::{
    charts::Charts,
    jump, shell,
    state::{Action, Job, Lang, Page, PickerPreview, State},
    theme,
    updates::Intent,
    views::Views,
};
use diag_core::{
    AppConfig, DiagController, DiagEvent, Export, FileKind, PortablePaths, TaskHandle,
    TaskProgress, UiPreferences, WindowPickerSession,
};
use diag_model::{DriveStorageReport, SessionReport};
use eframe::egui;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

mod pawnio;
mod software;

pub struct Desktop {
    prior_recording: Option<Arc<SessionReport>>,
    device_events: Option<crossbeam_channel::Receiver<DiagEvent>>,
    device_stop: Option<std::thread::JoinHandle<()>>,
    device_start: bool,
    sensor_events: crossbeam_channel::Receiver<DiagEvent>,
    pawnio_files: Option<pawnio::Worker>,
    pawnio_consent: Option<std::thread::JoinHandle<io::Result<()>>>,
    pawnio_setting: pawnio::Preference,
    elevated_launched: bool,
    controller: DiagController,
    state: State,
    charts: Charts,
    timeline: crate::timeline::Timeline,
    views: Views,
    lookup: crate::codes::Lookup,
    jump: Option<jump::Worker>,
    picker: Option<WindowPickerSession>,
    active: Option<TaskHandle>,
    update_task: Option<TaskHandle>,
    startup: software::Startup,
    update_setting: Option<software::Saving>,
    rule_events: crossbeam_channel::Receiver<DiagEvent>,
    rule_save: Option<TaskHandle>,
    start_rules: bool,
    restart_pending: bool,
    restart_signal: Arc<AtomicBool>,
    auxiliary: Vec<TaskHandle>,
    volume_query: Option<(u32, TaskHandle)>,
    topology_query: Option<TaskHandle>,
    prefs: UiPreferences,
    save_due: Option<Instant>,
    saving: Option<TaskHandle>,
    allow_save: bool,
    closing: bool,
    position_checked: bool,
    #[cfg(debug_assertions)]
    verify: crate::verify::Screens,
}

fn selected(state: &State) -> io::Result<&DriveStorageReport> {
    state
        .snapshot
        .as_ref()
        .and_then(|s| s.storage.as_ref())
        .and_then(|ds| ds.iter().find(|d| Some(d.device_index) == state.drive))
        .ok_or_else(|| io::Error::other("Storage:NoSelection"))
}

impl Desktop {
    pub fn new(
        paths: PortablePaths,
        config: AppConfig,
        admin: bool,
        prefs: UiPreferences,
        error: Option<String>,
    ) -> Self {
        let lang = if prefs.language == "en" {
            Lang::En
        } else {
            Lang::Zh
        };
        let allow_save = error.is_none()
            && !(cfg!(debug_assertions) && std::env::args_os().any(|a| a == "--verify-ui"));
        let mut state = State {
            completion: crate::completion::Panel::new(&prefs),
            local_time: prefs.local_time,
            admin,
            lang,
            error,
            days: config.events.lookback_days,
            session_config: config.session.config(),
            fps_hud: prefs.fps_hud,
            fps_hud_corner: prefs.fps_hud_corner,
            fps_hud_graph_secs: prefs.fps_hud_graph_secs,
            ..Default::default()
        };
        #[cfg(debug_assertions)]
        let verify = crate::verify::Screens::new();
        #[cfg(debug_assertions)]
        let refresh = !verify.synthetic();
        #[cfg(not(debug_assertions))]
        let refresh = true;
        state.sensors.interval_ms = config.kernel_sensors.poll_interval_ms;
        state.monitor.interval_ms = config.sensors.poll_interval_ms;
        state.cpu.config = config.cpu_diag.clone();
        state.ai_gpu.config = config.ai_gpu_test.clone();
        state.ping.config = config.ping_test.clone();
        state.sensors.auto_enable = config.kernel_sensors.auto_enable;
        state.sensors.auto_prompt = config.kernel_sensors.auto_prompt_bundled_installer;
        state.sensors.strict = config.kernel_sensors.strict_module_hash_only;
        if allow_save && !cfg!(test) {
            let once = admin && std::env::args_os().any(|arg| arg == "--enable-pawnio-once");
            if once {
                state.send(Action::RetryPawnio);
            } else if state.sensors.auto_enable {
                state.send(Action::PawnioStartup);
            }
        }
        if refresh {
            state.send(Action::Refresh);
        }
        if admin && !cfg!(test) && std::env::args_os().any(|arg| arg == "--rma-page") {
            state.send(Action::Go(Page::Rma, None));
        }
        let startup = software::Startup::new(
            !cfg!(test) && allow_save && config.update.enabled && config.update.check_on_startup,
        );
        state.updates.enabled = config.update.enabled;
        state.updates.check_on_startup = config.update.check_on_startup;
        state.rules.enabled = config.update.rules_enabled && state.error.is_none();
        let start_rules = state.rules.enabled && allow_save && !cfg!(test);
        let mut controller = DiagController::new(config, paths);
        state.completion.attach(&mut controller);
        let rule_events = controller.rules_events();
        state.rules.status = controller.rules_status();
        state.updates.releases = controller.releases_url();
        state.updates.skipped_version = controller.skipped_update_version();
        Self {
            device_events: None,
            prior_recording: None,
            device_stop: None,
            device_start: !(cfg!(debug_assertions)
                && std::env::args_os().any(|a| a == "--verify-ui")),
            sensor_events: controller.kernel_sensor_events(),
            pawnio_files: None,
            pawnio_consent: None,
            pawnio_setting: Default::default(),
            elevated_launched: false,
            controller,
            state,
            timeline: Default::default(),
            charts: Default::default(),
            views: Default::default(),
            lookup: Default::default(),
            jump: None,
            picker: None,
            active: None,
            update_task: None,
            startup,
            update_setting: None,
            rule_events,
            rule_save: None,
            start_rules,
            restart_pending: false,
            restart_signal: Arc::new(AtomicBool::new(false)),
            auxiliary: vec![],
            volume_query: None,
            topology_query: None,
            prefs,
            save_due: None,
            saving: None,
            allow_save,
            closing: false,
            position_checked: false,
            #[cfg(debug_assertions)]
            verify,
        }
    }

    pub fn with_restart_signal(mut self, signal: Arc<AtomicBool>) -> Self {
        self.restart_signal = signal;
        self
    }

    // Re-check at dispatch: a diagnostic action may already have been queued
    // this frame. A normal background update check never takes the job slot.
    fn can_install(&self) -> bool {
        self.active.is_none()
            && !self.state.ai_gpu.pending()
            && !self.state.ping.pending()
            && !self.state.wireless.busy()
            && self.update_setting.is_none()
            && !self.hardware_test_active()
            && self.rule_save.is_none()
            && self.state.job.is_none()
            && self.saving.is_none()
            && self.picker.is_none()
            && self.pawnio_consent.is_none()
            && !self.pawnio_setting.busy()
            && self.pawnio_files.is_none()
            && self.state.sensors.review.is_none()
            && self.state.sensors.pending.is_none()
            && self.auxiliary.is_empty()
            && self.volume_query.is_none()
            && self.topology_query.is_none()
            && self.jump.is_none()
            && !self.closing
    }

    fn request_update(&mut self, intent: Intent) {
        if self.closing || self.restart_pending || self.state.updates.installing() {
            return;
        }
        // A user action takes precedence over a delayed or in-flight startup
        // check. Its worker will be joined only after it has stopped.
        self.startup.cancel();
        match intent {
            Intent::Later => {
                self.controller.dismiss_update_modal_for_session();
                self.state.updates.visible = false;
                return;
            }
            Intent::Skip | Intent::ResetSkip | Intent::SetStartup(_) => {
                self.save_update_preference(intent);
                return;
            }
            _ => {}
        }
        if self.update_task.is_some() || self.update_setting.is_some() {
            return;
        }
        let task = match intent {
            Intent::Check => self.controller.check_for_updates(true),
            Intent::Install if self.can_install() => {
                let Some(manifest) = self.state.updates.offered() else {
                    return;
                };
                self.controller.download_and_apply_update(manifest.clone())
            }
            _ => return,
        };
        let panel = &mut self.state.updates;
        panel.begin(intent);
        match task {
            Ok(task) => self.update_task = Some(task),
            Err(e) => {
                panel.fail(e.to_string());
                panel.finish();
            }
        }
    }

    fn poll_update(&mut self) {
        self.poll_update_preference();
        let Some(task) = self.update_task.as_ref() else {
            return;
        };
        let panel = &mut self.state.updates;
        // Progress is cumulative. Bound the redraw work even when a fast
        // transfer emits many packets between frames.
        for evt in task.events.try_iter().take(512) {
            match evt {
                DiagEvent::UpdateStatusChanged(status) => panel.accept(*status),
                DiagEvent::Failed(message) => panel.fail(message),
                _ => {}
            }
        }
        if task.is_finished() && task.events.is_empty() {
            self.update_task.take();
            let installing = panel.installing();
            self.restart_pending = panel.finish();
            // The preparation stage pauses the unified sampler. Resume only
            // an existing user-mode schedule, never a PawnIO driver session.
            if installing
                && !self.restart_pending
                && !self.closing
                && self.state.monitor.started
                && self.state.sensors.live
                && let Err(err) = self
                    .controller
                    .set_sensor_poll_interval_ms(Some(self.state.monitor.interval_ms))
            {
                self.state.sensors.live = false;
                self.state.error = Some(err.to_string());
            }
        }
    }

    fn dispatch(&mut self, action: Action) -> io::Result<()> {
        if self.state.updates.installing()
            || self.restart_pending
            || self.elevated_launched
            || self.state.rma.elevation.is_some()
            || self.state.sensors.consent == Some(crate::sensors::Consent::Elevate)
        {
            return Ok(());
        }
        if matches!(action, Action::ElevateRma) && !self.can_install() {
            return Ok(());
        }
        let ctrl = &self.controller;
        let s = &mut self.state;
        let (job, task) = match action {
            Action::Wireless(cmd) => return crate::wireless::dispatch(cmd, s, ctrl),
            Action::CheckRules => {
                s.rules.error = ctrl.check_rules_db_update(true).is_err();
                return Ok(());
            }
            Action::ToggleRules(enabled) => {
                if self.allow_save && self.rule_save.is_none() {
                    s.rules.error = false;
                    match ctrl.save_rules_auto_update(enabled) {
                        Ok(task) => self.rule_save = Some(task),
                        Err(_) => s.rules.error = true,
                    }
                }
                return Ok(());
            }
            Action::Update(intent) => {
                self.request_update(intent);
                return Ok(());
            }
            Action::WatchDevices(enable) => {
                match ctrl.set_device_auto_refresh(enable) {
                    Ok(()) => s.devices.pending = true,
                    Err(e) => s.devices.fail(e.to_string()),
                }
                return Ok(());
            }
            Action::RefreshDevices => {
                match ctrl.refresh_devices_drivers() {
                    Ok(()) => s.devices.pending = true,
                    Err(e) => s.devices.fail(e.to_string()),
                }
                return Ok(());
            }
            Action::SensorPeriod(rate) => {
                s.wireless.owns_sampling = false;
                ctrl.set_sensor_poll_interval_ms(rate)?;
                if let Some(ms) = rate {
                    s.monitor.interval_ms = ms;
                }
                s.monitor.started = true;
                s.sensors.live = rate.is_some();
                s.sensors.interval_ms = s.monitor.interval_ms;
                return Ok(());
            }
            Action::ResetExtrema => {
                if let Some(r) = ctrl.reset_sensor_min_max() {
                    s.monitor.accept(r, &s.sensors);
                }
                return Ok(());
            }
            Action::Pawnio(enable) => return self.toggle_pawnio(enable, true),
            Action::PawnioStartup => return self.start_pawnio_on_launch(),
            Action::RetryPawnio => return self.toggle_pawnio(true, false),
            Action::InstallPawnio => {
                return self.ask_pawnio_consent(crate::sensors::Consent::Install);
            }
            Action::ElevatePawnio => {
                return self.ask_pawnio_consent(crate::sensors::Consent::Elevate);
            }
            Action::InspectPawnio | Action::ImportPawnio => {
                return self.start_pawnio_files(matches!(action, Action::ImportPawnio));
            }
            Action::Go(page, tag) => {
                if s.page == Page::Rma && page != Page::Rma {
                    s.rma.leave();
                }
                if page == Page::Sensors {
                    s.wireless.owns_sampling = false;
                }
                if s.linked_row.is_some_and(|(target, _, _)| target != page) {
                    s.linked_row = None;
                }
                s.page = page;
                s.focus = tag;
                if matches!(page, Page::Sensors | Page::Platform)
                    && s.sensors.status == diag_model::PawnioStatus::Disabled
                {
                    s.send(Action::InspectPawnio);
                } else if s.sensors.status == diag_model::PawnioStatus::Disabled {
                    s.sensors.show_setup = false;
                }
                if page == Page::Devices
                    && let Some(tag) = s.focus.take()
                {
                    s.devices.focus_tag(tag);
                }
                if page == Page::Storage && tag.is_some() && !s.busy() {
                    s.bench_tab = false;
                }
                if page != Page::Session {
                    self.picker = None;
                    s.picker = None;
                    s.gallery.dismiss();
                    s.show_background = false;
                    s.windows.clear();
                    s.processes.clear();
                }
                if page == Page::Diff {
                    s.send(Action::ListSnapshots);
                }
                if page == Page::AiGpu && s.ai_gpu.needs_probe() {
                    return self.dispatch(Action::ProbeAiGpu);
                }
                if page == Page::CpuDiag && s.cpu.info.is_none() {
                    return self.dispatch(Action::LoadTopology);
                }
                if page == Page::Sensors && !s.monitor.started {
                    // Do not create the sampler until the first explicit visit.
                    let rate = s.sensors.live.then_some(s.monitor.interval_ms);
                    return self.dispatch(Action::SensorPeriod(rate));
                }
                return Ok(());
            }
            Action::PauseScan | Action::StartScan { resume: true }
                if s.job == Some(Job::Scan) && !s.stopping =>
            {
                s.paused = matches!(action, Action::PauseScan);
                if let Some(t) = &self.active {
                    t.pause(s.paused);
                }
                return Ok(());
            }
            Action::PauseScan => return Ok(()),
            Action::CancelPicker => {
                self.picker = None;
                s.picker = None;
                return Ok(());
            }
            Action::ListVolumes(index) => {
                if self.volume_query.is_none() && s.drive == Some(index) {
                    s.volumes = None;
                    match ctrl.list_volumes(index) {
                        Ok(t) => self.volume_query = Some((index, t)),
                        Err(e) => {
                            s.volumes = Some((index, vec![]));
                            return Err(e);
                        }
                    }
                }
                return Ok(());
            }
            Action::LoadTopology => {
                if self.topology_query.is_none() && s.job != Some(Job::CpuDiag) {
                    self.topology_query = Some(ctrl.load_cpu_topology()?);
                    s.cpu.loading = true;
                }
                return Ok(());
            }
            Action::ProbePing => {
                if s.page == Page::Wireless && s.wireless.on_ping() && s.job != Some(Job::Ping) {
                    s.ping.probe()?;
                }
                return Ok(());
            }
            Action::FinishPing => {
                if s.job == Some(Job::Ping) && !s.stopping && s.ping.finish() {
                    s.status = s.lang.t("結算報告中", "Finalizing report").into();
                }
                return Ok(());
            }
            Action::ProbeAiGpu => {
                if s.page == Page::AiGpu && s.job != Some(Job::AiGpu) {
                    s.ai_gpu.probe()?;
                }
                return Ok(());
            }
            Action::StopScan
            | Action::StopPing
            | Action::StopAiGpu
            | Action::StopRma
            | Action::StopSession
            | Action::StopBenchmark
            | Action::StopCpu
            | Action::StopRam => {
                if let Some(t) = &self.active
                    && matches!(
                        (action, s.job),
                        (Action::StopScan, Some(Job::Scan))
                            | (Action::StopPing, Some(Job::Ping))
                            | (Action::StopAiGpu, Some(Job::AiGpu))
                            | (Action::StopRma, Some(Job::Rma))
                            | (Action::StopCpu, Some(Job::CpuDiag))
                            | (Action::StopRam, Some(Job::Ram))
                            | (Action::StopSession, Some(Job::Session))
                            | (Action::StopBenchmark, Some(Job::Benchmark))
                    )
                {
                    t.cancel();
                    s.stopping = true;
                    if s.job == Some(Job::CpuDiag) {
                        s.cpu.stopping = true;
                    }
                    s.paused = false;
                    s.status = s.lang.t("正在停止", "Stopping").into();
                }
                return Ok(());
            }
            Action::ListProcesses
            | Action::ListSnapshots
            | Action::OpenFolder
            | Action::OpenSessionFolder => {
                if self.auxiliary.len() < 3 {
                    let task = match action {
                        Action::ListProcesses if s.page != Page::Session || !s.show_background => {
                            return Ok(());
                        }
                        Action::ListProcesses => ctrl.list_processes()?,
                        Action::ListSnapshots => ctrl.list_snapshots()?,
                        Action::OpenSessionFolder => {
                            let Some(path) = &s.session_file else {
                                return Ok(());
                            };
                            ctrl.show_folder(path.clone())?
                        }
                        _ => {
                            if let Some(p) = &s.saved {
                                ctrl.show_folder(p.clone())?
                            } else {
                                return Ok(());
                            }
                        }
                    };
                    self.auxiliary.push(task);
                }
                return Ok(());
            }
            _ if s.busy() || self.picker.is_some() => return Ok(()),
            Action::ElevateRma => {
                if s.page == Page::Rma
                    && !s.admin
                    && !cfg!(test)
                    && !diag_core::security::automated()
                {
                    s.rma.invalidate();
                    // A new admin process receives only a navigation hint.
                    // No disk choice, paths or consent cross the UAC boundary.
                    s.rma.elevation = Some(
                        std::thread::Builder::new()
                            .name("rma-elevation".into())
                            .spawn(|| {
                                diag_core::security::relaunch_elevated(&["--rma-page".into()])
                            })?,
                    );
                    s.job = Some(Job::RmaSetup);
                    s.status = s
                        .lang
                        .t("等待系統管理員授權", "Waiting for administrator consent")
                        .into();
                }
                return Ok(());
            }
            Action::Rma(cmd) => {
                let Some(job) = crate::rma::dispatch(cmd, s, ctrl)? else {
                    return Ok(());
                };
                job
            }
            Action::PickWindow | Action::PickForeground => {
                if s.page != Page::Session {
                    return Ok(());
                }
                let (worker, preview) = if matches!(action, Action::PickWindow) {
                    (
                        diag_core::start_click_window_picker()?,
                        PickerPreview::Click(None),
                    )
                } else {
                    (
                        diag_core::start_delayed_foreground_capture(3)?,
                        PickerPreview::Delay(3),
                    )
                };
                self.picker = Some(worker);
                s.picker = Some(preview);
                return Ok(());
            }
            Action::Refresh => {
                if s.page == Page::Rma {
                    // A global F5 refresh may replace the hardware inventory.
                    // Retire any consent before opening the snapshot worker.
                    s.rma.leave();
                }
                (Job::Snapshot, ctrl.snapshot(s.days, true)?)
            }
            Action::StartPing => {
                if s.page != Page::Wireless || !s.wireless.on_ping() || !s.ping.ready() {
                    return Ok(());
                }
                let finish = Arc::new(AtomicBool::new(false));
                let task =
                    ctrl.start_ping(s.ping.config.clone(), s.ping.mode, None, finish.clone())?;
                s.ping.begin(finish);
                (Job::Ping, task)
            }
            Action::ExportPing => {
                let Some(report) = s.ping.report.clone() else {
                    return Ok(());
                };
                (Job::Export, ctrl.export_ping(report)?)
            }
            Action::StartAiGpu { matrix_only } => {
                if s.page != Page::AiGpu || s.sensors.pending.is_some() {
                    return Ok(());
                }
                let Some((config, devices)) = s.ai_gpu.request(matrix_only) else {
                    return Ok(());
                };
                let task = ctrl.start_ai_gpu(config.clone(), devices)?;
                s.ai_gpu.begin(config.mode);
                (Job::AiGpu, task)
            }
            Action::ExportAiGpu(format) => {
                let Some(report) = s.ai_gpu.report.clone() else {
                    return Ok(());
                };
                (Job::Export, ctrl.export_ai_gpu(report, format)?)
            }
            Action::StartRam => {
                if s.page != Page::Ram
                    || s.sensors.pending.is_some()
                    || s.ram.config.validate().is_err()
                {
                    return Ok(());
                }
                let task = ctrl.start_ram_test(s.ram.config.clone())?;
                s.ram.begin();
                (Job::Ram, task)
            }
            Action::ImportRam => (Job::Load, ctrl.pick_memtest86_report()?),
            Action::ExportRam { html } => {
                let Some(report) = s.ram.report.clone() else {
                    return Ok(());
                };
                (Job::Export, ctrl.export_ram_report(report, html)?)
            }
            Action::StartCpu => {
                if !s.cpu.ready() || s.sensors.pending.is_some() {
                    return Ok(());
                }
                let task = ctrl.start_cpu_degradation_test(s.cpu.config.clone())?;
                s.cpu.progress = None;
                s.cpu.stopping = false;
                s.cpu.show_result = true;
                (Job::CpuDiag, task)
            }
            Action::ExportJson | Action::ExportMd => {
                let Some(snap) = s.snapshot.clone() else {
                    return Ok(());
                };
                let format = if matches!(action, Action::ExportMd) {
                    Export::Markdown
                } else {
                    Export::Json
                };
                (
                    Job::Export,
                    ctrl.export_current(
                        snap,
                        s.recording.clone(),
                        format,
                        s.sensors.reading().cloned(),
                        s.sensors.safe_status(),
                    )?,
                )
            }
            Action::PickSnapshot(i) => (Job::Load, ctrl.choose(FileKind::Snapshot(i), None)?),
            Action::PickScan => (Job::Load, ctrl.choose(FileKind::Scan, s.snapshot.clone())?),
            Action::Compare => {
                let [Some(a), Some(b)] = &s.inputs else {
                    return Ok(());
                };
                s.diff = None;
                (Job::Diff, ctrl.compare(a.clone(), b.clone())?)
            }
            Action::Test { start } => (
                Job::SelfTest,
                ctrl.start_self_test(selected(s)?.clone(), start)?,
            ),
            Action::StartScan { resume } => {
                let d = selected(s)?;
                let task = ctrl.scan_selected(d.clone(), s.mode, resume)?;
                s.surface = None;
                s.paused = false;
                (Job::Scan, task)
            }
            Action::StartBenchmark(config) => {
                let d = selected(s)?;
                let task = ctrl.benchmark_selected(d.clone(), config)?;
                s.bench_progress = None;
                (Job::Benchmark, task)
            }
            Action::StartSession | Action::RecordForeground => {
                use diag_core::HudCorner::*;
                let delay = matches!(action, Action::RecordForeground);
                let corner = [TopLeft, TopRight, BottomLeft, BottomRight]
                    .get(s.fps_hud_corner as usize)
                    .copied()
                    .unwrap_or_default();
                let task = ctrl.start_desktop_session_with_graph(
                    s.session_config.clone(),
                    s.target_name.clone(),
                    delay,
                    s.fps_hud.then_some(corner),
                    s.fps_hud_graph_secs,
                )?;
                s.session_countdown = delay.then_some(3);
                self.prior_recording = s.recording.take();
                s.recording = Some(Arc::new(SessionReport {
                    config: s.session_config.clone(),
                    ..Default::default()
                }));
                (Job::Session, task)
            }
        };
        self.active = Some(task);
        s.job = Some(job);
        s.stopping = false;
        s.completed_modules = 0;
        s.saved = None;
        s.jump_notice = None;
        if self.allow_save
            || !s
                .error
                .as_deref()
                .is_some_and(|msg| msg.starts_with("config.toml • InvalidConfig"))
        {
            s.error = None;
        }
        s.status = s.lang.t("處理中", "Working").into();
        Ok(())
    }

    fn event(&mut self, event: DiagEvent) {
        let s = &mut self.state;
        match event {
            DiagEvent::PingProgress(report) => {
                if s.job == Some(Job::Ping) {
                    if !s.stopping && !s.ping.finishing() {
                        s.status = crate::wireless::ping::summary(&report);
                    }
                    s.ping.progress = Some(report);
                }
            }
            DiagEvent::PingReport(report) => s.ping.accept(report),
            DiagEvent::AiGpuProgress(progress) => {
                if s.job == Some(Job::AiGpu) {
                    if !s.stopping {
                        s.status = crate::ai_gpu::summary(&progress);
                    }
                    s.ai_gpu.progress = Some(progress);
                }
            }
            DiagEvent::AiGpuReport(report) => s.ai_gpu.finish(report.into()),
            DiagEvent::RmaDisks(disks) => s.rma.inventory(disks),
            DiagEvent::RmaPicked(kind, path) => s.rma.picked(kind, path),
            DiagEvent::RmaProgress(progress) => {
                if s.job == Some(Job::Rma) {
                    if !s.stopping {
                        s.status = crate::rma::summary(s.lang, &progress);
                    }
                    s.rma.observe(progress);
                }
            }
            DiagEvent::RmaReport(report) => s.rma.finish(report),
            DiagEvent::WirelessInspected(r) => s.wireless.report = Some(r),
            DiagEvent::WirelessStatus(r) => s.wireless.status = Some(r),
            DiagEvent::WirelessIncident(incident) => s
                .wireless
                .accept(incident, s.completion.settings.popup && !self.closing),
            DiagEvent::TestCompleted(summary) => s.completion.accept(summary),
            DiagEvent::KnownErrorsDbUpdated { source, .. } => {
                if source != "cache" {
                    s.rules.highlight = Some(Instant::now());
                }
            }
            DiagEvent::UpdateStatusChanged(status) => s.updates.accept(*status),
            DiagEvent::DevicesDriversUpdated(report) => {
                s.devices.accept(report);
            }
            DiagEvent::RamProgress(progress) => {
                if s.job == Some(Job::Ram) {
                    if !s.stopping {
                        s.status = crate::ram::summary(s.lang, &progress);
                    }
                    s.ram.progress = Some(progress);
                }
            }
            DiagEvent::RamReport(report) => crate::ram::accept_report(s, report),
            DiagEvent::ImportedMemtest86(report) => crate::ram::accept_import(s, report),
            DiagEvent::CpuTopology(info) => {
                s.cpu.loading = false;
                s.cpu.info = Some(info);
            }
            DiagEvent::CpuProgress(p) => {
                if s.job == Some(Job::CpuDiag) && !s.cpu.stopping {
                    s.status = crate::cpu_diag::summary(s.lang, &p);
                    s.cpu.progress = Some(p);
                }
            }
            DiagEvent::CpuReport(r) => {
                s.cpu.progress = None;
                s.cpu.info = Some(Box::new((r.topology.clone(), r.microcode.clone())));
                if let Some(snap) = s.snapshot.as_mut() {
                    Arc::make_mut(snap).last_cpu_degradation = Some((*r).clone());
                }
                s.cpu.report = Some(r);
                s.cpu.show_result = true;
            }
            DiagEvent::KernelSensorStatusChanged(status) => {
                if !status.is_active() || status != s.sensors.status {
                    s.monitor.invalidate(status.clone());
                }
                s.sensors.transition(status, &mut s.snapshot);
            }
            DiagEvent::KernelSensorSample(sample) => {
                s.sensors.accept(sample);
            }
            DiagEvent::Snapshot(mut snap) => {
                s.snapshot_generation = s.snapshot_generation.wrapping_add(1);
                if let Some(r) = &snap.ram_test_report {
                    s.ram.report = Some(Arc::new(r.clone()));
                }
                if let Some(r) = &snap.imported_memtest86 {
                    s.ram.imported = Some(Arc::new(r.clone()));
                }
                if let Some(latest) = self.controller.latest_devices_drivers() {
                    snap.devices_drivers = Some((*latest).clone());
                    s.devices.accept(latest);
                } else if s.devices.report.is_none()
                    && let Some(report) = &snap.devices_drivers
                {
                    s.devices.accept(Arc::new(report.clone()));
                }
                // A pending snapshot can complete after a disable/re-enable.
                // Only retain readings from the current live subscription.
                snap.kernel_sensors = s.sensors.reading().cloned();
                if let Some(tree) = snap.sensor_tree.as_mut()
                    && (s.sensors.pending.is_some() || tree.pawnio_status != s.sensors.status)
                {
                    tree.invalidate_kernel(s.sensors.safe_status());
                }
                s.volumes = None;
                s.bench_display = None;
                // Retain measurements only for a verified serial and geometry.
                for drive in snap.storage.iter_mut().flatten() {
                    if let Some(old) = s
                        .snapshot
                        .as_ref()
                        .and_then(|old| old.storage.as_ref())
                        .and_then(|ds| ds.iter().find(|d| DiagController::same_drive(d, drive)))
                    {
                        DiagController::retain_measurements(drive, old);
                    }
                }
                let drives = snap.storage.as_deref().unwrap_or_default();
                if !drives.iter().any(|d| Some(d.device_index) == s.drive) {
                    s.drive = drives.first().map(|d| d.device_index);
                }
                if let Some(map) = &s.surface
                    && map.drive_index != u32::MAX
                    && !drives.iter().any(|d| {
                        d.device_index == map.drive_index
                            && !d.serial.trim().is_empty()
                            && s.snapshot
                                .as_deref()
                                .and_then(|old| old.storage.as_deref())
                                .is_some_and(|old| {
                                    old.iter()
                                        .any(|before| DiagController::same_drive(before, d))
                                })
                    })
                {
                    s.surface = None;
                }
                s.snapshot = Some(Arc::from(snap));
            }
            DiagEvent::Surface(map) => {
                if s.job == Some(Job::Load) {
                    s.bench_tab = false;
                    s.drive = (map.drive_index != u32::MAX).then_some(map.drive_index);
                    s.mode = map.mode;
                }
                s.surface = Some(map);
            }
            DiagEvent::Volumes(index, list) => {
                if s.drive == Some(index) {
                    s.volumes = Some((index, list));
                }
            }
            DiagEvent::BenchProgress(p) => {
                if s.job == Some(Job::Benchmark) && s.drive == Some(p.drive_index) {
                    let op = if p.cooling {
                        s.lang.t("降溫中", "Cooling")
                    } else if p.profile.is_none() {
                        s.lang.t("預填中", "Prefill")
                    } else if p.writing {
                        s.lang.t("寫入", "Write")
                    } else {
                        s.lang.t("讀取", "Read")
                    };
                    s.status = format!(
                        "{}  {op}  {}/{}   {:.1}%   {:.2} MB/s",
                        p.profile.map_or("", |k| k.label()),
                        p.pass,
                        p.passes,
                        p.progress_pct,
                        p.mb_per_sec
                    );
                    s.bench_progress = Some(p);
                }
            }
            DiagEvent::Benchmark(report) => {
                s.bench_progress = None;
                if let Some(snap) = s.snapshot.as_mut().map(Arc::make_mut) {
                    match DiagController::apply_benchmark(snap, (*report).clone()) {
                        Ok(()) => s.remember_benchmark(*report),
                        Err(e) => s.error = Some(e.to_string()),
                    }
                }
            }
            DiagEvent::Test(expected, test) => {
                if let Some(d) = s
                    .snapshot
                    .as_mut()
                    .and_then(|data| Arc::make_mut(data).storage.as_mut())
                    .and_then(|ds| {
                        ds.iter_mut()
                            .find(|d| DiagController::same_drive(d, &expected))
                    })
                {
                    d.self_test = Some(test);
                } else {
                    s.error = Some("Storage:DriveChanged".into());
                }
            }
            DiagEvent::Scan(drive) => {
                if let Some(snap) = s.snapshot.as_mut()
                    && let Err(e) = DiagController::apply_scan(Arc::make_mut(snap), *drive)
                {
                    s.error = Some(e.to_string());
                }
            }
            DiagEvent::Processes(list) => {
                if s.page == Page::Session && s.show_background {
                    s.processes = list;
                }
            }
            // The legacy process-ranked list is still exposed by the core API.
            // Only generation-tagged Alt+Tab batches may update the modal.
            DiagEvent::Windows(_) => {}
            DiagEvent::Picked(i, p) => {
                if let Some(input) = s.inputs.get_mut(i) {
                    *input = Some(p);
                    s.diff = None;
                }
            }
            DiagEvent::Files(files) => s.files = files,
            DiagEvent::Diff(diff) => s.diff = Some(*diff),
            DiagEvent::Saved(path) => {
                if s.job == Some(Job::Session) {
                    s.session_file = Some(path.clone());
                    if s.error
                        .as_deref()
                        .is_some_and(|msg| msg.starts_with("Session:Checkpoint"))
                    {
                        s.error = None;
                    }
                }
                s.saved = Some(path);
                if s.page == Page::Diff {
                    s.send(Action::ListSnapshots);
                }
            }
            DiagEvent::Failed(error) => {
                s.error = Some(if error == "Session:NoForeground" {
                    s.lang
                        .t(
                            "未鎖定前景視窗，請在倒數結束前切入遊戲",
                            "No target. Switch to the game before the countdown ends.",
                        )
                        .into()
                } else if error == "Session:CountdownCancelled" {
                    s.lang.t("已取消倒數", "Countdown cancelled").into()
                } else if error == "Session:NoSamples" {
                    s.lang
                        .t(
                            "尚未取得樣本，沒有建立錄製檔",
                            "Stopped before the first sample. No recording was saved.",
                        )
                        .into()
                } else if error.starts_with("Target:") {
                    format!(
                        "{error}  ·  {}",
                        s.lang.t(
                            "請更新視窗清單並重新選擇目標",
                            "Refresh the window list and select the target again"
                        )
                    )
                } else {
                    error
                })
            }
            DiagEvent::SessionCountdown(n) => s.session_countdown = Some(n),
            DiagEvent::SessionTarget(target) => {
                s.select_window(&target);
                s.session_countdown = None;
                if let Some(r) = s.recording.as_mut().map(Arc::make_mut) {
                    r.config = s.session_config.clone();
                }
            }
            DiagEvent::SessionNotice(message) => {
                if message.starts_with("Session:SaveFailed:") {
                    s.session_file = None;
                }
                s.error = Some(message);
            }
            DiagEvent::SessionTick {
                samples,
                present,
                dpc,
            } => {
                if let Some(r) = s.recording.as_mut().map(Arc::make_mut)
                    && let Some(first) = samples.first()
                {
                    let pos = r.samples.partition_point(|s| s.offset_ms < first.offset_ms);
                    r.samples.truncate(pos);
                    r.samples.extend(samples);
                    r.etw_present_active = present;
                    r.etw_dpc_active = dpc;
                    if let Some(sample) = r.samples.last()
                        && !s.stopping
                    {
                        s.status = format!(
                            "{:.1} / {} s",
                            sample.offset_ms as f64 / 1000.,
                            r.config.duration_secs
                        );
                    }
                }
            }
            DiagEvent::Sample(sample) => {
                if let Some(r) = s.recording.as_mut().map(Arc::make_mut) {
                    s.status = format!(
                        "{:.1} / {} s",
                        sample.offset_ms as f64 / 1000.,
                        r.config.duration_secs
                    );
                    r.samples.push(*sample);
                }
            }
            DiagEvent::Spike(spike) => {
                if let Some(r) = s.recording.as_mut().map(Arc::make_mut) {
                    match r
                        .spikes
                        .binary_search_by_key(&spike.offset_ms, |sp| sp.offset_ms)
                    {
                        Ok(i) => r.spikes[i] = spike,
                        Err(i) => r.spikes.insert(i, spike),
                    }
                }
            }
            DiagEvent::Session(report) => {
                self.prior_recording = None;
                // The desktop worker has already saved or sent a failure notice.
                s.recording = Some(Arc::from(report));
            }
            DiagEvent::Progress(TaskProgress::Snapshot { module, finished }) => {
                use diag_core::SnapshotModule::*;
                if finished {
                    s.completed_modules |= 1 << module as u8;
                }
                let label = match module {
                    Events => s.lang.t("系統事件", "Events"),
                    Timeline => s.lang.t("時間軸", "Timeline"),
                    Devices => s.lang.t("裝置與驅動", "Devices & drivers"),
                    Platform => s.lang.t("平台", "Platform"),
                    Storage => s.lang.t("儲存裝置", "Storage"),
                    Gpu => s.lang.t("顯卡與螢幕", "GPU & display"),
                    Correlation => s.lang.t("事件關聯", "Correlations"),
                };
                let stage = if finished {
                    s.lang.t("已處理", "Processed")
                } else {
                    s.lang.t("讀取中", "Reading")
                };
                s.status = format!(
                    "{} / 7   ·   {stage}   {label}",
                    s.completed_modules.count_ones()
                )
            }
            DiagEvent::Progress(TaskProgress::SurfaceScan {
                bytes_processed,
                bytes_total,
                ..
            }) => {
                s.status = format!(
                    "{:.1} %",
                    bytes_processed as f64 * 100. / bytes_total.max(1) as f64
                );
            }
            DiagEvent::Done => {}
        }
    }
    fn primary_event(&mut self, event: DiagEvent) {
        // Preview data is incomplete until the corresponding final event.
        // A failed worker must never leave a preview exportable as "Complete".
        if matches!(event, DiagEvent::Failed(_)) {
            match self.state.job {
                Some(Job::CpuDiag) => self.state.cpu.show_result = false,
                Some(Job::Rma) => self.state.rma.invalidate(),
                Some(Job::Session) => self.state.recording = self.prior_recording.take(),
                Some(Job::Snapshot) => {
                    if let Some(s) = &self.state.snapshot {
                        self.state.days = s.lookback_days;
                    }
                }
                Some(Job::Scan) => {
                    if let Some(m) = &mut self.state.surface {
                        Arc::make_mut(m).status = diag_model::ScanStatus::Interrupted;
                    }
                }
                _ => {}
            }
        }
        self.event(event);
    }
    fn poll_devices(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.device_start) {
            let wake = ctx.clone();
            match self
                .controller
                .start_device_monitor(move || wake.request_repaint())
            {
                Ok(rx) => {
                    self.device_events = Some(rx);
                    self.state.devices.pending = true;
                }
                Err(e) => self.state.devices.fail(e.to_string()),
            }
        }
        let Some(rx) = &self.device_events else {
            return;
        };
        let mut received = false;
        while let Ok(evt) = rx.try_recv() {
            received = true;
            match evt {
                DiagEvent::DevicesDriversUpdated(report) => {
                    if self.state.page == Page::Rma && self.state.job != Some(Job::Rma) {
                        self.state.rma.devices_changed(&report);
                    }
                    self.state.devices.accept(report);
                }
                DiagEvent::Failed(reason) => self.state.devices.fail(reason),
                _ => {}
            }
        }
        // The subscriber queue is bounded when the window is minimized.
        if received && let Some(report) = self.controller.latest_devices_drivers() {
            self.state.devices.accept(report);
        }
    }
    fn poll_rules(&mut self, ctx: &egui::Context) {
        if self.start_rules {
            self.start_rules = false;
            self.state.rules.error = self.controller.start_rules_scheduler().is_err();
        }
        while let Ok(event) = self.rule_events.try_recv() {
            self.event(event);
        }
        if self.rule_save.as_ref().is_some_and(TaskHandle::is_finished)
            && let Some(task) = self.rule_save.take()
        {
            self.state.rules.error = task.join().is_err();
        }
        let rules = &mut self.state.rules;
        rules.saving = self.rule_save.is_some();
        rules.status = self.controller.rules_status();
        rules.checking = self.controller.rules_checking();
        if rules.enabled && !self.closing {
            if rules.status.source != "builtin" {
                crate::rules::bind(ctx, &self.controller, rules.status.db_version);
            }
            ctx.request_repaint_after(Duration::from_millis(if rules.checking {
                180
            } else {
                1000
            }));
        }
    }

    fn poll(&mut self) {
        if self
            .state
            .rma
            .elevation
            .as_ref()
            .is_some_and(|job| job.is_finished())
            && let Some(job) = self.state.rma.elevation.take()
        {
            self.state.status.clear();
            self.state.job = None;
            match job
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("RMA:ElevationWorker")))
            {
                Ok(()) => self.elevated_launched = true,
                Err(e) => {
                    self.state.error = Some(format!(
                        "{} · {e}",
                        self.state.lang.t(
                            "未能以系統管理員身分重開",
                            "Administrator restart did not complete"
                        )
                    ))
                }
            }
        }
        for e in crate::wireless::poll(&mut self.state, &self.controller) {
            self.event(e);
        }
        self.poll_update();
        if self
            .topology_query
            .as_ref()
            .is_some_and(TaskHandle::is_finished)
            && let Some(task) = self.topology_query.take()
        {
            self.state.cpu.loading = false;
            for e in task.events.try_iter() {
                self.event(e);
            }
        }
        while let Ok(event) = self.sensor_events.try_recv() {
            self.event(event);
        }
        self.poll_pawnio();
        if self.state.page == Page::Sensors
            && self.state.monitor.started
            && let Some(report) = self.controller.latest_sensor_tree()
        {
            self.state.monitor.accept(report, &self.state.sensors);
        }
        if self
            .volume_query
            .as_ref()
            .is_some_and(|(_, t)| t.is_finished())
            && let Some((index, task)) = self.volume_query.take()
        {
            for message in task.events.try_iter() {
                if self.state.drive == Some(index) {
                    if matches!(message, DiagEvent::Failed(_)) {
                        self.state.volumes = Some((index, vec![]));
                    }
                    self.event(message);
                }
            }
        }
        if let Some(session) = &self.picker {
            // Read completion first so the last queued update is always drained.
            let finished = session.is_finished();
            for update in session.updates.try_iter() {
                self.state.apply_picker(update);
            }
            if self.state.picker.is_none() || finished {
                self.picker = None;
                if self.state.picker.take().is_some() {
                    self.state.error = Some("WindowPicker:WorkerStopped".into());
                }
            }
        }
        if self.jump.as_ref().is_some_and(jump::Worker::is_finished)
            && let Some(job) = self.jump.take()
        {
            self.state.jump_notice = job
                .join()
                .unwrap_or_else(|_| Some(jump::Notice::failure("NativeJump:WorkerPanic".into())));
        }
        let mut messages = Vec::new();
        if let Some(t) = &self.active {
            messages.extend(t.events.try_iter().take(64));
        }
        for event in messages.drain(..) {
            self.primary_event(event);
        }
        for t in &self.auxiliary {
            messages.extend(t.events.try_iter().take(16));
        }
        if let Some(t) = &self.saving {
            messages.extend(t.events.try_iter());
        }
        for event in messages {
            self.event(event);
        }
        // A handle can join only after the worker has terminated and all final
        // messages have been processed. No blocking recv or disk access here.
        let ready = |t: &TaskHandle| t.is_finished() && t.events.is_empty();
        if self.active.as_ref().is_some_and(ready) {
            self.active.take();
            if self.state.job == Some(Job::CpuDiag) {
                self.state.cpu.progress = None;
                self.state.cpu.stopping = false;
            }
            self.state.bench_progress = None;
            self.state.ram.progress = None;
            self.state.ai_gpu.progress = None;
            self.state.ping.retire();
            self.state.job = None;
            self.state.session_countdown = None;
            self.state.stopping = false;
            self.state.completed_modules = 0;
            self.state.paused = false;
            self.state.status.clear();
        }
        self.auxiliary.retain(|t| !ready(t));
        if self.saving.as_ref().is_some_and(ready) {
            self.saving.take();
        }
    }

    fn window(&mut self, ctx: &egui::Context) {
        if !self.position_checked
            && let Some(rect) = ctx.input(|i| i.viewport().outer_rect)
        {
            self.position_checked = true;
            let scale = ctx.pixels_per_point();
            if !diag_core::title_bar_visible(
                (rect.left() * scale) as i32,
                (rect.top() * scale) as i32,
                (rect.width() * scale) as i32,
            ) {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(28., 28.)));
            }
        }
        let old = self.prefs.clone();
        let prefs = &mut self.prefs;
        let notify_changed = self.state.completion.sync(prefs);
        prefs.local_time = self.state.local_time;
        prefs.fps_hud = self.state.fps_hud;
        prefs.fps_hud_corner = self.state.fps_hud_corner;
        prefs.fps_hud_graph_secs = self.state.fps_hud_graph_secs;
        prefs.language = match self.state.lang {
            Lang::Zh => "zh-Hant",
            Lang::En => "en",
        }
        .into();
        ctx.input(|i| {
            let v = i.viewport();
            if v.minimized == Some(true) {
                return;
            }
            prefs.maximized = v.maximized.unwrap_or(prefs.maximized);
            if !prefs.maximized {
                if let Some(r) = v.inner_rect
                    && r.width() >= 960.
                    && r.height() >= 560.
                {
                    prefs.width = r.width().round();
                    prefs.height = r.height().round();
                }
                if let Some(r) = v.outer_rect {
                    prefs.x = Some(r.left().round());
                    prefs.y = Some(r.top().round());
                }
            }
        });
        if self.allow_save && old != self.prefs {
            let now = Instant::now();
            // Never postpone a toggle while a previous write is finishing.
            if notify_changed {
                self.save_due = Some(now);
            } else if self.save_due.is_none_or(|due| due > now) {
                self.save_due = Some(now + Duration::from_millis(500));
            }
        }
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && self.state.updates.installing() && !self.restart_pending {
            // Do not interrupt a verified transaction halfway through rename.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else if !self.closing && (requested || self.restart_pending || self.elevated_launched) {
            self.closing = true;
            self.state.wireless.shutdown();
            self.startup.cancel();
            self.controller.stop_rules_scheduler();
            if let Some(task) = &self.update_task {
                task.cancel();
            }
            for task in &self.auxiliary {
                task.cancel();
            }
            if let Some((_, task)) = &self.volume_query {
                task.cancel();
            }
            if let Some(task) = &self.topology_query {
                task.cancel();
            }
            if self.state.monitor.started {
                let _ = self.controller.set_sensor_poll_interval_ms(None);
            }
            let sensors = &mut self.state.sensors;
            if (sensors.status.is_active() || sensors.pending == Some(true))
                && sensors.pending != Some(false)
                && self.controller.request_pawnio_enabled(false).is_ok()
            {
                sensors.pending = Some(false);
            }
            self.picker = None;
            self.state.picker = None;
            self.state.gallery.dismiss();
            if let Some(t) = &self.active
                && self.state.job != Some(Job::Export)
            {
                t.cancel();
            }
            if self.device_events.take().is_some() {
                // Deregistration waits for callbacks and may join a slow driver
                // query. Let the renderer finish closing without blocking it.
                let controller = self.controller.clone();
                self.device_stop = std::thread::Builder::new()
                    .name("pc-diag-pnp-shutdown".into())
                    .spawn(move || controller.stop_device_monitor())
                    .ok();
                // If spawning failed, final controller Drop still joins the worker.
            }
        }
        if self.device_stop.as_ref().is_some_and(|h| h.is_finished())
            && let Some(h) = self.device_stop.take()
        {
            let _ = h.join();
        }
        if self.state.ai_gpu.poll(
            &self.controller,
            self.allow_save,
            self.saving.is_none() && !self.state.ping.writing() && !self.state.updates.writing(),
        ) {
            ctx.request_repaint();
        }
        if self.saving.is_none()
            && !self.state.ping.writing()
            && !self.state.ai_gpu.writing()
            && !self.state.updates.writing()
            && self
                .save_due
                .is_some_and(|due| self.closing || Instant::now() >= due)
        {
            self.save_due = None;
            match self.controller.save_preferences(self.prefs.clone()) {
                Ok(t) => self.saving = Some(t),
                Err(e) => self.state.error = Some(e.to_string()),
            }
        }
        if self.state.ping.poll(
            &self.controller,
            self.allow_save,
            self.saving.is_none() && !self.state.ai_gpu.writing() && !self.state.updates.writing(),
            self.closing,
        ) {
            ctx.request_repaint();
        }
        let pending = self.state.wireless.awaiting_worker()
            || self.state.ping.pending()
            || self.state.ai_gpu.pending()
            || self.state.rma.elevation.is_some()
            || self.state.sensors.pending.is_some()
            || self.rule_save.is_some()
            || self.update_setting.is_some()
            || self.startup.pending()
            || (self.closing && !self.controller.rules_scheduler_finished())
            || self.update_task.is_some()
            || self.device_stop.is_some()
            || self.pawnio_consent.is_some()
            || self.pawnio_setting.busy()
            || self.pawnio_files.is_some()
            || self.active.is_some()
            || self.volume_query.is_some()
            || self.topology_query.is_some()
            || self.jump.is_some()
            || !self.auxiliary.is_empty()
            || self.saving.is_some()
            || self.save_due.is_some();
        if self.closing {
            if pending {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.state.status = self.state.lang.t("正在關閉", "Closing").into();
            } else {
                if self.restart_pending {
                    self.restart_signal.store(true, Ordering::Release);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if self.picker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30));
        } else if pending {
            ctx.request_repaint_after(Duration::from_millis(if self.active.is_some() {
                45
            } else {
                90
            }));
        } else {
            let visible =
                self.state.sensors.live && !ctx.input(|i| i.viewport().minimized == Some(true));
            let driver = self.state.sensors.status.is_active();
            let on_tree = self.state.page == Page::Sensors && self.state.monitor.started;
            let on_dashboard = matches!(self.state.page, Page::Overview | Page::Platform) && driver;
            if visible && (on_tree || on_dashboard) {
                // Follow the selected sampling interval instead of repainting
                // at a fixed rate when displaying low-frequency telemetry.
                let ms = if self.state.monitor.started {
                    self.state.monitor.interval_ms
                } else {
                    self.state.sensors.interval_ms
                };
                ctx.request_repaint_after(Duration::from_millis((ms / 3).clamp(90, 500)));
            } else if driver {
                // Keep the service advisory current while monitoring is hidden.
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    fn show_dialogs(&mut self, ctx: &egui::Context, picking_window: bool, reviewing_modules: bool) {
        if !self.closing && self.state.completion.visible() {
            crate::completion::show(ctx, &mut self.state);
        } else if !self.closing && self.state.wireless.alert.is_some() {
            crate::wireless::alert(ctx, &mut self.state);
        } else if self.state.updates.visible {
            let can_install = self.can_install();
            #[cfg(debug_assertions)]
            let preview = self.verify.synthetic();
            #[cfg(not(debug_assertions))]
            let preview = false;
            let can_save = self.saving.is_none() && (self.allow_save || preview);
            crate::updates::modal(ctx, &mut self.state, can_install, can_save);
        } else if reviewing_modules && !self.closing {
            crate::sensors::review(ctx, &mut self.state);
        } else if self.state.navigation.visible() {
            shell::quick_panel(ctx, &mut self.state);
        } else if !picking_window && !self.state.gallery.visible {
            self.lookup.show(ctx, self.state.lang);
        }
    }
}
impl eframe::App for Desktop {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.state.completion.bind(ctx, frame);
        // Consume a finished test before a simultaneous startup offer. An
        // actually running job still follows the existing badge-only policy.
        let retiring = self.startup.pending()
            && matches!(
                self.state.job,
                Some(
                    Job::Ram
                        | Job::CpuDiag
                        | Job::AiGpu
                        | Job::Ping
                        | Job::Scan
                        | Job::Benchmark
                        | Job::Rma
                )
            )
            && self.active.as_ref().is_some_and(TaskHandle::is_finished);
        if retiring {
            ctx.request_repaint();
        } else {
            self.poll_startup(ctx);
        }
        self.poll_rules(ctx);
        self.poll_devices(ctx);
        self.poll();
        self.state.sensors.consent_available =
            self.can_install() && !self.restart_pending && !self.elevated_launched;
        #[cfg(debug_assertions)]
        self.verify
            .step(ctx, &mut self.state, &mut self.timeline, &mut self.charts);
        let picking_window = self.state.gallery.visible;
        let reviewing_modules = self.state.sensors.review.is_some();
        let completing = self.state.completion.visible() || self.state.wireless.alert.is_some();
        shell::shortcuts(
            ctx,
            &mut self.state,
            self.closing
                || self.lookup.visible()
                || picking_window
                || reviewing_modules
                || completing,
        );
        shell::show(ctx, &mut self.state);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin::symmetric(24, 18)),
            )
            .show(ctx, |ui| {
                if self.state.page == Page::AiGpu {
                    crate::ai_gpu::show(ui, &mut self.state);
                    return;
                }
                if self.state.page == Page::Rma {
                    crate::rma::show(ui, &mut self.state);
                    return;
                }
                if self.state.page == Page::Wireless {
                    crate::wireless::show(ui, &mut self.state);
                    return;
                }
                if self.state.page == Page::Devices {
                    crate::devices::show(ui, &mut self.state);
                    return;
                }
                if self.state.page == Page::Sensors {
                    crate::monitor::show(ui, &mut self.state);
                    return;
                }
                if self.state.page == Page::CpuDiag {
                    crate::cpu_diag::show(ui, &mut self.state);
                    return;
                }
                if self.state.page == Page::Ram {
                    crate::ram::show(ui, &mut self.state);
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt(("page", self.state.page))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.state.page {
                            Page::Timeline => self.timeline.show(ui, &mut self.state),
                            Page::Session | Page::Storage => self.charts.show(ui, &mut self.state),
                            _ => self.views.show(ui, &mut self.state),
                        }
                        ui.add_space(12.);
                    });
            });
        self.show_dialogs(ctx, picking_window, reviewing_modules);
        #[cfg(debug_assertions)]
        if self.verify.synthetic() {
            self.state.actions.clear();
            self.window(ctx);
            return;
        }
        if !self.closing && !self.restart_pending && !self.elevated_launched {
            // Serialize exports to the same portable directory. A click while
            // one is in flight is consumed after the previous worker exits.
            if self.jump.is_none()
                && let Some(target) = jump::take(ctx)
            {
                self.state.jump_notice = None;
                match jump::start(target, self.state.lang) {
                    Ok(job) => self.jump = Some(job),
                    Err(e) => self.state.jump_notice = Some(jump::Notice::failure(e.to_string())),
                }
            }
            for action in std::mem::take(&mut self.state.actions) {
                if let Err(e) = self.dispatch(action) {
                    self.state.error = Some(e.to_string());
                }
            }
            let live = !self.state.monitor.started
                && self.state.sensors.poll_on(self.state.page)
                && !ctx.input(|i| i.viewport().minimized == Some(true));
            if !self.state.updates.installing()
                && let Err(e) = self.controller.set_kernel_sensor_polling(live)
            {
                self.state.error = Some(e.to_string());
            }
        }
        if !self.state.actions.is_empty() {
            ctx.request_repaint();
        }
        self.window(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn popup_checkbox_writes_immediately_and_unwritable_settings_stay_in_memory() {
        use diag_model::{TestCompletionSummary, TestCompletionVerdict};
        use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
        let dir = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("alert-prefs-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let paths = PortablePaths::new(&dir);
        let mut ui = Desktop::new(
            paths.clone(),
            AppConfig::default(),
            false,
            UiPreferences::default(),
            None,
        );
        ui.state.actions.clear();
        ui.primary_event(DiagEvent::TestCompleted(TestCompletionSummary {
            run_id: 1,
            verdict: TestCompletionVerdict::Passed,
            title: "記憶體測試完成".into(),
            ..Default::default()
        }));
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let draw = |ui: &mut Desktop, events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960., 560.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    ui.show_dialogs(ctx, false, false);
                    ui.window(ctx);
                },
            )
        };
        draw(&mut ui, vec![]);
        let frame = draw(&mut ui, vec![]);
        let pos = frame
            .shapes
            .iter()
            .find_map(|shape| {
                let Shape::Text(t) = &shape.shape else {
                    return None;
                };
                (t.galley.text() == "完成時顯示彈窗").then(|| t.pos + t.galley.size() * 0.5)
            })
            .unwrap();
        draw(&mut ui, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                &mut ui,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        assert!(ui.state.completion.visible());
        assert!(!ui.state.completion.settings.popup);
        ui.saving
            .take()
            .expect("toggle did not queue a save")
            .join()
            .unwrap();
        assert!(!UiPreferences::load(&paths).unwrap().test_complete_popup);

        // Simulate a read-only medium without depending on account privileges.
        std::fs::remove_file(paths.config()).unwrap();
        std::fs::create_dir(paths.config()).unwrap();
        ui.state.completion.settings.popup = true;
        draw(&mut ui, vec![]);
        assert!(ui.saving.take().unwrap().join().is_err());
        assert!(ui.prefs.test_complete_popup && ui.state.completion.settings.popup);
        std::fs::remove_dir(paths.config()).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn cpu_progress_is_not_a_finished_export() {
        use diag_model::{CpuDegradationReport, SystemSnapshot};
        let mut app = Desktop::new(
            PortablePaths::current().unwrap(),
            AppConfig::default(),
            false,
            UiPreferences::default(),
            None,
        );
        app.state.snapshot = Some(Arc::new(SystemSnapshot::new(
            std::time::SystemTime::now().into(),
            14,
            None,
        )));
        app.state.job = Some(Job::CpuDiag);
        app.primary_event(DiagEvent::CpuProgress(Box::default()));
        assert!(app.state.cpu.progress.is_some());
        assert!(
            app.state
                .snapshot
                .as_ref()
                .unwrap()
                .last_cpu_degradation
                .is_none()
        );
        let report = CpuDegradationReport {
            stop_reason: "Cancelled".into(),
            ..Default::default()
        };
        app.primary_event(DiagEvent::CpuReport(Box::new(report.clone())));
        assert!(app.state.cpu.progress.is_none());
        assert_eq!(
            app.state
                .snapshot
                .as_ref()
                .unwrap()
                .last_cpu_degradation
                .as_ref(),
            Some(&report)
        );
    }
    #[test]
    fn late_frames_replace_stale_ticks_and_final_result_is_not_exported_twice() {
        let mut app = Desktop::new(
            PortablePaths::current().unwrap(),
            AppConfig::default(),
            false,
            UiPreferences::default(),
            None,
        );
        app.state.job = Some(Job::Session);
        app.state.recording = Some(Arc::default());
        let tick = |ms, fps| diag_model::SessionSample {
            offset_ms: ms,
            target_pid: Some(8),
            frame_pid: Some(8),
            fps_avg: fps,
            ..Default::default()
        };
        for samples in [
            vec![tick(200, None)],
            vec![tick(200, Some(72.)), tick(400, None)],
        ] {
            app.primary_event(DiagEvent::SessionTick {
                samples,
                present: true,
                dpc: false,
            });
        }
        let r = app.state.recording.as_ref().unwrap().as_ref().clone();
        assert_eq!(r.samples.len(), 2);
        assert_eq!(r.recent_frame().unwrap().fps_avg, Some(72.));
        app.primary_event(DiagEvent::SessionNotice(
            "Session:SaveFailed:example".into(),
        ));
        app.primary_event(DiagEvent::Session(Box::new(r)));
        assert_eq!(app.state.recording.as_ref().unwrap().samples.len(), 2);
        assert!(app.auxiliary.is_empty());
        assert!(
            app.state
                .error
                .as_ref()
                .unwrap()
                .starts_with("Session:SaveFailed")
        );
    }

    #[test]
    fn only_failed_primary_recording_discards_live_preview() {
        let mut app = Desktop::new(
            PortablePaths::current().unwrap(),
            AppConfig::default(),
            false,
            UiPreferences::default(),
            None,
        );
        app.state.job = Some(Job::Session);
        app.state.recording = Some(Arc::default());
        app.event(DiagEvent::Failed("FileList".into()));
        assert!(app.state.recording.is_some());
        app.primary_event(DiagEvent::Failed("Sample".into()));
        assert!(app.state.recording.is_none());
        assert_eq!(app.state.error.as_deref(), Some("Sample"));
    }
    #[test]
    fn hot_swap_blocks_stale_self_test_and_failed_refresh_restores_days() {
        use diag_model::{SelfTestRecord, SystemSnapshot};
        let mut app = Desktop::new(
            PortablePaths::current().unwrap(),
            AppConfig::default(),
            false,
            UiPreferences::default(),
            None,
        );
        let before = DriveStorageReport {
            serial: "A".into(),
            ..Default::default()
        };
        let after = DriveStorageReport {
            serial: "B".into(),
            ..before.clone()
        };
        let mut snap = SystemSnapshot::new(std::time::SystemTime::now().into(), 7, None);
        snap.storage = Some(vec![after]);
        app.event(DiagEvent::Snapshot(Box::new(snap)));
        app.event(DiagEvent::Test(Box::new(before), SelfTestRecord::default()));
        assert!(selected(&app.state).unwrap().self_test.is_none());
        assert_eq!(app.state.error.as_deref(), Some("Storage:DriveChanged"));
        app.state.job = Some(Job::Snapshot);
        app.state.days = 30;
        app.primary_event(DiagEvent::Failed("Snapshot".into()));
        assert_eq!(app.state.days, 7);
    }
}
