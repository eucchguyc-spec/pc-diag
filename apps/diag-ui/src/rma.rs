//! RMA selections are memory-only. Disk access, native dialogs, preflight and
//! execution all run on workers. A drive number alone never authorizes a write.
use crate::state::{Action, Job, Lang, Page, State};
use diag_core::{
    DiagController, TaskHandle,
    rma_clone::safety::{matches_confirmation, target_denial, valid_label},
};
use diag_model::{
    RmaCloneOptions, RmaCloneProgress, RmaCloneReport, RmaCloneRequest, RmaCloneSource,
    RmaDiskInfo as Disk, RmaPathKind as Picker, RmaTargetMode,
};
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    thread::JoinHandle,
};

mod form;
mod progress;
#[cfg(test)]
mod tests;
pub(crate) use form::show;
pub(crate) use progress::summary;

pub(crate) enum Command {
    Refresh,
    Browse(Picker),
    Preflight,
    Run,
}

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
enum Mode {
    #[default]
    Usb,
    Internal,
    Capture,
}
impl Mode {
    fn kind(self) -> RmaTargetMode {
        if self == Self::Internal {
            RmaTargetMode::InternalMigration
        } else {
            RmaTargetMode::ExternalUsb
        }
    }
}

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
enum Source {
    #[default]
    Unset,
    Live,
    Partition(u32, char),
    Wim,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Form {
    mode: Mode,
    source: Source,
    image: String,
    index: u32,
    target: Option<u32>,
    scratch: String,
    keep: bool,
    output: String,
    offline: bool,
    restore: bool,
    sync: bool,
    label: String,
    allow_internal: bool,
}
impl Default for Form {
    fn default() -> Self {
        Self {
            mode: Mode::Usb,
            source: Source::Unset,
            image: String::new(),
            index: 1,
            target: None,
            scratch: String::new(),
            keep: false,
            output: String::new(),
            offline: true,
            restore: false,
            sync: false,
            label: "RMA-WIN".into(),
            allow_internal: false,
        }
    }
}

fn drive_letter(path: &str) -> Option<char> {
    let p = path.trim().as_bytes();
    if p.len() < 3 || !p[0].is_ascii_alphabetic() || p[1] != b':' || !matches!(p[2], b'\\' | b'/') {
        return None;
    }
    Some(char::from(p[0]).to_ascii_uppercase())
}
fn hosts(disk: &Disk, letter: char) -> bool {
    disk.volumes.iter().any(|v| {
        v.drive_letter
            .is_some_and(|c| c.eq_ignore_ascii_case(&letter))
    })
}
fn wim_path(path: &str) -> bool {
    drive_letter(path).is_some()
        && Path::new(path.trim())
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wim"))
}

// A drive's firmware self-test outlives the short job that starts it.
// Do not capture from or repartition either participant while still testing.
fn self_test_running(s: &State) -> bool {
    let p = &s.rma;
    let source = p.form.source_disk(&p.disks);
    s.snapshot
        .as_ref()
        .and_then(|snap| snap.storage.as_ref())
        .is_some_and(|drives| {
            drives.iter().any(|drive| {
                (Some(drive.device_index) == source || Some(drive.device_index) == p.form.target)
                    && drive.self_test.as_ref().is_some_and(|t| t.in_progress)
            })
        })
}

impl Form {
    fn switch(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.target = None;
        self.allow_internal = false;
        self.offline = mode == Mode::Usb;
        self.restore = false;
        self.sync = false;
        if mode == Mode::Capture && self.source == Source::Wim {
            self.source = Source::Unset;
        }
    }
    fn save_wim(&self) -> bool {
        self.mode == Mode::Capture || (self.source != Source::Wim && self.keep)
    }
    fn source_letter(&self) -> Option<char> {
        match self.source {
            Source::Unset => None,
            Source::Live => Some('C'),
            Source::Partition(_, letter) => Some(letter),
            Source::Wim => drive_letter(&self.image),
        }
    }
    fn source_disk(&self, disks: &[Disk]) -> Option<u32> {
        let letter = self.source_letter()?;
        let mut found = disks.iter().filter(|d| hosts(d, letter));
        let first = found.next()?.disk_number;
        found.next().is_none().then_some(first)
    }
    fn source_request(&self, disks: &[Disk]) -> Option<RmaCloneSource> {
        let id = self.source_disk(disks)?;
        let letter = self.source_letter()?;
        if self.source == Source::Wim {
            return (self.mode != Mode::Capture && self.index > 0 && wim_path(&self.image)).then(
                || RmaCloneSource::WimFile {
                    path: self.image.trim().into(),
                    image_index: self.index,
                },
            );
        }
        let disk = disks.iter().find(|d| d.disk_number == id)?;
        if disk.is_offline
            || !disk
                .volumes
                .iter()
                .any(|v| v.drive_letter == Some(letter) && v.accessible && v.is_windows)
        {
            return None;
        }
        match self.source {
            Source::Live => Some(RmaCloneSource::LiveSystemC),
            Source::Partition(disk_number, drive_letter)
                if id == disk_number && !drive_letter.eq_ignore_ascii_case(&'C') =>
            {
                Some(RmaCloneSource::OfflinePartition {
                    drive_letter,
                    disk_number,
                })
            }
            _ => None,
        }
    }

    fn denial(&self, d: &Disk, disks: &[Disk], l: Lang) -> Option<&'static str> {
        let source = self.source_disk(disks);
        if let Some(why) = target_denial(d, source, self.mode.kind(), self.allow_internal) {
            if l == Lang::Zh {
                return Some(why);
            }
            return Some(if Some(d.disk_number) == source {
                "Source disk"
            } else if d.is_system_disk
                || d.is_boot_disk
                || d.has_pagefile
                || d.has_crashdump
                || d.protection_unknown
                || hosts(d, 'C')
            {
                "Protected system disk"
            } else if d.is_program_disk {
                "Running pc-diag from this disk"
            } else if d.is_offline || d.is_read_only {
                "Offline or read-only"
            } else if self.mode == Mode::Internal && !self.allow_internal {
                "Explicit internal permission required"
            } else {
                "Ineligible or unverified disk"
            });
        }
        if hosts(d, 'C') || self.source_letter().is_some_and(|letter| hosts(d, letter)) {
            return Some(l.t("系統或來源磁碟", "System or source disk"));
        }
        if drive_letter(&self.scratch).is_some_and(|letter| hosts(d, letter))
            || self.save_wim() && drive_letter(&self.output).is_some_and(|letter| hosts(d, letter))
        {
            return Some(l.t("暫存或映像輸出磁碟", "Scratch or image destination"));
        }
        None
    }
    fn target_disk<'a>(&self, disks: &'a [Disk]) -> Option<&'a Disk> {
        let n = self.target?;
        let mut matches = disks.iter().filter(|d| d.disk_number == n);
        let disk = matches.next()?;
        (matches.next().is_none() && self.denial(disk, disks, Lang::Zh).is_none()).then_some(disk)
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    form: Form,
    disks: Vec<Disk>,
    requested: bool,
    stale: bool,
    confirmation: String,
    confirmation_epoch: u64,
    pub progress: Option<Box<RmaCloneProgress>>,
    pub report: Option<Box<RmaCloneReport>>,
    log: VecDeque<String>,
    running_summary: String,
    pub elevation: Option<JoinHandle<io::Result<()>>>,
}

impl Panel {
    fn clear_confirmation(&mut self) {
        self.confirmation.clear();
        // Retire the previous TextEdit ID as well, so Undo cannot resurrect consent.
        self.confirmation_epoch = self.confirmation_epoch.wrapping_add(1);
    }
    fn changed(&mut self, before: &Form) {
        if self.form == *before {
            return;
        }
        if before.source != self.form.source
            || before.image != self.form.image
            || before.mode != self.form.mode
            || self.form.target_disk(&self.disks).is_none()
        {
            self.form.target = None;
        }
        self.clear_confirmation();
        self.report = None;
        self.log.clear();
        self.progress = None;
    }
    pub fn invalidate(&mut self) {
        self.form.target = None;
        self.form.allow_internal = false;
        self.clear_confirmation();
        self.stale = true;
    }
    pub fn leave(&mut self) {
        self.invalidate();
        self.requested = false;
    }
    pub fn devices_changed(&mut self, report: &diag_model::DevicesDriversReport) {
        if report.live_delta.as_ref().is_some_and(|delta| {
            delta
                .newly_connected_ids
                .iter()
                .chain(&delta.disconnected_ids)
                .chain(&delta.newly_problem_ids)
                .any(|id| {
                    let id = id.to_ascii_uppercase();
                    [
                        "USB\\",
                        "USBSTOR\\",
                        "SCSI\\",
                        "STORAGE\\",
                        "IDE\\",
                        "SD\\",
                        "NVME\\",
                    ]
                    .iter()
                    .any(|prefix| id.starts_with(prefix))
                })
        }) {
            self.invalidate();
        }
    }
    fn refresh(&mut self) {
        self.invalidate();
        self.requested = true;
        self.disks.clear();
    }
    pub fn inventory(&mut self, disks: Vec<Disk>) {
        self.invalidate();
        self.disks = disks;
        self.requested = true;
        self.stale = false;
        if matches!(self.form.source, Source::Partition(..)) {
            self.form.source = Source::Unset;
        }
    }
    pub fn picked(&mut self, kind: Picker, path: PathBuf) {
        let Some(path) = path.to_str() else { return };
        let before = self.form.clone();
        match kind {
            Picker::ScratchDir => self.form.scratch = path.into(),
            Picker::SaveWim => self.form.output = path.into(),
            Picker::SourceWim => {
                self.form.image = path.into();
                self.form.index = 1;
            }
        }
        self.changed(&before);
    }
    fn ready(&self, admin: bool, l: Lang) -> Result<(), &'static str> {
        let f = &self.form;
        if !admin {
            return Err(l.t("需要系統管理員權限", "Administrator access required"));
        }
        if self.stale || !self.requested {
            return Err(l.t("請重新整理磁碟清單", "Refresh the disk list"));
        }
        if f.source_request(&self.disks).is_none() {
            return Err(l.t(
                "請選擇可讀取的 Windows 分區或有效的映像路徑",
                "Choose a readable Windows volume or a valid image path",
            ));
        }
        if drive_letter(&f.scratch).is_none() {
            return Err(l.t("請選擇暫存資料夾", "Choose a scratch folder"));
        }
        if f.save_wim() && !wim_path(&f.output) {
            return Err(l.t("請指定新的 .wim 輸出檔", "Choose a new .wim output file"));
        }
        if f.mode != Mode::Capture {
            if f.mode == Mode::Internal && !f.allow_internal {
                return Err(l.t(
                    "請明確允許內置目標",
                    "Allow an internal destination explicitly",
                ));
            }
            let Some(t) = f.target_disk(&self.disks) else {
                return Err(l.t("請選擇可用目標磁碟", "Choose an eligible target disk"));
            };
            if !valid_label(f.label.trim()) {
                return Err(l.t("磁碟標籤格式無效", "Invalid volume label"));
            }
            if !matches_confirmation(t.disk_number, &self.confirmation) {
                return Err(l.t("確認碼不符", "Confirmation required"));
            }
        }
        Ok(())
    }
    fn request(&mut self, admin: bool, dry_run: bool) -> Option<RmaCloneRequest> {
        self.ready(admin, Lang::Zh).ok()?;
        let f = &self.form;
        let target = if f.mode == Mode::Capture {
            None
        } else {
            Some(f.target_disk(&self.disks)?.clone())
        };
        let req = RmaCloneRequest {
            source: f.source_request(&self.disks)?,
            target_mode: f.mode.kind(),
            confirmation: if target.is_some() {
                self.confirmation.trim().to_owned()
            } else {
                String::new()
            },
            target,
            dry_run,
            options: RmaCloneOptions {
                keep_wim_path: f.save_wim().then(|| f.output.trim().into()),
                scratch_dir: f.scratch.trim().into(),
                offline_internal_san_policy: f.mode == Mode::Usb && f.offline,
                restore_internal_san_policy: f.mode == Mode::Internal && f.restore,
                allow_internal_target: f.mode == Mode::Internal && f.allow_internal,
                sync_pc_diag_tools: f.mode != Mode::Capture && f.sync,
                volume_label: f.label.trim().into(),
            },
        };
        self.clear_confirmation();
        Some(req)
    }
    pub fn observe(&mut self, progress: Box<RmaCloneProgress>) {
        let line = progress.log_line.trim();
        if !line.is_empty() && self.log.back().is_none_or(|v| v != line) {
            if self.log.len() >= 256 {
                self.log.pop_front();
            }
            self.log.push_back(line.chars().take(1024).collect());
        }
        self.progress = Some(progress);
    }
    pub fn finish(&mut self, report: Box<RmaCloneReport>) {
        if report.target_modified {
            self.invalidate();
        }
        self.report = Some(report);
    }
}

pub(crate) fn dispatch(
    command: Command,
    s: &mut State,
    ctrl: &DiagController,
) -> io::Result<Option<(Job, TaskHandle)>> {
    if s.page != Page::Rma || s.busy() || s.updates.installing() {
        return Ok(None);
    }
    if matches!(command, Command::Run) && self_test_running(s) {
        s.rma.clear_confirmation();
        return Err(io::Error::other(s.lang.t(
            "請先在儲存裝置核對磁碟自檢已完成",
            "Verify that the disk self-test has finished in Storage",
        )));
    }
    let p = &mut s.rma;
    let job = match command {
        Command::Refresh => {
            p.refresh();
            (Job::RmaSetup, ctrl.list_rma_disks()?)
        }
        Command::Browse(kind) => {
            p.clear_confirmation();
            (Job::RmaSetup, ctrl.pick_rma_path(kind)?)
        }
        Command::Run | Command::Preflight => {
            let Some(req) = p.request(s.admin, matches!(command, Command::Preflight)) else {
                return Ok(None);
            };
            p.log.clear();
            p.progress = None;
            p.report = None;
            p.running_summary = if req.dry_run {
                format!(
                    "{} · {}",
                    s.lang.t("僅預檢，不寫入磁碟", "Preflight only, no writes"),
                    form::summary(p, s.lang)
                )
            } else {
                form::summary(p, s.lang)
            };
            (Job::Rma, ctrl.start_rma_clone(req)?)
        }
    };
    Ok(Some(job))
}
