//! Immutable map revisions are reduced on change. Only the visible rows of
//! the physical grid are painted. Both views use zero-based physical cells.
mod grid;
mod sidebar;
mod stats;
#[cfg(test)]
mod tests;

use super::{fitted, milliseconds, subheading, value};
use crate::{
    state::{Action, Job, Lang, State},
    theme::{self, AMBER, MUTED, RED, TEXT},
};
use diag_core::{SurfaceBucket, SurfaceCell, SurfaceMap, thresholds, worst_case_pool};
use diag_model::{CellGrade, ScanMode, ScanStatus};
use eframe::egui::{self, Align, Align2, Color32, FontId, Layout, Rect, Sense, Ui, pos2, vec2};

fn mode_name(mode: ScanMode, l: Lang) -> &'static str {
    match mode {
        ScanMode::Full => l.t("全部磁區", "Full"),
        ScanMode::AllocatedOnly => l.t("僅已分配", "Allocated only"),
    }
}

fn controls(ui: &mut Ui, s: &mut State, selected: bool) {
    let l = s.lang;
    let scanning = s.job == Some(Job::Scan);
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!s.busy() && selected, |ui| {
            egui::ComboBox::from_id_salt("surface-mode")
                .width(130.)
                .selected_text(mode_name(s.mode, l))
                .show_ui(ui, |ui| {
                    for mode in [ScanMode::Full, ScanMode::AllocatedOnly] {
                        ui.selectable_value(&mut s.mode, mode, mode_name(mode, l));
                    }
                });
        });
        ui.add_enabled_ui(!s.busy() && selected, |ui| {
            if theme::primary(ui, l.t("開始掃描", "Start scan")).clicked() {
                s.send(Action::StartScan { resume: false });
            }
        });
        if ui
            .add_enabled(
                scanning && !s.paused,
                egui::Button::new(l.t("暫停", "Pause")),
            )
            .clicked()
        {
            s.send(Action::PauseScan);
        }
        if ui
            .add_enabled(
                selected && (!s.busy() || (scanning && s.paused)),
                egui::Button::new(l.t("繼續", "Resume")),
            )
            .clicked()
        {
            s.send(Action::StartScan { resume: true });
        }
        if ui
            .add_enabled(
                scanning,
                egui::Button::new(egui::RichText::new(l.t("停止", "Stop")).color(RED)),
            )
            .clicked()
        {
            s.send(Action::StopScan);
        }
        if ui
            .add_enabled(!s.busy(), egui::Button::new(l.t("載入 .bin", "Load .bin")))
            .clicked()
        {
            s.send(Action::PickScan);
        }
    });
}

fn scan_state(map: &SurfaceMap, l: Lang, active: bool, paused: bool) -> (&'static str, Color32) {
    if active && paused {
        return (l.t("已暫停", "Paused"), AMBER);
    }
    if active && map.cooling {
        return (l.t("冷卻中", "Cooling"), AMBER);
    }
    match map.status {
        ScanStatus::Complete => (l.t("已完成", "Complete"), MUTED),
        ScanStatus::Interrupted => (l.t("已中斷", "Interrupted"), AMBER),
        _ if !active => (l.t("檢查點", "Checkpoint"), MUTED),
        ScanStatus::Scanning => (l.t("掃描中", "Scanning"), TEXT),
        ScanStatus::Verifying => (l.t("複驗中", "Verifying"), TEXT),
    }
}

const LIST_LIMIT: usize = 500;

fn color(g: CellGrade) -> Color32 {
    use CellGrade::*;
    match g {
        Unscanned => theme::charts::UNSCANNED,
        SkippedUnallocated => theme::charts::UNALLOCATED,
        Excellent => theme::charts::EXCELLENT,
        Good => theme::charts::GOOD,
        Normal => theme::charts::NORMAL,
        Poor => theme::charts::POOR,
        Severe => theme::charts::SEVERE,
        Damaged => theme::charts::DAMAGED,
        Suspect => theme::charts::SUSPECT,
    }
}
fn name(l: Lang, g: CellGrade) -> &'static str {
    use CellGrade::*;
    match g {
        Unscanned => l.t("未掃描", "Unscanned"),
        SkippedUnallocated => l.t("未分配", "Skipped"),
        Excellent => l.t("優異", "Excellent"),
        Good => l.t("良好", "Good"),
        Normal => l.t("正常", "Normal"),
        Poor => l.t("緩慢", "Poor"),
        Severe => l.t("極慢", "Severe"),
        Damaged => l.t("損壞", "Damaged"),
        Suspect => l.t("待複驗", "Pending"),
    }
}

// Legacy checkpoints may contain Normal solely due to relative timing.
// Keep recorded evidence unchanged and never reinterpret a failed read.
fn display_grade(c: &SurfaceCell, healthy_ms: f64) -> CellGrade {
    if c.grade == CellGrade::Normal
        && c.max_read_ms
            .is_some_and(|ms| (0.0..healthy_ms).contains(&ms))
    {
        CellGrade::Good
    } else {
        c.grade
    }
}

#[derive(Default)]
struct Index {
    version: Option<u64>,
    counts: [usize; 9],
    abnormal: Vec<usize>,
    pending: Option<usize>,
    overview: Vec<SurfaceBucket>,
    fit: Vec<SurfaceBucket>,
}

impl Index {
    fn sync(&mut self, map: &SurfaceMap, fit: usize, miniature: usize) {
        let healthy_ms = thresholds(map.media_kind)[0];
        let sample = |c: &SurfaceCell| (display_grade(c, healthy_ms), c.max_read_ms);
        let changed = self.version != Some(map.map_version);
        if changed {
            self.version = Some(map.map_version);
            self.counts.fill(0);
            self.abnormal.clear();
            self.pending = None;
            for (i, c) in map.cells.iter().enumerate() {
                let grade = display_grade(c, healthy_ms);
                self.counts[grade as usize] += 1;
                if grade == CellGrade::Suspect && self.pending.is_none() {
                    self.pending = Some(i);
                }
            }
            // Apply the display cap after prioritizing confirmed damage. The
            // time-only legacy correction never changes these three grades.
            // Keep LBA order within grades, with no whole-disk sort or copy.
            for grade in [CellGrade::Damaged, CellGrade::Severe, CellGrade::Poor] {
                let take = self.counts[grade as usize].min(LIST_LIMIT - self.abnormal.len());
                if take != 0 {
                    self.abnormal.extend(
                        map.cells
                            .iter()
                            .enumerate()
                            .filter_map(|(i, c)| (c.grade == grade).then_some(i))
                            .take(take),
                    );
                }
            }
            self.fit.clear();
        }
        if changed || self.overview.len() != miniature.min(map.cells.len()) {
            self.overview = worst_case_pool(&map.cells, miniature, sample);
        }
        if fit > 0 && self.fit.len() != fit.min(map.cells.len()) {
            self.fit = worst_case_pool(&map.cells, fit, sample);
        }
    }
    fn abnormal_count(&self) -> usize {
        [CellGrade::Poor, CellGrade::Severe, CellGrade::Damaged]
            .iter()
            .map(|&g| self.counts[g as usize])
            .sum()
    }
    fn head(&self, m: &SurfaceMap) -> Option<usize> {
        if m.status == ScanStatus::Verifying && self.pending.is_some() {
            return self.pending;
        }
        let cell_bytes = m
            .cells
            .first()?
            .last_lba
            .saturating_add(1)
            .saturating_mul(u64::from(m.sector_size.unwrap_or(1)))
            .max(1);
        let byte = m.bytes_processed.checked_sub(1)?;
        Some((byte / cell_bytes).min((m.cells.len() - 1) as u64) as usize)
    }
}

#[derive(Default)]
pub(super) struct SurfaceTexture {
    index: Index,
    view: grid::View,
    rate: stats::Rate,
    source: Option<(u32, u64, ScanMode)>,
}

impl SurfaceTexture {
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn set_raw_for_probe(&mut self) {
        self.view.raw = true;
        self.view.follow = true;
    }

    fn bind(&mut self, map: &SurfaceMap) {
        let source = (map.drive_index, map.bytes_total, map.mode);
        if self.source.is_some_and(|old| old != source) {
            *self = Self::default();
        }
        self.source = Some(source);
    }

    fn show(&mut self, ui: &mut Ui, m: &SurfaceMap, l: Lang, active: bool) {
        self.view.toolbar(ui, l);
        let width = ui.available_width();
        let side = (width * 0.25).clamp(252., 280.);
        let left = (width - side - ui.spacing().item_spacing.x).max(1.);
        let size = grid::Geometry::new(left, self.view.size, ui.ctx().content_rect().height());
        self.index.sync(
            m,
            if self.view.raw {
                0
            } else {
                size.columns * size.rows
            },
            (left.round() as usize).clamp(400, 600),
        );
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(left, size.height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(left);
                    self.view.show(ui, m, &self.index, l, size, active);
                },
            );
            ui.allocate_ui_with_layout(
                vec2(side, size.height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(side);
                    sidebar::show(ui, m, &self.index, &mut self.view, l, size.height());
                },
            );
        });
    }
}

pub(super) fn scan_panel(ui: &mut Ui, s: &mut State, texture: &mut SurfaceTexture, selected: bool) {
    let l = s.lang;
    let surface = s.surface.clone();
    let map = surface.as_deref().filter(|m| {
        Some(m.drive_index) == s.drive || (s.drive.is_none() && m.drive_index == u32::MAX)
    });
    let active = s.job == Some(Job::Scan);
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            subheading(ui, l.t("表面掃描", "Surface scan"));
            if s.job == Some(Job::Benchmark) {
                theme::badge(ui, l.t("速度測試進行中", "Benchmark running"), MUTED);
            }
            if let Some(m) = map {
                let (label, tint) = scan_state(m, l, active, s.paused);
                theme::badge(ui, label, tint);
                theme::label(ui, &m.model);
                theme::mono(
                    ui,
                    &format!(
                        "{}   ·   {} {}",
                        mode_name(m.mode, l),
                        m.cells.len(),
                        l.t("格", "cells")
                    ),
                );
            }
        });
        theme::divider(ui);
        controls(ui, s, selected);
        let Some(m) = map.filter(|m| !m.cells.is_empty()) else {
            texture.rate = stats::Rate::default();
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 68.), Sense::hover());
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                l.t("尚無掃描資料", "No scan data"),
                FontId::proportional(theme::SECTION_SIZE),
                MUTED,
            );
            return;
        };
        texture.bind(m);
        stats::show(ui, m, &mut texture.rate, l, active, s.paused);
        texture.show(ui, m, l, active && !s.paused && !m.cooling);
    });
}
