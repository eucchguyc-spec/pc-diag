use diag_core::{PickerUpdate, ProcessInfo, SurfaceMap};
use diag_model::{
    DiagnosticTag, ScanMode, SessionReport, SnapshotDiff, SystemSnapshot, WindowTargetInfo,
};
use std::{path::PathBuf, sync::Arc};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Page {
    #[default]
    Overview,
    Events,
    Timeline,
    Sensors,
    Devices,
    Wireless,
    CpuDiag,
    Ram,
    AiGpu,
    Storage,
    Gpu,
    Platform,
    Session,
    Diff,
    Rma,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    Zh,
    En,
}
impl Lang {
    fn no_foreground(self) -> &'static str {
        self.t("前景視窗無法選取", "No eligible foreground window")
    }

    pub fn t<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        if self == Self::Zh { zh } else { en }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Snapshot,
    Scan,
    Benchmark,
    CpuDiag,
    Ram,
    AiGpu,
    Rma,
    Ping,
    RmaSetup,
    Session,
    SelfTest,
    Load,
    Diff,
    Export,
}
pub enum Action {
    ProbeAiGpu,
    StartAiGpu { matrix_only: bool },
    StopAiGpu,
    ExportAiGpu(diag_core::Export),
    ProbePing,
    StartPing,
    StopPing,
    FinishPing,
    ExportPing,
    Rma(crate::rma::Command),
    StopRma,
    ElevateRma,
    Wireless(crate::wireless::Command),
    CheckRules,
    ToggleRules(bool),
    Update(crate::updates::Intent),
    WatchDevices(bool),
    RefreshDevices,
    LoadTopology,
    StartCpu,
    StopCpu,
    StartRam,
    StopRam,
    ExportRam { html: bool },
    ImportRam,
    Pawnio(bool),
    PawnioStartup,
    RetryPawnio,
    InstallPawnio,
    ElevatePawnio,
    InspectPawnio,
    ImportPawnio,
    SensorPeriod(Option<u64>),
    ResetExtrema,
    Refresh,
    ExportJson,
    ExportMd,
    OpenFolder,
    PickSnapshot(usize),
    ListSnapshots,
    Compare,
    PickScan,
    StartScan { resume: bool },
    PauseScan,
    StopScan,
    StartBenchmark(diag_model::BenchConfig),
    StopBenchmark,
    ListVolumes(u32),
    Test { start: bool },
    ListProcesses,
    PickWindow,
    PickForeground,
    CancelPicker,
    StartSession,
    RecordForeground,
    OpenSessionFolder,
    StopSession,
    Go(Page, Option<DiagnosticTag>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerPreview {
    Click(Option<WindowTargetInfo>),
    Delay(u32),
}

#[derive(Default)]
pub struct State {
    pub ai_gpu: crate::ai_gpu::Panel,
    pub rma: crate::rma::Panel,
    pub wireless: crate::wireless::Panel,
    pub ping: crate::wireless::ping::Panel,
    pub completion: crate::completion::Panel,
    pub rules: crate::rules::Panel,
    pub updates: crate::updates::Panel,
    pub navigation: crate::shell::Navigation,
    pub stopping: bool,
    pub completed_modules: u16,
    pub snapshot_generation: u64,
    /// A cross-page selection is meaningful only in the capture that issued it.
    pub linked_row: Option<(Page, u64, usize)>,
    pub local_time: bool,
    pub devices: crate::devices::Panel,
    pub cpu: crate::cpu_diag::Panel,
    pub ram: crate::ram::Panel,
    pub sensors: crate::sensors::Panel,
    pub monitor: crate::monitor::Monitor,
    pub page: Page,
    pub lang: Lang,
    pub admin: bool,
    pub days: u32,
    pub job: Option<Job>,
    pub status: String,
    pub jump_notice: Option<crate::jump::Notice>,
    pub error: Option<String>,
    pub saved: Option<PathBuf>,
    pub snapshot: Option<Arc<SystemSnapshot>>,
    pub focus: Option<DiagnosticTag>,
    pub files: Vec<PathBuf>,
    pub inputs: [Option<PathBuf>; 2],
    pub diff: Option<SnapshotDiff>,
    pub drive: Option<u32>,
    pub mode: ScanMode,
    pub surface: Option<Arc<SurfaceMap>>,
    pub bench_tab: bool,
    pub volumes: Option<(u32, Vec<diag_model::DriveVolume>)>,
    pub bench_progress: Option<Box<diag_model::BenchProgress>>,
    /// Interactive matrix for consecutive compatible single-row tests.
    /// Only the last actual run is attached to the exportable snapshot.
    pub bench_display: Option<diag_model::DriveBenchmarkReport>,
    pub paused: bool,
    pub session_config: diag_model::SessionConfig,
    pub session_countdown: Option<u32>,
    pub session_file: Option<PathBuf>,
    pub fps_hud: bool,
    pub fps_hud_corner: u8,
    pub fps_hud_graph_secs: u8,
    pub processes: Vec<ProcessInfo>,
    pub windows: Vec<diag_model::CaptureWindowCandidate>,
    pub gallery: crate::charts::WindowGallery,
    pub target_hwnd: Option<usize>,
    pub show_background: bool,
    pub target_name: Option<String>,
    pub picker: Option<PickerPreview>,
    pub recording: Option<Arc<SessionReport>>,
    pub actions: Vec<Action>,
}
impl State {
    pub fn reveal(&mut self, page: Page, index: usize) {
        self.linked_row = Some((page, self.snapshot_generation, index));
        self.send(Action::Go(page, None));
    }

    pub fn take_link(&mut self, page: Page) -> Option<usize> {
        let (target, epoch, row) = self.linked_row.take()?;
        (target == page && epoch == self.snapshot_generation).then_some(row)
    }

    pub fn remember_benchmark(&mut self, mut report: diag_model::DriveBenchmarkReport) {
        if let Some(single) = report.config.single_profile
            && let Some(prior) = self.bench_display.take()
            && !report.drive_serial.trim().is_empty()
            && prior.drive_serial == report.drive_serial
            && prior.drive_model == report.drive_model
            && prior.media_kind == report.media_kind
            && (diag_model::BenchConfig {
                single_profile: Some(single),
                ..prior.config
            }) == report.config
        {
            report.profiles.extend(
                prior
                    .profiles
                    .into_iter()
                    .filter(|row| row.profile != single),
            );
            let order = report.config.preset.profiles();
            report
                .profiles
                .sort_by_key(|r| order.iter().position(|p| *p == r.profile));
        }
        self.bench_display = Some(report);
    }

    pub fn apply_picker(&mut self, update: PickerUpdate) {
        if self.picker.is_none() {
            return;
        }
        match update {
            PickerUpdate::Hover(item) => self.picker = Some(PickerPreview::Click(Some(item))),
            PickerUpdate::Cleared => self.picker = Some(PickerPreview::Click(None)),
            PickerUpdate::Countdown(n) => self.picker = Some(PickerPreview::Delay(n)),
            PickerUpdate::Picked(item) => {
                self.select_window(&item);
                self.picker = None;
            }
            PickerUpdate::Cancelled => self.picker = None,
            PickerUpdate::Unavailable => {
                self.picker = None;
                self.error
                    .get_or_insert_with(|| self.lang.no_foreground().into());
            }
        }
    }

    pub fn select_window(&mut self, window: &WindowTargetInfo) {
        self.select_pid(
            Some(window.pid),
            Some(window.exe_name.clone()),
            Some(window.window_title.clone()),
        );
        self.target_hwnd = usize::try_from(window.hwnd).ok().filter(|&v| v != 0);
    }

    pub fn select_candidate(&mut self, window: &diag_model::CaptureWindowCandidate) {
        self.select_pid(
            Some(window.pid),
            (!window.process_name.is_empty()).then(|| window.process_name.clone()),
            Some(window.title.clone()),
        );
        self.target_hwnd = Some(window.hwnd_raw);
    }

    pub fn select_process(&mut self, process: &ProcessInfo) {
        self.select_pid(Some(process.pid), Some(process.name.clone()), None);
    }

    pub fn select_auto(&mut self) {
        self.select_pid(None, None, None);
    }

    fn select_pid(&mut self, pid: Option<u32>, name: Option<String>, title: Option<String>) {
        if [Lang::Zh, Lang::En]
            .iter()
            .any(|l| self.error.as_deref() == Some(l.no_foreground()))
        {
            self.error = None;
        }
        self.session_config.target_pid = pid;
        self.target_hwnd = None;
        self.gallery.clear_selection();
        self.session_config.target_exe = None;
        self.session_config.target_window_title = title;
        self.target_name = name;
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn send(&mut self, a: Action) {
        self.actions.push(a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_benchmark_replaces_only_the_matching_row_for_the_same_disk_and_settings() {
        use diag_model::{
            BenchConfig, BenchMetric, BenchMode, BenchProfileKind, BenchProfileResult,
            DriveBenchmarkReport,
        };
        let single = |profile, rate| DriveBenchmarkReport {
            config: BenchConfig {
                single_profile: Some(profile),
                ..Default::default()
            },
            drive_serial: "first".into(),
            profiles: vec![BenchProfileResult {
                profile,
                read: Some(BenchMetric {
                    mb_per_sec: rate,
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut state = State::default();
        let seq = BenchProfileKind::Seq1MQ8T1;
        let rnd = BenchProfileKind::Rnd4KQ1T1;
        state.remember_benchmark(single(rnd, 10.));
        state.remember_benchmark(single(seq, 500.));
        state.remember_benchmark(single(rnd, 12.));
        let rows = &state.bench_display.as_ref().unwrap().profiles;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].profile, seq);
        assert_eq!(rows[1].read.as_ref().unwrap().mb_per_sec, 12.);
        for n in 0..4 {
            let mut old = single(seq, 500.);
            let mut next = single(rnd, 10.);
            match n {
                0 => next.drive_serial = "replacement".into(),
                1 => next.config.test_size_mib = 4096,
                2 => {
                    next.config.mode = BenchMode::ReadWrite;
                    next.config.volume_root = Some(r"C:\".into());
                }
                _ => {
                    old.drive_serial.clear();
                    next.drive_serial.clear();
                }
            }
            state.bench_display = Some(old);
            state.remember_benchmark(next.clone());
            assert_eq!(state.bench_display.as_ref(), Some(&next));
        }
    }

    fn game() -> WindowTargetInfo {
        WindowTargetInfo {
            pid: 82,
            exe_name: "Game.exe".into(),
            window_title: "遊戲".into(),
            ..Default::default()
        }
    }

    #[test]
    fn hover_cancel_and_late_replies_keep_the_previous_selection() {
        let mut state = State::default();
        state.select_process(&ProcessInfo {
            pid: 15,
            name: "video.exe".into(),
        });
        let old = state.session_config.clone();
        state.picker = Some(PickerPreview::Click(None));
        state.apply_picker(PickerUpdate::Hover(game()));
        assert_eq!(state.picker, Some(PickerPreview::Click(Some(game()))));
        assert_eq!(state.session_config, old);
        state.apply_picker(PickerUpdate::Cleared);
        assert_eq!(state.picker, Some(PickerPreview::Click(None)));
        state.apply_picker(PickerUpdate::Cancelled);
        state.apply_picker(PickerUpdate::Picked(game()));
        assert!(state.picker.is_none());
        assert_eq!(state.session_config, old);
        assert_eq!(state.target_name.as_deref(), Some("video.exe"));
    }

    #[test]
    fn deadline_commits_pid_and_label_or_leaves_old_target_intact() {
        let mut state = State {
            picker: Some(PickerPreview::Delay(3)),
            ..Default::default()
        };
        state.apply_picker(PickerUpdate::Countdown(1));
        assert_eq!(state.picker, Some(PickerPreview::Delay(1)));
        state.apply_picker(PickerUpdate::Picked(game()));
        assert!(state.picker.is_none());
        let selected = state.session_config.clone();
        assert_eq!(selected.target_pid, Some(82));
        assert_eq!(selected.target_exe, None);
        assert_eq!(selected.target_window_title.as_deref(), Some("遊戲"));
        assert_eq!(state.target_name.as_deref(), Some("Game.exe"));
        selected.validate().unwrap();
        state.picker = Some(PickerPreview::Delay(0));
        state.apply_picker(PickerUpdate::Unavailable);
        assert!(state.picker.is_none() && state.error.is_some());
        assert_eq!(state.session_config, selected);
        state.lang = Lang::En;
        state.select_auto();
        assert!(state.error.is_none());
        assert!(state.target_name.is_none());
        assert_eq!(state.session_config, diag_model::SessionConfig::default());
        state.error = Some("Storage:DriveChanged".into());
        state.select_window(&game());
        assert_eq!(state.error.as_deref(), Some("Storage:DriveChanged"));
    }
}
