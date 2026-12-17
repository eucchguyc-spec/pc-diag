//! Shared type scale, surfaces, controls and pixel-scaled icons.
use crate::state::Page;
use eframe::egui::{
    self, Button, Color32, Context, CursorIcon, FontId, Frame, Label, Response, RichText, Stroke,
    TextStyle, Ui, vec2,
};

mod icons;
pub(crate) use icons::{Glyph, glyph, logo};

pub const BG: Color32 = Color32::from_rgb(11, 12, 14);
pub const CARD: Color32 = Color32::from_rgb(18, 20, 24);
pub const HOVER: Color32 = Color32::from_rgb(26, 29, 36);
pub const BORDER: Color32 = Color32::from_rgb(37, 41, 50);
pub const TEXT: Color32 = Color32::from_rgb(238, 241, 248);
pub const MUTED: Color32 = Color32::from_rgb(157, 166, 183);
pub const BLUE: Color32 = Color32::from_rgb(127, 176, 255);
pub const GREEN: Color32 = Color32::from_rgb(89, 211, 157);
pub const AMBER: Color32 = Color32::from_rgb(246, 184, 95);
pub const RED: Color32 = Color32::from_rgb(255, 118, 126);

pub(super) const ACCENT: Color32 = Color32::from_rgb(43, 98, 213);
pub(super) const ACCENT_HOVER: Color32 = Color32::from_rgb(51, 111, 234);
pub(super) const CONTROL: Color32 = Color32::from_rgb(23, 26, 32);
pub(super) const OUTLINE: Color32 = Color32::from_rgb(52, 57, 69);

pub fn install(ctx: &Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(25.)),
            (TextStyle::Body, FontId::proportional(14.)),
            (TextStyle::Button, FontId::proportional(14.)),
            (TextStyle::Monospace, FontId::monospace(14.)),
            (TextStyle::Small, FontId::proportional(12.)),
        ]
        .into();
        style.spacing.item_spacing = vec2(8., 8.);
        style.spacing.interact_size = vec2(26., 27.);
        style.spacing.button_padding = vec2(10., 4.);
        style.spacing.combo_height = 290.;
        style.spacing.window_margin = egui::Margin::same(14);
        style.spacing.scroll.bar_width = 7.;
        style.animation_time = 0.12;
        let v = &mut style.visuals;
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1_f32, OUTLINE);
        v.window_corner_radius = 10.into();
        v.menu_corner_radius = 7.into();
        v.extreme_bg_color = BG;
        v.faint_bg_color = CONTROL;
        v.code_bg_color = CONTROL;
        v.text_edit_bg_color = Some(BG);
        v.weak_text_color = Some(MUTED);
        v.hyperlink_color = BLUE;
        v.warn_fg_color = AMBER;
        v.error_fg_color = RED;
        v.interact_cursor = Some(CursorIcon::PointingHand);
        v.selection.bg_fill = Color32::from_rgb(38, 65, 112);
        v.selection.stroke = Stroke::new(1.5_f32, TEXT);
        v.slider_trailing_fill = true;
        let widgets = &mut v.widgets;
        for (widget, bg, edge, fg) in [
            (&mut widgets.noninteractive, CARD, BORDER, TEXT),
            (&mut widgets.inactive, CONTROL, OUTLINE, TEXT),
            (
                &mut widgets.hovered,
                Color32::from_rgb(34, 39, 49),
                Color32::from_rgb(81, 93, 112),
                Color32::WHITE,
            ),
            (
                &mut widgets.active,
                Color32::from_rgb(32, 46, 73),
                BLUE,
                Color32::WHITE,
            ),
            (&mut widgets.open, HOVER, BLUE, TEXT),
        ] {
            widget.bg_fill = bg;
            widget.weak_bg_fill = bg;
            widget.bg_stroke = Stroke::new(1_f32, edge);
            widget.fg_stroke = Stroke::new(1.3_f32, fg);
            widget.corner_radius = 6.into();
            widget.expansion = 0.;
        }
    });
}

pub fn card() -> Frame {
    Frame::new()
        .fill(CARD)
        .stroke((1., BORDER))
        .corner_radius(10)
        .inner_margin(16)
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.heading(RichText::new(text).size(25.).strong().color(TEXT));
}

pub fn label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.).color(MUTED));
}

pub fn mono(ui: &mut Ui, text: &str) -> Response {
    ui.add(Label::new(
        RichText::new(text).monospace().size(14.).color(TEXT),
    ))
}

/// Sized by text and safe to use both as an informational label and as a filter.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let text = RichText::new(text).color(color).size(13.);
    let response = ui.add(
        Button::new(text)
            .corner_radius(6)
            .fill(color.gamma_multiply(0.09))
            .stroke((1., color.gamma_multiply(0.25)))
            .min_size(vec2(0., 25.))
            .truncate(),
    );
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            6.,
            (1., color.gamma_multiply(0.7)),
            egui::StrokeKind::Inside,
        );
    }
    response
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let response = ui.add(
        Button::new(RichText::new(text).size(14.).color(Color32::WHITE).strong())
            .fill(ACCENT)
            .stroke((1., ACCENT_HOVER))
            .min_size(vec2(78., 32.))
            .corner_radius(7),
    );
    if response.has_focus() || response.hovered() {
        ui.painter()
            .rect_stroke(response.rect, 7., (1., BLUE), egui::StrokeKind::Inside);
    }
    response
}

pub fn icon(ui: &mut Ui, page: Page, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(24., 24.), egui::Sense::hover());
    glyph(ui.painter(), rect, Glyph::Page(page), color);
}
