use super::*;
use crate::theme::{BORDER, CARD, HOVER, RED};
use diag_model::{HardwareNodeKind as Kind, HardwareSensorNode, SensorRow};
use eframe::egui::{
    Align2, Color32, CursorIcon, FontId, Painter, Rect, Sense, Stroke, StrokeKind, pos2,
};

const ROW: f32 = 26.;
const DIM: Color32 = Color32::from_rgb(130, 140, 160);
const CYAN: Color32 = crate::sensors::CYAN;
const HEADER: Color32 = Color32::from_rgb(27, 31, 39);
const DEVICE: Color32 = Color32::from_rgb(38, 43, 54);
const STRIPE: Color32 = Color32::from_rgb(21, 24, 29);

/// Use the same x coordinates for both the fixed header and the virtual body,
/// independent of scrollbar animation or the number of currently open branches.
#[derive(Clone, Copy)]
struct Columns {
    left: f32,
    end: [f32; 4],
}
impl Columns {
    fn new(bounds: Rect) -> Self {
        let left = bounds.left();
        let w = (bounds.width() - 10.).max(1.);
        Self {
            left,
            end: [0.46, 0.64, 0.82, 1.].map(|x| left + x * w),
        }
    }
    fn slot(&self, row: Rect, column: usize) -> Rect {
        let a = if column == 0 {
            self.left
        } else {
            self.end[column - 1]
        };
        Rect::from_min_max(
            pos2(a + 10., row.top()),
            pos2(self.end[column] - 10., row.bottom()),
        )
    }
    fn numbers(
        &self,
        p: &Painter,
        row: Rect,
        items: [&str; 3],
        fonts: [f32; 3],
        colors: [Color32; 3],
    ) {
        for (i, label) in items.into_iter().enumerate() {
            let cell = self.slot(row, i + 1);
            p.vline(cell.left() - 10., row.y_range(), (1., BORDER));
            text(p, cell, label, fonts[i], colors[i], true);
        }
    }
}

fn text(p: &Painter, r: Rect, s: &str, size: f32, color: Color32, number: bool) {
    if r.width() < 1. || s.is_empty() {
        return;
    }
    let mono = number && s.is_ascii() && !s.starts_with("N/A (");
    let font = if mono || s.ends_with("°C") {
        FontId::monospace(size)
    } else {
        FontId::proportional(size)
    };
    let mut job = egui::text::LayoutJob::simple_singleline(s.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width());
    let galley = p.layout_job(job);
    let pos = pos2(
        if number {
            r.right() - galley.size().x
        } else {
            r.left()
        },
        r.center().y - galley.size().y / 2.,
    );
    p.galley(pos, galley, color);
}
fn arrow(p: &Painter, x: f32, y: f32, open: bool, color: Color32) {
    let pts = if open {
        [(x - 4., y - 2.), (x, y + 2.), (x + 4., y - 2.)]
    } else {
        [(x - 2., y - 4.), (x + 2., y), (x - 2., y + 4.)]
    };
    p.line(pts.map(|(x, y)| pos2(x, y)).to_vec(), (1.6, color));
}
fn icon(p: &Painter, r: Rect, kind: Kind) {
    use crate::state::Page;
    let y = r.center().y;
    let x = r.center().x;
    let pen = Stroke::new(1.3_f32, BLUE);
    match kind {
        Kind::Motherboard => {
            p.rect_stroke(r, 2., pen, StrokeKind::Inside);
            p.rect_stroke(
                Rect::from_min_size(r.min + vec2(3., 3.), vec2(6., 6.)),
                0.5,
                pen,
                StrokeKind::Inside,
            );
            p.vline(x + 3., y - 5. ..=y + 1., pen);
            p.hline(x - 5. ..=x + 4., y + 4., pen);
        }
        Kind::Memory => {
            p.rect_stroke(r.shrink2(vec2(0., 4.)), 1., pen, StrokeKind::Inside);
            for dx in [-5., -1., 3.] {
                p.rect_filled(
                    Rect::from_min_size(pos2(x + dx, y - 2.), vec2(2.5, 3.5)),
                    0.,
                    BLUE,
                );
            }
            for dx in [-5., -2., 1., 4.] {
                p.vline(x + dx, y + 4. ..=y + 6., pen);
            }
        }
        Kind::Cpu | Kind::Gpu | Kind::Storage | Kind::System => {
            let page = match kind {
                Kind::Cpu => Page::Platform,
                Kind::Gpu => Page::Gpu,
                Kind::Storage => Page::Storage,
                _ => Page::Sensors,
            };
            theme::glyph(p, r, Glyph::Page(page), BLUE);
        }
    }
}

fn hardware(p: &Painter, row: Rect, d: &HardwareSensorNode, open: bool) {
    let x = row.left();
    let y = row.center().y;
    arrow(p, x + 15., y, open, TEXT);
    icon(
        p,
        Rect::from_center_size(pos2(x + 39., y), vec2(18., 18.)),
        d.kind,
    );
    let mut content = row.shrink2(vec2(16., 0.));
    content.min.x = x + 56.;
    if let Some(subtitle) = d.subtitle.as_deref() {
        let area = Rect::from_min_max(
            pos2(row.right() - row.width() * 0.42, row.top()),
            content.max,
        );
        text(p, area, subtitle, 12.5, MUTED, true);
        content.max.x = area.left() - 10.;
    }
    text(p, content, &d.name, 14.5, TEXT, false);
}

fn category(
    p: &Painter,
    row: Rect,
    cols: Columns,
    group: &diag_model::SensorGroup,
    (open, live, disabled): (bool, bool, bool),
    l: Lang,
) {
    use SensorCategory::*;
    let x = row.left();
    let y = row.center().y;
    arrow(p, x + 36., y, open, if live { BLUE } else { MUTED });
    let tone = match group.category {
        Temperatures => Color32::from_rgb(245, 151, 115),
        Voltages => AMBER,
        Powers => Color32::from_rgb(196, 159, 245),
        Fans => GREEN,
        Clocks => CYAN,
        Utilization => BLUE,
        Data => MUTED,
    };
    p.rect_filled(
        Rect::from_center_size(pos2(x + 53., y), vec2(3., 12.)),
        1.5,
        if live { tone } else { DIM },
    );
    let mut area = cols.slot(row, 0);
    area.min.x = x + 63.;
    text(
        p,
        area,
        caption(group.category, l),
        13.5,
        if live { TEXT } else { MUTED },
        false,
    );
    if !open && !live {
        let missing = if disabled
            && group
                .rows
                .iter()
                .all(|r| r.source_tier == SensorSourceTier::PawnIo)
        {
            unavailable(l)
        } else {
            "N/A"
        };
        text(p, cols.slot(row, 1), missing, 12., DIM, true);
    }
}

fn reading(p: &Painter, row: Rect, cols: Columns, r: &SensorRow, disabled: bool, l: Lang) {
    let y = row.center().y;
    let x = row.left() + 53.;
    p.vline(x, row.y_range(), (1., theme::OUTLINE));
    p.hline(x..=x + 11., y, (1., theme::OUTLINE));
    let mut area = cols.slot(row, 0);
    area.min.x = x + 20.;
    let missing = r.value.is_none();
    let alert = r.is_alert && !missing;
    let color = if missing {
        DIM
    } else if alert {
        if r.unit == "°C" && r.value.is_some_and(|c| c >= 100.) {
            RED
        } else {
            AMBER
        }
    } else {
        Color32::WHITE
    };
    if alert {
        let v = cols.slot(row, 1);
        p.rect_filled(v.expand2(vec2(9., -2.)), 3., color.gamma_multiply(0.09));
        p.circle_filled(pos2(x, y), 3., color);
    }
    text(
        p,
        area,
        &r.label,
        13.5,
        if missing { MUTED } else { TEXT },
        false,
    );
    let requires = missing && disabled && r.source_tier == SensorSourceTier::PawnIo;
    let value = if requires {
        unavailable(l).into()
    } else {
        r.format_value(r.value)
    };
    let range = |v: Option<f64>| {
        if v.is_some() {
            r.format_value(v)
        } else {
            "—".into()
        }
    };
    cols.numbers(
        p,
        row,
        [&value, &range(r.min), &range(r.max)],
        [if requires { 12. } else { 14. }, 13., 13.],
        [color, MUTED, MUTED],
    );
}

pub(super) fn draw(ui: &mut Ui, view: &mut Monitor, l: Lang, live: bool) {
    ui.spacing_mut().item_spacing.y = 0.;
    let bounds = ui.available_rect_before_wrap();
    let cols = Columns::new(bounds);
    let (head, _) = ui.allocate_exact_size(vec2(bounds.width(), 33.), Sense::hover());
    let p = ui.painter();
    p.rect_filled(bounds, 7., CARD);
    p.rect_filled(
        head,
        egui::CornerRadius {
            nw: 7,
            ne: 7,
            sw: 0,
            se: 0,
        },
        HEADER,
    );
    let mut first = cols.slot(head, 0);
    first.min.x += 5.;
    text(p, first, l.t("感測器", "Sensor"), 13., MUTED, false);
    cols.numbers(
        p,
        head,
        [
            l.t("當前值", "Value"),
            l.t("最低", "Min"),
            l.t("最高", "Max"),
        ],
        [13.; 3],
        [TEXT, MUTED, MUTED],
    );
    let Some(data) = view.filtered.as_ref() else {
        let message = if live {
            l.t("正在讀取感測器", "Reading sensors")
        } else {
            l.t("已暫停", "Paused")
        };
        p.text(
            bounds.center(),
            Align2::CENTER_CENTER,
            message,
            FontId::proportional(14.),
            MUTED,
        );
        return;
    };
    if view.lines.is_empty() {
        p.text(
            bounds.center(),
            Align2::CENTER_CENTER,
            l.t("沒有符合的感測器", "No matching sensors"),
            FontId::proportional(14.),
            MUTED,
        );
        return;
    }
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("unified.sensor.body")
        .auto_shrink([false, false]);
    if std::mem::take(&mut view.top) {
        scroll = scroll.vertical_scroll_offset(0.);
    }
    let mut change = None;
    let inactive = !data.pawnio_status.is_active();
    scroll.show_rows(ui, ROW, view.lines.len(), |ui, range| {
        for i in range {
            let item = view.lines[i];
            let is_branch = !matches!(item, Line::Reading(..));
            let (id, r) = ui.allocate_space(vec2(ui.available_width(), ROW));
            let resp = ui.interact(
                r,
                id,
                if is_branch {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let p = ui.painter_at(r);
            let highlighted = resp.hovered() || resp.has_focus();
            let fill = match item {
                Line::Device(..) if highlighted => theme::OUTLINE,
                Line::Device(..) => DEVICE,
                _ if highlighted => Color32::from_rgb(29, 39, 56),
                Line::Group(..) => HOVER,
                Line::Reading(_, _, i) if i % 2 == 1 => STRIPE,
                _ => CARD,
            };
            p.rect_filled(r, 0., fill);
            let clicked = is_branch && resp.clicked();
            if is_branch {
                resp.clone().on_hover_cursor(CursorIcon::PointingHand);
            }
            match item {
                Line::Device(n, open) => {
                    let node = &data.nodes[n];
                    hardware(&p, r, node, open);
                    if clicked {
                        change = Some(((node.id.clone(), None), !open));
                    }
                    resp.on_hover_text(format!(
                        "{}   {}",
                        node.name,
                        node.subtitle.as_deref().unwrap_or_default()
                    ));
                }
                Line::Group(n, g, open, values) => {
                    let node = &data.nodes[n];
                    let group = &node.groups[g];
                    category(&p, r, cols, group, (open, values, inactive), l);
                    if clicked {
                        change = Some(((node.id.clone(), Some(group.category)), !open));
                    }
                    resp.on_hover_text(format!(
                        "{}  ·  {}",
                        group.category.label(),
                        group.rows.len()
                    ));
                }
                Line::Reading(n, g, i) => {
                    let value = &data.nodes[n].groups[g].rows[i];
                    reading(&p, r, cols, value, inactive, l);
                    if highlighted {
                        let source = if value.source_tier == SensorSourceTier::PawnIo {
                            "PawnIO"
                        } else {
                            "User-Mode"
                        };
                        resp.on_hover_text(format!("{}   ·   {source}\n{}", value.label, value.id));
                    }
                }
            }
        }
    });
    ui.painter()
        .rect_stroke(bounds, 7., (1., BORDER), StrokeKind::Inside);
    if let Some((branch, open)) = change {
        view.expansion().overrides.insert(branch, open);
        view.dirty = true;
        ui.ctx().request_repaint();
    }
}
