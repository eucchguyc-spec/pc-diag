//! Opt-in DX12 workload. The inventory is read on first visit, never at startup.
//! UI selections are local to this process and keyed by adapter identity.
mod results;
mod settings;
#[cfg(test)]
mod tests;

use crate::{
    state::{Action, Job, Lang, Page, State},
    theme::{self, AMBER, MUTED, RED},
};
use diag_core::{DiagController, DiagEvent, Export, TaskHandle};
use diag_model::{
    AiGpuConfig as Config, AiGpuDevice as Device, AiGpuMode as Mode, AiGpuReport as Report,
    PcieLinkInfo, TestCompletionVerdict as Verdict,
};
use eframe::egui::{self, Align, Button, Layout, RichText, ScrollArea, Ui, vec2};
use std::{collections::HashSet, io, sync::Arc, thread::JoinHandle};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    #[default]
    Monitor,
    Matrix,
    Events,
}

#[derive(Default)]
pub(crate) struct Panel {
    pub config: Config,
    pub progress: Option<Box<Report>>,
    pub report: Option<Arc<Report>>,
    inventory: Vec<Device>,
    loaded: bool,
    probe: Option<JoinHandle<Result<Vec<Device>, String>>>,
    probe_error: Option<String>,
    selected: HashSet<String>,
    tab: Tab,
    dirty: bool,
    saving: Option<TaskHandle>,
    temporary: bool,
}

impl Panel {
    pub fn needs_probe(&self) -> bool {
        !self.loaded && self.probe.is_none()
    }

    pub fn probe(&mut self) -> io::Result<()> {
        if self.probe.is_none() {
            self.probe = Some(
                std::thread::Builder::new()
                    .name("ai-gpu-inventory".into())
                    .spawn(diag_core::ai_gpu::list)?,
            );
        }
        Ok(())
    }

    fn inventory(&mut self, devices: Vec<Device>) {
        if self.loaded {
            self.selected
                .retain(|id| devices.iter().any(|d| &d.luid == id));
        } else {
            self.selected = devices
                .iter()
                .filter(|d| d.discrete)
                .map(|d| d.luid.clone())
                .collect();
        }
        self.inventory = devices;
        self.loaded = true;
        self.probe_error = None;
    }

    pub fn writing(&self) -> bool {
        self.saving.is_some()
    }

    pub fn pending(&self) -> bool {
        self.probe.is_some() || self.dirty || self.writing()
    }

    /// Save only the latest edit. Serialize with the desktop's UI preference
    /// writer, and never join a running probe or writer on the renderer.
    pub fn poll(
        &mut self,
        ctrl: &DiagController,
        allow_save: bool,
        writer_available: bool,
    ) -> bool {
        let mut repaint = false;
        if self.probe.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(worker) = self.probe.take()
        {
            repaint = true;
            match worker
                .join()
                .unwrap_or_else(|_| Err("AI GPU · DXGI inventory failed".into()))
            {
                Ok(devices) => self.inventory(devices),
                Err(error) => self.probe_error = Some(error),
            }
        }
        if self.saving.as_ref().is_some_and(TaskHandle::is_finished)
            && let Some(task) = self.saving.take()
        {
            self.temporary = task
                .events
                .try_iter()
                .any(|e| matches!(e, DiagEvent::Failed(_)));
            repaint = true;
        }
        if self.dirty && self.saving.is_none() && writer_available {
            self.dirty = false;
            if allow_save && let Ok(task) = ctrl.save_ai_gpu(&self.config) {
                self.saving = Some(task);
            } else {
                self.temporary = true;
                repaint = true;
            }
        }
        repaint
    }

    fn can_start(&self, mode: Mode) -> bool {
        self.probe.is_none()
            && self.probe_error.is_none()
            && !self.selected.is_empty()
            && (!multi(mode) || self.selected.len() >= 2)
    }

    pub fn request(&self, matrix_only: bool) -> Option<(Config, Vec<Device>)> {
        let mut config = self.config.clone();
        if matrix_only {
            config.mode = Mode::PcieMatrixOnly;
        }
        if !self.can_start(config.mode) {
            return None;
        }
        // Preserve the order on screen. Never derive the pipeline order
        // from the order in which the hash set happens to be iterated.
        let devices = self
            .inventory
            .iter()
            .filter(|d| self.selected.contains(&d.luid))
            .cloned()
            .collect::<Vec<_>>();
        (devices.len() == self.selected.len()).then_some((config, devices))
    }

    pub fn begin(&mut self, mode: Mode) {
        self.report = None;
        self.progress = None;
        self.tab = if mode == Mode::PcieMatrixOnly {
            Tab::Matrix
        } else {
            Tab::Monitor
        };
    }

    pub fn finish(&mut self, report: Arc<Report>) {
        self.progress = None;
        if matches!(
            report.verdict,
            Some(Verdict::AbortedByGuard | Verdict::Failed)
        ) && !report.events.is_empty()
        {
            self.tab = Tab::Events;
        }
        self.report = Some(report);
    }

    pub fn fraction(&self) -> Option<f64> {
        let p = self.progress.as_deref()?;
        (p.config.mode != Mode::PcieMatrixOnly
            && p.config.duration_secs != 0
            && p.compute_secs > 0.)
            .then(|| p.compute_secs / p.config.duration_secs as f64)
    }
}

fn multi(mode: Mode) -> bool {
    matches!(mode, Mode::MultiGpuPipeline | Mode::MultiGpuSyncBurst)
}

fn mode_name(l: Lang, mode: Mode) -> &'static str {
    match mode {
        Mode::SingleOrIndependent => l.t("單卡/獨立推論", "Independent"),
        Mode::MultiGpuPipeline => l.t("多卡 Pipeline", "Pipeline"),
        Mode::MultiGpuSyncBurst => l.t("多卡同步爆發", "Sync burst"),
        Mode::PcieMatrixOnly => l.t("僅測 PCIe 矩陣", "PCIe matrix only"),
    }
}

fn link(info: &PcieLinkInfo) -> String {
    match (info.current_gen, info.current_width) {
        (Some(g), Some(w)) => format!("Gen{g} x{w}"),
        (Some(g), None) => format!("Gen{g}"),
        (None, Some(w)) => format!("x{w}"),
        _ => "—".into(),
    }
}

fn elapsed(seconds: f64) -> String {
    let n = seconds as u64;
    format!("{:02}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
}

fn precision(l: Lang, device: &Device) -> &'static str {
    if !device.fp16 || device.precision == "FP32" {
        l.t("FP16(模擬) · FP32", "FP16 (emulated) · FP32")
    } else {
        match device.precision.as_str() {
            "Native FP16" => l.t("原生 FP16", "Native FP16"),
            "min16float" => l.t("min16float · 最低 16 位", "min16float · minimum 16 bits"),
            _ => "FP16",
        }
    }
}

fn adapter_name(d: &Device) -> String {
    let clean = d.name.replace(char::is_control, " ");
    if let Some((end, _)) = clean.char_indices().nth(46) {
        format!("{}…", &clean[..end])
    } else {
        clean
    }
}

pub fn summary(report: &Report) -> String {
    format!(
        "{}  ·  {}  ·  {} GPU",
        elapsed(report.elapsed_secs),
        report.status,
        report.gpus.len()
    )
}

fn toolbar(ui: &mut Ui, s: &mut State, running: bool) {
    let l = s.lang;
    let idle = !s.busy() && !s.updates.installing();
    let ready = idle && s.sensors.pending.is_none();
    ui.horizontal(|ui| {
        theme::icon(ui, Page::AiGpu, MUTED);
        theme::title(ui, l.t("Local AI 顯卡測試", "Local AI GPU test"));
        theme::label(ui, "DX12");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if running {
                let title = if s.stopping {
                    l.t("正在停止", "Stopping")
                } else {
                    l.t("停止", "Stop")
                };
                if ui
                    .add_enabled(!s.stopping, Button::new(title).min_size(vec2(84., 30.)))
                    .clicked()
                {
                    s.send(Action::StopAiGpu);
                }
                if let Some(p) = s.ai_gpu.progress.as_deref() {
                    theme::mono(ui, &elapsed(p.elapsed_secs));
                }
                return;
            }
            ui.add_enabled_ui(ready && s.ai_gpu.can_start(s.ai_gpu.config.mode), |ui| {
                if theme::primary(ui, l.t("開始測試", "Start test")).clicked() {
                    s.send(Action::StartAiGpu { matrix_only: false });
                }
            });
            if s.ai_gpu.config.mode != Mode::PcieMatrixOnly
                && ui
                    .add_enabled(
                        ready && s.ai_gpu.can_start(Mode::PcieMatrixOnly),
                        Button::new(l.t("先跑 PCIe 矩陣", "Run PCIe matrix")),
                    )
                    .clicked()
            {
                s.send(Action::StartAiGpu { matrix_only: true });
            }
            if s.ai_gpu.report.is_some() {
                ui.add_enabled_ui(idle, |ui| {
                    if ui
                        .button("MD")
                        .on_hover_text(l.t("匯出 Markdown 報告", "Export Markdown report"))
                        .clicked()
                    {
                        s.send(Action::ExportAiGpu(Export::Markdown));
                    }
                    if ui
                        .button("JSON")
                        .on_hover_text(l.t("匯出 JSON 報告", "Export JSON report"))
                        .clicked()
                    {
                        s.send(Action::ExportAiGpu(Export::Json));
                    }
                    theme::label(ui, l.t("匯出報告", "Export"));
                });
            }
        });
    });
}

pub fn show(ui: &mut Ui, s: &mut State) {
    let running = s.job == Some(Job::AiGpu);
    toolbar(ui, s, running);
    let l = s.lang;
    ui.add_space(8.);
    ScrollArea::vertical()
        .id_salt(("ai-gpu", running, s.ai_gpu.report.is_some()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 8.).max(1.));
            if !running && let Some(report) = &s.ai_gpu.report {
                // On return via the completion modal the result must be
                // immediately visible, even on the shortest desktop window.
                results::show(ui, l, report, &mut s.ai_gpu.tab);
                theme::group_gap(ui);
                theme::divider(ui);
                theme::section_label(ui, l.t("下一次測試設定", "Next test"));
            }
            if !running {
                ui.add_enabled_ui(!s.updates.installing(), |ui| {
                    settings::show(ui, s);
                });
                if s.ai_gpu.temporary {
                    theme::notice(
                        ui,
                        AMBER,
                        l.t(
                            "未能寫入 config.toml，設定僅此工作階段生效。",
                            "Could not write config.toml. Changes apply to this session only.",
                        ),
                    );
                }
                theme::group_gap(ui);
            }
            let panel = &mut s.ai_gpu;
            if running && let Some(report) = panel.progress.as_deref() {
                results::show(ui, l, report, &mut panel.tab);
            } else if running {
                ui.horizontal(|ui| {
                    ui.spinner();
                    theme::label(ui, l.t("準備 DX12 資源", "Preparing DX12 resources"));
                });
            } else if panel.report.is_none() {
                results::tabs(ui, l, &mut panel.tab, None);
                ui.add_space(5.);
                match panel.tab {
                    Tab::Monitor => settings::preview(ui, l, panel),
                    Tab::Matrix => theme::label(ui, l.t("尚無矩陣數據", "No matrix data yet")),
                    Tab::Events => theme::label(ui, l.t("尚無測試紀錄", "No test events yet")),
                }
            }
            ui.add_space(12.);
        });
}
