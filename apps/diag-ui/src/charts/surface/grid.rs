use super::*;
use egui::{Mesh, Pos2, Shape, StrokeKind};
use std::ops::Range;
use std::time::Duration;

const CURSOR: Color32 = theme::charts::SCAN_HEAD;
const GAP: f32 = 2.;
const MINI_HEIGHT: f32 = 22.;
const GUTTER: f32 = 8.;
const SCROLLBAR: f32 = 12.;

#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub columns: usize,
    pub rows: usize,
    pitch: f32,
}

impl Geometry {
    pub fn new(width: f32, side: f32, screen_height: f32) -> Self {
        let pitch = side + GAP;
        Self {
            columns: ((width + GAP) / pitch).floor().max(1.) as usize,
            rows: ((screen_height * 0.49).clamp(396., 574.) / pitch).floor() as usize,
            pitch,
        }
    }
    fn body(self) -> f32 {
        self.rows as f32 * self.pitch - GAP
    }
    pub fn height(self) -> f32 {
        self.body() + MINI_HEIGHT + GUTTER
    }
}

#[derive(Clone, PartialEq)]
struct Key {
    version: u64,
    raw: bool,
    range: Range<usize>,
    columns: usize,
    rect: Rect,
    pitch: f32,
    filter: u16,
}

impl Key {
    fn cell_rect(&self, i: usize) -> Rect {
        let local = i - self.range.start;
        let origin = self.rect.min
            + vec2((local % self.columns) as f32, (local / self.columns) as f32) * self.pitch;
        Rect::from_min_size(origin, egui::Vec2::splat(self.pitch - GAP))
    }
    fn hit(&self, pos: Pos2) -> Option<usize> {
        if !self.rect.contains(pos) {
            return None;
        }
        let delta = pos - self.rect.min;
        let col = (delta.x / self.pitch) as usize;
        let row = (delta.y / self.pitch) as usize;
        let i = self.range.start + row * self.columns + col;
        (col < self.columns && self.range.contains(&i) && self.cell_rect(i).contains(pos))
            .then_some(i)
    }
}

/// The fixed-size quarter arcs have one intermediate vertex at 45°. Batch
/// every visible tile into a single mesh, retaining it across cursor repaints.
fn rounded(mesh: &mut Mesh, r: Rect, fill: Color32) {
    let a = r.min;
    let b = r.max;
    let k = 2. - std::f32::consts::SQRT_2;
    let start = mesh.vertices.len() as u32;
    for pt in [
        pos2(a.x + 2., a.y),
        pos2(b.x - 2., a.y),
        pos2(b.x - k, a.y + k),
        pos2(b.x, a.y + 2.),
        pos2(b.x, b.y - 2.),
        pos2(b.x - k, b.y - k),
        pos2(b.x - 2., b.y),
        pos2(a.x + 2., b.y),
        pos2(a.x + k, b.y - k),
        pos2(a.x, b.y - 2.),
        pos2(a.x, a.y + 2.),
        pos2(a.x + k, a.y + k),
    ] {
        mesh.colored_vertex(pt, fill);
    }
    for i in 1..11 {
        mesh.add_triangle(start, start + i, start + i + 1);
    }
}

fn filtered(filter: u16, grade: CellGrade, fill: Color32) -> Color32 {
    if filter == 0 || filter & (1 << grade as u8) != 0 {
        fill
    } else {
        fill.gamma_multiply(0.18)
    }
}

fn mesh_for(key: &Key, m: &SurfaceMap, fit: &[SurfaceBucket]) -> Shape {
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(12 * key.range.len());
    mesh.reserve_triangles(10 * key.range.len());
    let healthy = thresholds(m.media_kind)[0];
    for i in key.range.clone() {
        let grade = if key.raw {
            display_grade(&m.cells[i], healthy)
        } else {
            fit[i].grade
        };
        let rect = key.cell_rect(i);
        let tint = |c| filtered(key.filter, grade, c);
        if grade == CellGrade::Damaged {
            rounded(&mut mesh, rect, tint(theme::charts::DAMAGED_EDGE));
            rounded(&mut mesh, rect.shrink(0.9), tint(color(grade)));
        } else {
            rounded(&mut mesh, rect, tint(color(grade)));
            if grade == CellGrade::SkippedUnallocated {
                mesh.add_colored_rect(
                    Rect::from_center_size(rect.center(), vec2(1.5, 1.5)),
                    tint(theme::charts::UNALLOCATED_MARK),
                );
            }
        }
    }
    Shape::mesh(mesh)
}

pub(super) struct View {
    pub size: f32,
    pub raw: bool,
    pub follow: bool,
    pub filter: u16,
    offset: f32,
    jump: Option<usize>,
    flash: Option<(usize, f64)>,
    mesh: Option<(Key, Shape)>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            size: 12.,
            raw: false,
            follow: true,
            filter: 0,
            offset: 0.,
            jump: None,
            flash: None,
            mesh: None,
        }
    }
}

impl View {
    pub fn toolbar(&mut self, ui: &mut Ui, l: Lang) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            theme::tab_value(ui, &mut self.raw, false, l.t("全盤大方格", "Fit all"));
            theme::tab_value(ui, &mut self.raw, true, l.t("1:1 原始格", "1:1 cells"));
            ui.add_space(theme::GROUP_GAP);
            for (size, label) in [(8., "S  8px"), (12., "M  12px"), (16., "L  16px")] {
                theme::tab_value(ui, &mut self.size, size, label);
            }
            if self.raw {
                ui.add_space(theme::GROUP_GAP);
                ui.checkbox(&mut self.follow, l.t("跟隨掃描頭", "Follow head"));
                if !self.follow && ui.button(l.t("回到掃描頭", "Back to head")).clicked() {
                    self.follow = true;
                }
            }
        });
    }

    pub fn locate(&mut self, cell: usize, ui: &Ui) {
        self.raw = true;
        self.follow = false;
        self.jump = Some(cell);
        self.flash = Some((cell, ui.input(|i| i.time)));
        ui.ctx().request_repaint();
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        m: &SurfaceMap,
        index: &Index,
        l: Lang,
        size: Geometry,
        active: bool,
    ) {
        ui.spacing_mut().item_spacing.y = GUTTER;
        let width = ui.available_width();
        let (bar, response) =
            ui.allocate_exact_size(vec2(width, MINI_HEIGHT), Sense::click_and_drag());
        let head = index.head(m);
        if (response.is_pointer_button_down_on() || response.clicked())
            && let Some(p) = response.interact_pointer_pos()
        {
            let ratio = ((p.x - bar.left()) / bar.width()).clamp(0., 1.);
            self.locate(
                ((ratio * m.cells.len() as f32) as usize).min(m.cells.len() - 1),
                ui,
            );
        }
        let mut mesh = Mesh::default();
        let dx = bar.width() / index.overview.len() as f32;
        for (i, b) in index.overview.iter().enumerate() {
            let r = Rect::from_min_max(
                pos2(bar.left() + i as f32 * dx, bar.top()),
                pos2(bar.left() + (i + 1) as f32 * dx, bar.bottom()),
            );
            mesh.add_colored_rect(r, filtered(self.filter, b.grade, color(b.grade)));
        }
        ui.painter().add(Shape::mesh(mesh));
        if let Some(i) = head {
            let x = bar.left() + bar.width() * (i as f32 + 0.5) / m.cells.len() as f32;
            ui.painter().vline(x, bar.y_range(), (1.5, CURSOR));
        }
        if let Some(p) = response.hover_pos() {
            let i = (((p.x - bar.left()) / dx) as usize).min(index.overview.len() - 1);
            response.on_hover_ui_at_pointer(|ui| bucket_tip(ui, m, index.overview[i], l));
        }
        let canvas = Canvas {
            m,
            index,
            l,
            head,
            active,
        };
        if self.raw {
            let columns = (((width - SCROLLBAR + GAP) / size.pitch).floor().max(1.)) as usize;
            let rows = m.cells.len().div_ceil(columns);
            let anchor = self.jump.take().or_else(|| head.filter(|_| self.follow));
            let max_offset = rows.saturating_sub(size.rows) as f32 * size.pitch;
            let offset = anchor.map(|cell| {
                ((cell / columns).saturating_sub(size.rows / 2) as f32 * size.pitch).min(max_offset)
            });
            let expected = offset.unwrap_or(self.offset).clamp(0., max_offset);
            let mut area = egui::ScrollArea::vertical()
                .id_salt("surface.raw")
                .auto_shrink([false, false])
                .max_height(size.body());
            if let Some(scroll) = offset {
                area = area.vertical_scroll_offset(scroll);
            }
            ui.spacing_mut().item_spacing.y = GAP;
            let out = area.show_rows(ui, size.pitch - GAP, rows, |ui, range| {
                let height = (range.len() as f32 * size.pitch - GAP).max(1.);
                let (rect, resp) = ui
                    .allocate_exact_size(vec2((width - SCROLLBAR).max(1.), height), Sense::hover());
                let span = range.start * columns..(range.end * columns).min(m.cells.len());
                self.paint(
                    ui,
                    &canvas,
                    Key {
                        version: m.map_version,
                        raw: true,
                        range: span,
                        columns,
                        rect,
                        pitch: size.pitch,
                        filter: self.filter,
                    },
                    resp,
                );
            });
            self.offset = out.state.offset.y;
            if (self.offset - expected).abs() > 1. {
                self.follow = false;
            }
            let from = self.offset / size.pitch * columns as f32;
            let ratio = bar.width() / m.cells.len() as f32;
            let left = bar.left() + from * ratio;
            let right = (left + (columns * size.rows) as f32 * ratio).min(bar.right());
            let viewport = Rect::from_min_max(pos2(left, bar.top()), pos2(right, bar.bottom()));
            ui.painter()
                .rect_stroke(viewport, 0., (1., CURSOR), StrokeKind::Inside);
        } else {
            let (rect, resp) = ui.allocate_exact_size(vec2(width, size.body()), Sense::click());
            self.paint(
                ui,
                &canvas,
                Key {
                    version: m.map_version,
                    raw: false,
                    range: 0..index.fit.len(),
                    columns: size.columns,
                    rect,
                    pitch: size.pitch,
                    filter: self.filter,
                },
                resp,
            );
        }
    }

    fn paint(&mut self, ui: &mut Ui, c: &Canvas<'_>, key: Key, response: egui::Response) {
        if !ui.is_rect_visible(key.rect) {
            return;
        }
        let p = ui.painter_at(key.rect);
        if self.mesh.as_ref().is_none_or(|(old, _)| old != &key) {
            self.mesh = Some((key.clone(), mesh_for(&key, c.m, &c.index.fit)));
        }
        if let Some((_, mesh)) = &self.mesh {
            p.add(mesh.clone());
        }
        let time = ui.input(|i| i.time);
        let outline = |i, alpha| {
            p.rect_stroke(
                key.cell_rect(i).expand(0.55),
                2.,
                (1.5, CURSOR.gamma_multiply(alpha)),
                StrokeKind::Inside,
            );
        };
        if let Some(cell) = c.head {
            let i = if key.raw {
                cell
            } else {
                c.index.fit.partition_point(|bucket| bucket.end_cell < cell)
            };
            if key.range.contains(&i) {
                let alpha = if c.active {
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                    0.85 + 0.15 * (time as f32 * 4.).sin()
                } else {
                    1.
                };
                outline(i, alpha);
            }
        }
        if let Some((cell, start)) = self.flash {
            if time - start >= 1.5 {
                self.flash = None;
            } else if key.raw && key.range.contains(&cell) {
                outline(cell, 0.7 + 0.3 * ((time - start) as f32 * 18.).cos());
                ui.ctx().request_repaint_after(Duration::from_millis(25));
            }
        }
        if let Some(i) = response.hover_pos().and_then(|pos| key.hit(pos)) {
            outline(i, 1.);
            if key.raw {
                let cell = &c.m.cells[i];
                let grade = display_grade(cell, thresholds(c.m.media_kind)[0]);
                response.on_hover_ui_at_pointer(|ui| {
                    theme::mono(ui, &format!("#{i} · {}", name(c.l, grade)));
                    let unit = if c.m.sector_size.is_some() {
                        "LBA"
                    } else {
                        "Bytes"
                    };
                    theme::mono(
                        ui,
                        &format!("{unit}  {} – {}", cell.first_lba, cell.last_lba),
                    );
                    theme::mono(
                        ui,
                        &format!("max_read_ms  {}", milliseconds(cell.max_read_ms)),
                    );
                    if cell.reverified {
                        theme::label(ui, c.l.t("已複驗", "Rechecked"));
                    }
                });
            } else {
                let bucket = c.index.fit[i];
                if response.clicked() {
                    self.locate(bucket.worst_cell, ui);
                }
                response.on_hover_ui_at_pointer(|ui| bucket_tip(ui, c.m, bucket, c.l));
            }
        }
    }
}

struct Canvas<'a> {
    m: &'a SurfaceMap,
    index: &'a Index,
    l: Lang,
    head: Option<usize>,
    active: bool,
}

pub(super) fn gb(map: &SurfaceMap, lba: u64) -> f64 {
    lba as f64 * f64::from(map.sector_size.unwrap_or(1)) / 1e9
}

fn bucket_tip(ui: &mut Ui, m: &SurfaceMap, b: SurfaceBucket, l: Lang) {
    theme::mono(
        ui,
        &format!(
            "#{} – #{}  ·  {}",
            b.start_cell,
            b.end_cell,
            name(l, b.grade)
        ),
    );
    theme::mono(
        ui,
        &format!(
            "{:.3} – {:.3} GB",
            gb(m, m.cells[b.start_cell].first_lba),
            gb(m, m.cells[b.end_cell].last_lba.saturating_add(1))
        ),
    );
    theme::mono(
        ui,
        &format!(
            "{}  {}   ·   {}  {}",
            l.t("峰值", "Max"),
            milliseconds(b.worst_ms),
            l.t("異常", "Abnormal"),
            b.abnormal_count
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_indices_exclude_gaps_and_padding() {
        let key = Key {
            version: 1,
            raw: true,
            range: 24..29,
            columns: 3,
            rect: Rect::from_min_size(pos2(48., 12.), vec2(47., 28.)),
            pitch: 14.,
            filter: 0,
        };
        for i in key.range.clone() {
            assert_eq!(key.hit(key.cell_rect(i).center()), Some(i));
        }
        assert_eq!(key.hit(pos2(61., 16.)), None);
        assert_eq!(key.hit(pos2(78., 29.)), None);
        assert_eq!(key.hit(pos2(92., 16.)), None);
    }
    #[test]
    fn multi_grade_filter_dims_only_unselected() {
        let mask = (1 << CellGrade::Damaged as u8) | (1 << CellGrade::Poor as u8);
        for g in [CellGrade::Damaged, CellGrade::Poor] {
            assert_eq!(filtered(mask, g, color(g)), color(g));
        }
        let g = CellGrade::Good;
        assert!(filtered(mask, g, color(g)).a() < 50);
        assert_eq!(filtered(0, g, color(g)), color(g));
    }
}
