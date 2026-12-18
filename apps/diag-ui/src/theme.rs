//! Shared visual scale. Keep the canvas flat; only transient surfaces and
//! standalone controls have an outline. All sizes are in egui logical points.
use crate::state::Page;
use eframe::egui::{
    self, Button, Color32, Context, CursorIcon, FontId, Frame, Label, Rect, Response, RichText,
    Sense, Stroke, TextStyle, Ui, WidgetInfo, WidgetType, pos2, vec2,
};

pub mod charts;
mod icons;
pub(crate) use icons::{Glyph, glyph, logo};

pub const BG_CANVAS: Color32 = Color32::from_rgb(0x11, 0x11, 0x13);
pub const BG_SURFACE: Color32 = Color32::from_rgb(0x16, 0x16, 0x18);
pub const BG_SUBTLE: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x23);
pub const BG_ACTIVE: Color32 = Color32::from_rgb(0x26, 0x26, 0x2b);
// White at 7% opacity, premultiplied for the painter.
pub const BORDER_HAIRLINE: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xed, 0xed, 0xef);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0x9a, 0x9a, 0xa2);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x6b, 0x6b, 0x73);
pub const TEXT_LINK: Color32 = Color32::from_rgb(0xd4, 0xd4, 0xd8);
pub const ACCENT: Color32 = Color32::from_rgb(0x5b, 0x8d, 0xef);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x7a, 0xa4, 0xf2);
pub const WARN: Color32 = Color32::from_rgb(0xd9, 0xa0, 0x43);
pub const ERR: Color32 = Color32::from_rgb(0xd9, 0x6b, 0x6b);
pub const OK: Color32 = Color32::from_rgb(0x5e, 0xa8, 0x84);
pub const DATA_SERIES: Color32 = Color32::from_rgb(0x8b, 0xa7, 0xbb);
pub const OUTLINE: Color32 = Color32::from_rgba_premultiplied(37, 37, 37, 37);
pub const MODAL_SCRIM: Color32 = Color32::from_black_alpha(155);
pub const RADIUS_CONTROL: f32 = 4.;
pub const GROUP_GAP: f32 = 22.;
pub const ROW_HEIGHT: f32 = 26.;
pub const DATA_SIZE: f32 = 12.;
pub const SECTION_SIZE: f32 = 12.5;

// Existing views sometimes compare presentation roles when sorting alert
// summaries. Keep the roles distinct, including neutral links and missing data.
pub use {
    BG_CANVAS as BG, BG_SUBTLE as CONTROL, BG_SUBTLE as HOVER, BG_SURFACE as CARD,
    BORDER_HAIRLINE as BORDER, ERR as RED, OK as GREEN, TEXT_LINK as BLUE, TEXT_PRIMARY as TEXT,
    TEXT_SECONDARY as MUTED, WARN as AMBER,
};

pub fn install(ctx: &Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(20.)),
            (TextStyle::Body, FontId::proportional(13.)),
            (TextStyle::Button, FontId::proportional(13.)),
            (TextStyle::Monospace, FontId::monospace(DATA_SIZE)),
            (TextStyle::Small, FontId::proportional(12.)),
        ]
        .into();
        style.spacing.item_spacing = vec2(7., 5.);
        style.spacing.interact_size = vec2(24., ROW_HEIGHT);
        style.spacing.button_padding = vec2(9., 4.);
        style.spacing.combo_height = 290.;
        style.spacing.window_margin = egui::Margin::same(14);
        style.spacing.scroll.bar_width = 7.;
        style.animation_time = 0.1;
        let v = &mut style.visuals;
        v.panel_fill = BG_CANVAS;
        v.window_fill = BG_SURFACE;
        v.window_stroke = Stroke::new(1_f32, OUTLINE);
        v.window_corner_radius = 4.into();
        v.menu_corner_radius = 4.into();
        v.extreme_bg_color = BG_SUBTLE;
        v.faint_bg_color = BG_SURFACE;
        v.code_bg_color = BG_SUBTLE;
        v.text_edit_bg_color = Some(BG_SUBTLE);
        v.weak_text_color = Some(TEXT_SECONDARY);
        v.hyperlink_color = TEXT_LINK;
        v.warn_fg_color = WARN;
        v.error_fg_color = ERR;
        v.interact_cursor = Some(CursorIcon::PointingHand);
        v.selection.bg_fill = BG_ACTIVE;
        v.selection.stroke = Stroke::new(1.5_f32, TEXT_PRIMARY);
        v.slider_trailing_fill = true;
        let widgets = &mut v.widgets;
        for (widget, bg, edge, fg) in [
            (
                &mut widgets.noninteractive,
                BG_SURFACE,
                BORDER_HAIRLINE,
                TEXT_PRIMARY,
            ),
            (&mut widgets.inactive, BG_SUBTLE, OUTLINE, TEXT_LINK),
            (&mut widgets.hovered, BG_ACTIVE, TEXT_MUTED, TEXT_PRIMARY),
            (&mut widgets.active, BG_ACTIVE, ACCENT, TEXT_PRIMARY),
            (&mut widgets.open, BG_ACTIVE, OUTLINE, TEXT_PRIMARY),
        ] {
            widget.bg_fill = bg;
            widget.weak_bg_fill = bg;
            widget.bg_stroke = Stroke::new(1_f32, edge);
            widget.fg_stroke = Stroke::new(1.3_f32, fg);
            widget.corner_radius = 4.into();
            widget.expansion = 0.;
        }
    });
}

pub fn section() -> Frame {
    Frame::NONE
}

pub fn group_gap(ui: &mut Ui) {
    ui.add_space((GROUP_GAP - ui.spacing().item_spacing.y).max(0.));
}

pub fn modal_frame() -> Frame {
    Frame::new()
        .fill(BG_SURFACE)
        .stroke((1., OUTLINE))
        .corner_radius(4)
        .inner_margin(18)
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.heading(RichText::new(text).size(20.).strong().color(TEXT_PRIMARY));
}

pub fn section_label(ui: &mut Ui, text: &str) -> Response {
    ui.label(
        RichText::new(text)
            .size(SECTION_SIZE)
            .strong()
            .color(TEXT_SECONDARY),
    )
}

pub fn notice(ui: &mut Ui, level: Color32, text: impl Into<String>) {
    ui.horizontal_top(|ui| {
        let (mark, _) = ui.allocate_exact_size(vec2(8., 16.), Sense::hover());
        ui.painter().circle_filled(mark.center(), 3., level);
        ui.add(Label::new(RichText::new(text).size(SECTION_SIZE).color(TEXT_SECONDARY)).wrap());
    });
}

pub fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter()
        .hline(r.x_range(), r.center().y, (1., BORDER_HAIRLINE));
}

pub fn row(ui: &Ui, rect: Rect, hovered: bool, selected: bool) {
    let painter = ui.painter();
    if selected || hovered {
        painter.rect_filled(rect, 0., if selected { BG_ACTIVE } else { BG_SUBTLE });
    }
    painter.hline(rect.x_range(), rect.bottom() - 0.5, (1., BORDER_HAIRLINE));
}

pub fn label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(SECTION_SIZE).color(TEXT_SECONDARY));
}
pub fn mono(ui: &mut Ui, text: &str) -> Response {
    ui.add(Label::new(
        RichText::new(text)
            .monospace()
            .size(DATA_SIZE)
            .color(TEXT_PRIMARY),
    ))
}

fn text_control(
    ui: &mut Ui,
    text: &str,
    count: Option<usize>,
    dot: Option<Color32>,
    selected: Option<bool>,
) -> Response {
    let active = selected == Some(true);
    let height = if selected.is_some() { ROW_HEIGHT } else { 24. };
    let font = FontId::proportional(SECTION_SIZE);
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.,
        egui::TextFormat::simple(font, if active { TEXT_PRIMARY } else { TEXT_SECONDARY }),
    );
    if let Some(n) = count {
        let ink = if n == 0 {
            TEXT_MUTED
        } else {
            dot.unwrap_or(if active { TEXT_PRIMARY } else { TEXT_SECONDARY })
        };
        job.append(
            &format!(" {n}"),
            0.,
            egui::TextFormat::simple(FontId::monospace(DATA_SIZE), ink),
        );
    }
    let pad = if selected.is_some() { 6. } else { 3. };
    let offset = if dot.is_some() { 11. } else { 0. };
    // A wrapped row must be allowed to move a whole tab onto the next
    // line, even when the current line has only a few points left.
    let available = if ui.layout().main_wrap {
        ui.max_rect().width()
    } else {
        ui.available_width()
    }
    .max(0.);
    job.wrap = egui::text::TextWrapping::truncate_at_width((available - 2. * pad - offset).max(1.));
    let galley = ui.painter().layout_job(job);
    let width = (galley.size().x + 2. * pad + offset).ceil().min(available);
    let (r, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let hover = response.hovered() || response.has_focus();
    let description = galley.text();
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), active, description)
    });
    if ui.is_rect_visible(r) {
        let p = ui.painter_at(r);
        let x = r.left() + pad;
        let y = r.center().y - if selected.is_some() { 1. } else { 0. };
        if let Some(color) = dot {
            p.circle_filled(pos2(x + 3., y), 3., color);
        }
        let origin = pos2(x + offset, y - galley.size().y * 0.5);
        p.galley(origin, galley.clone(), TEXT_PRIMARY);
        if active || hover {
            let (weight, color) = if active {
                (2., TEXT_PRIMARY)
            } else if response.has_focus() {
                (1., ACCENT)
            } else {
                (1., TEXT_SECONDARY)
            };
            p.hline(r.x_range(), r.bottom() - weight / 2., (weight, color));
        }
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if galley.elided {
        response.on_hover_text(description)
    } else {
        response
    }
}

pub fn tab(ui: &mut Ui, selected: bool, label: &str) -> Response {
    text_control(ui, label, None, None, Some(selected))
}
pub fn tab_value<T: PartialEq>(ui: &mut Ui, value: &mut T, option: T, label: &str) -> Response {
    let mut response = tab(ui, *value == option, label);
    if response.clicked() && *value != option {
        *value = option;
        response.mark_changed();
    }
    response
}
pub fn count_tab(
    ui: &mut Ui,
    selected: bool,
    label: &str,
    count: usize,
    alert: Option<Color32>,
) -> Response {
    text_control(
        ui,
        label,
        Some(count),
        alert.filter(|_| count > 0),
        Some(selected),
    )
}

/// Inline statuses and code links keep their click and tooltip responses.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    text_control(
        ui,
        text,
        None,
        (color == WARN || color == ERR).then_some(color),
        None,
    )
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let response = ui.add(
        Button::new(RichText::new(text).size(13.).color(BG_CANVAS).strong())
            .fill(ACCENT)
            .stroke(Stroke::NONE)
            .min_size(vec2(78., 30.))
            .corner_radius(4),
    );
    if response.has_focus() || response.hovered() {
        ui.painter().rect_stroke(
            response.rect,
            RADIUS_CONTROL,
            (1., ACCENT_HOVER),
            egui::StrokeKind::Inside,
        );
    }
    response
}

pub fn icon(ui: &mut Ui, page: Page, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(21., 21.), Sense::hover());
    glyph(ui.painter(), rect, Glyph::Page(page), color);
}
