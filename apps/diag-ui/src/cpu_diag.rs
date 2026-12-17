//! CPU job controls only. Job creation, topology and all hardware access are external.
mod results;
mod settings;
#[cfg(test)]
mod tests;
use crate::{
    state::{Action, Job, Lang, State},
    theme::{self, AMBER, BLUE, BORDER, CARD, CONTROL, GREEN, MUTED, OUTLINE, RED, TEXT},
};
use diag_model::{
    CoreHealthVerdict as Verdict, CoreSelectionPreset as Selection, CpuDegradationConfig as Config,
    CpuDegradationProgress as Progress, CpuDegradationReport as Report, CpuTopologyMap as Map,
    DegradationPreset as Preset, FailurePolicy, MicrocodeAssessment, MicrocodeRiskLevel,
    PhysicalCoreInfo, ThreadAllocation, WorkloadKind as Kind, WorkloadStageConfig,
};
use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Layout, Rect, RichText, Sense, StrokeKind, Ui,
    pos2, vec2,
};

#[derive(Default)]
pub(crate) struct Panel {
    pub config: Config,
    pub loading: bool,
    pub info: Option<Box<(Map, MicrocodeAssessment)>>,
    pub stopping: bool,
    pub progress: Option<Box<Progress>>,
    pub report: Option<Box<Report>>,
    pub show_result: bool,
    pub folded: bool,
    pub previous_loops: Option<u32>,
}

impl Panel {
    pub fn ready(&self) -> bool {
        !self.loading
            && self.config.validate().is_ok()
            && self.info.as_ref().is_some_and(|pair| {
                let selected = self.config.selected(&pair.0);
                !selected.is_empty()
                    && (self.config.core_selection != Selection::CustomCores
                        || self.config.selected_core_indices.len() == selected.len())
            })
    }
}

pub(crate) fn summary(l: Lang, p: &Progress) -> String {
    format!(
        "{}  ·  {}  {}/{}",
        clock(p.elapsed_ms / 1000),
        workload(l, p.workload),
        p.loop_index,
        passes(p.report.config.loops)
    )
}

fn passes(n: Option<u32>) -> String {
    n.map_or_else(|| "∞".into(), |v| v.to_string())
}

fn clock(s: u64) -> String {
    if s >= 3600 {
        format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{:02}m {:02}s", s / 60, s % 60)
    }
}

fn workload(l: Lang, kind: Kind) -> &'static str {
    if l == Lang::En {
        return kind.label();
    }
    match kind {
        Kind::PerCoreBoostSweep => "單核高頻輪詢",
        Kind::ShaderWarmup => "遊戲著色器預編譯",
        Kind::ArchiveDecompression => "高壓縮比解壓縮",
        Kind::ParallelBuild => "並行程式碼編譯",
        Kind::HybridVideoEncode => "影音混合編碼",
        Kind::JitTlsBurst => "瀏覽器 JIT / 加密突發",
        Kind::WindowsSetupSimulation => kind.label(),
    }
}

fn stage_label(l: Lang, kind: Kind) -> String {
    let n = match kind {
        Kind::PerCoreBoostSweep => return workload(l, kind).into(),
        Kind::ShaderWarmup => 1,
        Kind::ArchiveDecompression => 2,
        Kind::ParallelBuild => 3,
        Kind::HybridVideoEncode => 4,
        Kind::JitTlsBurst => 5,
        Kind::WindowsSetupSimulation => {
            return l.t("6. 模擬安裝 Windows 部署", "6. Windows setup").into();
        }
    };
    format!("{n}. {}", workload(l, kind))
}

fn section(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    theme::card()
        .inner_margin(egui::Margin::symmetric(14, 11))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6., 6.);
            draw(ui);
        });
}

fn title(ui: &mut Ui, name: &str) {
    ui.label(RichText::new(name).size(15.).strong().color(TEXT));
}

fn mono(text: impl Into<String>, c: Color32) -> RichText {
    RichText::new(text).monospace().color(c).size(13.)
}

fn star(ui: &Ui, center: egui::Pos2, radius: f32) {
    let p = ui.painter();
    for i in 0..5 {
        let point = |k: usize| {
            let a = std::f32::consts::TAU * k as f32 / 5.;
            center + vec2(a.sin(), -a.cos()) * radius
        };
        p.line_segment([point(i), point(i + 2)], (1.5, AMBER));
    }
}

fn apic(ids: &[u32]) -> String {
    let s = ids
        .iter()
        .map(|&n| {
            if n == u32::MAX {
                "—".into()
            } else {
                n.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    if s.is_empty() { "—".into() } else { s }
}

fn label(map: &Map, c: &PhysicalCoreInfo) -> String {
    let index = map
        .cores
        .iter()
        .take_while(|v| v.core_index != c.core_index)
        .filter(|v| v.is_p_core == c.is_p_core)
        .count();
    format!("{}{index}", if c.is_p_core { "P" } else { "E" })
}

fn header(ui: &mut Ui, map: &Map, mc: &MicrocodeAssessment, l: Lang) {
    let n = map
        .cores
        .iter()
        .filter(|c| c.is_favored && c.is_p_core)
        .count();
    let favored = if n == 0 {
        l.t("未標示特挑核", "Favored N/A").into()
    } else {
        format!("{n} Favored")
    };
    let (note, tint) = match mc.risk_level {
        MicrocodeRiskLevel::HighRiskPre0x129 => (
            l.t("< 0x129 · 建議更新 BIOS", "< 0x129 · Update BIOS"),
            AMBER,
        ),
        MicrocodeRiskLevel::Mitigated => (l.t("已涵蓋 0x129", "≥ 0x129"), GREEN),
        MicrocodeRiskLevel::NotApplicable => (l.t("門檻不適用", "Threshold N/A"), MUTED),
        MicrocodeRiskLevel::Unknown => (l.t("未確認", "Unknown"), MUTED),
    };
    section(ui, |ui| {
        ui.horizontal(|ui| {
            theme::icon(ui, crate::state::Page::CpuDiag, BLUE);
            let width = (ui.available_width() - 326.).max(220.);
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 2.;
                ui.add(
                    egui::Label::new(
                        RichText::new(&map.processor_name)
                            .strong()
                            .size(16.)
                            .color(TEXT),
                    )
                    .truncate(),
                )
                .on_hover_text(&map.processor_name);
                let text = format!(
                    "{}P + {}E   ·   {}T   ·   {favored}   ·   CPUID {}",
                    map.p_core_count, map.e_core_count, map.logical_count, map.cpuid_signature
                );
                ui.add(egui::Label::new(mono(&text, MUTED)).truncate())
                    .on_hover_text(text);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                theme::badge(
                    ui,
                    &format!("Microcode {}  ·  {note}", mc.revision_hex),
                    tint,
                )
                .on_hover_text(&mc.spec_note);
            });
        });
    });
}

pub fn show(ui: &mut Ui, s: &mut State) {
    let l = s.lang;
    let running = s.job == Some(Job::CpuDiag);
    let can_start = !s.busy() && s.cpu.ready() && s.sensors.pending.is_none();
    let cpu = &mut s.cpu;
    let result = running || (cpu.show_result && cpu.report.is_some());
    ui.horizontal(|ui| {
        theme::title(ui, l.t("CPU 縮缸檢測", "CPU stability"));
        if !running && cpu.report.is_some() {
            ui.add_space(6.);
            ui.selectable_value(&mut cpu.show_result, false, l.t("檢測設定", "Settings"));
            ui.selectable_value(&mut cpu.show_result, true, l.t("上次結果", "Last result"));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if running {
                let caption = if cpu.stopping {
                    l.t("正在停止", "Stopping")
                } else {
                    l.t("停止檢測", "Stop")
                };
                let b = Button::new(RichText::new(caption).color(RED).strong())
                    .fill(RED.gamma_multiply(0.09))
                    .stroke((1., RED.gamma_multiply(0.5)))
                    .min_size(vec2(115., 34.));
                if ui.add_enabled(!cpu.stopping, b).clicked() {
                    s.actions.push(Action::StopCpu);
                }
                if let Some(p) = &cpu.progress {
                    ui.label(mono(clock(p.elapsed_ms / 1000), BLUE));
                }
            } else if result {
                if ui.button(l.t("返回設定", "Configure")).clicked() {
                    cpu.show_result = false;
                }
            } else if let Some(info) = &cpu.info {
                ui.add_enabled_ui(can_start, |ui| {
                    if theme::primary(ui, l.t("開始檢測", "Start test")).clicked() {
                        s.actions.push(Action::StartCpu);
                    }
                });
                let seconds = cpu.config.estimate_secs(&info.0);
                let eta = if !cpu.ready() {
                    "—".into()
                } else if cpu.config.loops.is_none() {
                    l.t("持續循環", "Continuous").into()
                } else {
                    clock(seconds)
                };
                ui.label(RichText::new(eta).monospace().size(16.).color(BLUE));
                theme::label(ui, l.t("預估總耗時", "Estimate"));
            }
        });
    });
    ui.add_space(3.);
    egui::ScrollArea::vertical()
        .id_salt(("cpu.page", result))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if result {
                let p = cpu.progress.as_deref();
                if let Some(r) = if running {
                    p.map(|p| &p.report)
                } else {
                    cpu.report.as_deref()
                } {
                    header(ui, &r.topology, &r.microcode, l);
                    results::show(ui, r, p, l);
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        theme::label(
                            ui,
                            l.t(
                                "核對處理器及綁定核心",
                                "Checking processor and core affinity",
                            ),
                        );
                    });
                }
                return;
            }
            let Some(info) = cpu.info.as_deref() else {
                ui.horizontal(|ui| {
                    if cpu.loading {
                        ui.spinner();
                        theme::label(ui, l.t("讀取 CPU 拓撲", "Reading CPU topology"));
                    } else if ui
                        .button(l.t("重新讀取 CPU 拓撲", "Retry topology"))
                        .clicked()
                    {
                        s.actions.push(Action::LoadTopology);
                    }
                });
                return;
            };
            header(ui, &info.0, &info.1, l);
            let active = s
                .sensors
                .reading()
                .and_then(|r| r.cpu_package_temp_c)
                .is_some();
            let note = if active {
                l.t(
                    "不穩定的系統可能當機。測試結果只反映本次負載。",
                    "An unstable PC may crash. Results apply only to the tested workload.",
                )
            } else {
                l.t(
                    "不穩定的系統可能當機。未取得封裝溫度，無法按溫度停機。",
                    "An unstable PC may crash. No temperature cutoff without a package reading.",
                )
            };
            ui.horizontal(|ui| {
                let warning = ui.allocate_space(vec2(16., 16.)).1;
                theme::glyph(ui.painter(), warning, theme::Glyph::Warning, AMBER);
                ui.label(
                    RichText::new(note)
                        .size(13.)
                        .color(if active { MUTED } else { AMBER }),
                );
            });
            settings::show(
                ui,
                &info.0,
                &mut cpu.config,
                &mut cpu.folded,
                &mut cpu.previous_loops,
                l,
            );
        });
}
