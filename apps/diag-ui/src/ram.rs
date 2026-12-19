//! RAM is explicitly opt-in. Drawing this page does not query hardware,
//! allocate a test buffer or change the current kernel-sensor session.
mod results;
mod settings;
#[cfg(test)]
mod tests;

use crate::{
    state::{Action, Job, Lang, Page, State},
    theme::{self, AMBER, DATA_SERIES, GREEN, MUTED, RED, TEXT, TEXT_MUTED},
    views::{Cell, Row, line},
};
use diag_model::{
    CacheBypassMode as Cache, CpuSchedulingMode as Scheduling, ErrorReReadClass as Reread,
    ImportedMemtest86Report as External, RamPatternId as Pattern, RamProgress as Progress,
    RamSuitePreset as Suite, RamTestConfig as Config, RamTestReport as Report,
    RamTestResult as Outcome, SystemSnapshot,
};
use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Layout, Rect, RichText, ScrollArea, Sense,
    StrokeKind, Ui, pos2, vec2,
};
use std::sync::Arc;

#[derive(Default, PartialEq, Eq, Copy, Clone, Debug, Hash)]
enum Mode {
    #[default]
    Settings,
    Results,
    External,
}

#[derive(Default, PartialEq, Eq, Copy, Clone, Debug)]
enum Detail {
    #[default]
    Patterns,
    Errors,
    Sticks,
    Events,
}

#[derive(Default)]
pub(crate) struct Panel {
    pub config: Config,
    pub progress: Option<Box<Progress>>,
    pub report: Option<Arc<Report>>,
    pub imported: Option<Arc<External>>,
    mode: Mode,
    detail: Detail,
}

impl Panel {
    fn ready(&self) -> bool {
        self.config.validate().is_ok()
    }

    fn last(&self, running: bool) -> Mode {
        if running {
            return Mode::Results;
        }
        match self.mode {
            Mode::External if self.imported.is_some() => Mode::External,
            Mode::Results if self.report.is_some() => Mode::Results,
            _ => Mode::Settings,
        }
    }

    pub(crate) fn begin(&mut self) {
        self.progress = None;
        self.detail = Detail::Patterns;
    }
}

fn snapshot(s: &mut State, at: std::time::SystemTime) -> &mut SystemSnapshot {
    // The hardware snapshot can be unavailable or have failed earlier.
    // A memory-only snapshot is still eligible for the two global exports.
    let days = s.days.max(1);
    Arc::make_mut(
        s.snapshot
            .get_or_insert_with(|| Arc::new(SystemSnapshot::new(at.into(), days, None))),
    )
}

pub(crate) fn accept_report(s: &mut State, r: Arc<Report>) {
    let at = r.ended_at_utc.unwrap_or(r.started_at_utc);
    snapshot(s, at.into()).ram_test_report = Some((*r).clone());
    s.ram.progress = None;
    s.ram.detail = if !r.error_samples.is_empty() {
        Detail::Errors
    } else if r.result == Outcome::AbortedWatchdog {
        Detail::Events
    } else {
        Detail::Patterns
    };
    s.ram.report = Some(r);
    s.ram.mode = Mode::Results;
}

pub(crate) fn accept_import(s: &mut State, r: Arc<External>) {
    snapshot(s, r.imported_at_utc.into()).imported_memtest86 = Some((*r).clone());
    s.ram.imported = Some(r);
    s.ram.mode = Mode::External;
}

fn section(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(8., 5.);
        draw(ui);
    });
}

fn mono(s: impl Into<String>, color: Color32) -> RichText {
    RichText::new(s)
        .monospace()
        .color(color)
        .size(theme::DATA_SIZE)
}

fn heading(ui: &mut Ui, title: &str) {
    theme::section_label(ui, title);
}

fn value(v: Option<impl std::fmt::Display>) -> String {
    v.map_or_else(|| "—".to_owned(), |v| v.to_string())
}

fn elapsed(secs: f64) -> String {
    let secs = secs.max(0.) as u64;
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn schedule(l: Lang, s: Scheduling) -> &'static str {
    match s {
        Scheduling::AllCores => l.t("全核 · 自動", "All cores · Auto"),
        Scheduling::PCoresOnly => l.t("僅 P-Core", "P-cores only"),
        Scheduling::CustomCount(_) => l.t("自訂執行緒數", "Custom threads"),
    }
}
fn cache(l: Lang, mode: Cache) -> &'static str {
    match mode {
        Cache::Auto => l.t("自動 · NT + Flush", "Auto · NT + Flush"),
        Cache::FlushAll => l.t("嚴格全清 · FlushAll", "FlushAll · Strict"),
        Cache::Off => l.t("停用 · 僅對照", "Off · Control"),
    }
}

// A running pass can round to 100.0% long before its final readback or
// checkpoint. Reserve that value for actual completion.
fn live_percent(fraction: f32) -> String {
    if fraction.is_finite() {
        format!("{:.1}%", (fraction * 100.).clamp(0., 99.9))
    } else {
        "—".into()
    }
}

pub(crate) fn summary(l: Lang, p: &Progress) -> String {
    format!(
        "{}  ·  {} {}/{}  ·  {}  ·  {}",
        elapsed(p.elapsed_secs),
        l.t("輪次", "Pass"),
        p.pass,
        p.report.config.passes,
        p.pattern_id.as_str(),
        live_percent(p.fraction)
    )
}

fn toolbar(ui: &mut Ui, s: &mut State, running: bool, mode: Mode) {
    let l = s.lang;
    let available = !s.busy() && !s.updates.installing();
    let can_start = available && s.ram.ready() && s.sensors.pending.is_none();
    ui.horizontal(|ui| {
        theme::icon(ui, Page::Ram, MUTED);
        theme::title(ui, l.t("系統記憶體", "Memory test"));
        ui.label(mono("RAM", TEXT_MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if running {
                let label = if s.stopping {
                    l.t("正在停止", "Stopping")
                } else {
                    l.t("停止測試", "Stop test")
                };
                if ui
                    .add_enabled(
                        !s.stopping,
                        Button::new(RichText::new(label).color(RED)).min_size(vec2(106., 32.)),
                    )
                    .clicked()
                {
                    s.send(Action::StopRam);
                }
                return;
            }
            if mode == Mode::Settings {
                ui.add_enabled_ui(can_start, |ui| {
                    if theme::primary(ui, l.t("開始測試", "Start test")).clicked() {
                        s.send(Action::StartRam);
                    }
                });
            }
            ui.add_enabled_ui(available, |ui| {
                if ui
                    .add(
                        Button::new(l.t("匯入 MemTest86 XML", "Import MemTest86 XML"))
                            .min_size(vec2(0., 32.)),
                    )
                    .clicked()
                {
                    s.send(Action::ImportRam);
                }
                if mode == Mode::Results {
                    for (html, label) in [
                        (false, l.t("匯出 XML", "Export XML")),
                        (true, l.t("匯出 HTML", "Export HTML")),
                    ] {
                        if ui.add(Button::new(label).min_size(vec2(0., 32.))).clicked() {
                            s.send(Action::ExportRam { html });
                        }
                    }
                }
            });
        });
    });
    if !running && (s.ram.report.is_some() || s.ram.imported.is_some()) {
        ui.horizontal(|ui| {
            theme::tab_value(
                ui,
                &mut s.ram.mode,
                Mode::Settings,
                l.t("測試設定", "Settings"),
            );
            if s.ram.report.is_some() {
                theme::tab_value(
                    ui,
                    &mut s.ram.mode,
                    Mode::Results,
                    l.t("測試結果", "Results"),
                );
            }
            if s.ram.imported.is_some() {
                theme::tab_value(ui, &mut s.ram.mode, Mode::External, "MemTest86");
            }
        });
    }
}

pub fn show(ui: &mut Ui, s: &mut State) {
    let l = s.lang;
    let running = s.job == Some(Job::Ram);
    toolbar(ui, s, running, s.ram.last(running));
    ui.add_space(12.);
    let mode = s.ram.last(running);
    ScrollArea::vertical().id_salt(("ram",mode,running)).auto_shrink([false,false]).show(ui,|ui|{
        ui.set_width((ui.available_width()-8.).max(1.));
        ui.spacing_mut().item_spacing.y=theme::GROUP_GAP;
        match mode {
            Mode::Settings=>{
                let installed=s.snapshot.as_ref().and_then(|snap|snap.platform.as_ref()).map(|p|p.memory.total_capacity_bytes>>20).filter(|&n|n>0);
                let idle=!s.busy();
                ui.add_enabled_ui(idle,|ui|settings::show(ui,l,&mut s.ram.config,installed));
            }
            Mode::Results=>{
                if running {
                    if let Some(p)=s.ram.progress.as_deref(){
                        results::report(ui,l,&p.report,Some(p),&mut s.ram.detail);
                    }else{
                        ui.horizontal(|ui|{
                            ui.spinner();
                            theme::label(ui,l.t("正在準備記憶體與執行緒","Preparing memory and workers"));
                        });
                    }
                }else if let Some(r)=s.ram.report.as_deref(){
                    results::report(ui,l,r,None,&mut s.ram.detail);
                }
            }
            Mode::External=>{
                if let Some(r)=s.ram.imported.as_deref(){
                    results::external(ui,l,r);
                }
            }
        }
        theme::label(ui,l.t("DDR5 On-Die ECC 可在晶片內修正單位元錯誤。零錯誤只代表測試期間未觀察到錯位。","DDR5 on-die ECC can correct single-bit errors internally. Zero observed errors do not rule out weak cells."));
        ui.add_space(8.);
    });
}
