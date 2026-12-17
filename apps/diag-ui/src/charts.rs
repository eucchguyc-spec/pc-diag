//! Live views use immutable controller snapshots. No device or file I/O here.
mod bench;
mod plot;
mod session;
pub(crate) use session::WindowGallery;
mod storage;
mod surface;

use crate::{
    state::{Page, State},
    theme,
};
use eframe::egui::{self, Color32, RichText, Ui};
use std::fmt::Display;

#[derive(Default)]
pub struct Charts {
    surface: surface::SurfaceTexture,
    bench: bench::BenchView,
    session: session::SessionView,
}

impl Charts {
    pub fn show(&mut self, ui: &mut Ui, state: &mut State) {
        match state.page {
            Page::Storage => storage::show(ui, state, &mut self.surface, &mut self.bench),
            Page::Session => self.session.show(ui, state),
            _ => {}
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn set_raw_for_probe(&mut self) {
        self.surface.set_raw_for_probe();
    }
}

fn value(v: Option<impl Display>) -> String {
    v.map_or_else(|| "—".into(), |n| n.to_string())
}

fn milliseconds(v: Option<f64>) -> String {
    value(v.filter(|v| v.is_finite()).map(|n| format!("{n:.2} ms")))
}

fn subheading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).strong().size(16.).color(theme::TEXT));
}

fn stat(ui: &mut Ui, label: &str, value: &str, color: Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.;
        ui.add(egui::Label::new(RichText::new(label).size(12.5).color(theme::MUTED)).truncate());
        ui.add(
            egui::Label::new(RichText::new(value).monospace().size(16.).color(color)).truncate(),
        );
    });
}

fn divider(ui: &mut Ui) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.), egui::Sense::hover());
    ui.painter()
        .hline(rect.x_range(), rect.center().y, (1., theme::BORDER));
}

fn fitted(p: &egui::Painter, rect: egui::Rect, text: &str, font: egui::FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_rows = 1;
    job.wrap.max_width = rect.width().max(1.);
    job.wrap.break_anywhere = true;
    let text = p.layout_job(job);
    p.galley(
        egui::pos2(rect.left(), rect.center().y - text.size().y / 2.),
        text,
        color,
    );
}

#[cfg(test)]
mod tests;
