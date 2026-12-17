//! Keep the native action outside the clickable part of a virtual row. Clicking
//! the button must not select the row, collapse the evidence or open a lookup.
use super::*;
use crate::{codes, jump};
use diag_model::EventLocation;

pub(crate) const ACTION_WIDTH: f32 = 108.;

pub(crate) fn row<R>(
    ui: &mut Ui,
    height: f32,
    content: impl FnOnce(&mut Ui) -> R,
    action: impl FnOnce(&mut Ui),
) -> R {
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ACTION_WIDTH - ui.spacing().item_spacing.x).max(1.);
        let result = ui
            .allocate_ui_with_layout(vec2(width, height), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                content(ui)
            })
            .inner;
        action(ui);
        result
    })
    .inner
}

pub(crate) fn heading(ui: &mut Ui, l: Lang) {
    theme::label(ui, l.t("原生位置", "Open in"));
}

#[cfg(test)]
pub(crate) fn click(ctx: &egui::Context, pos: egui::Pos2, mut draw: impl FnMut(&mut Ui)) {
    use egui::{Event, Modifiers, PointerButton, RawInput};
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [Event::PointerMoved(pos), button(true), button(false)] {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(712., 780.))),
                events: vec![event],
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, &mut draw);
            },
        );
    }
}

/// A counter can cover many records. Keep each native ID attached to its own
/// row and lookup. Virtualize the list for machines with recurring errors.
pub(crate) fn linked(ui: &mut Ui, l: Lang, events: &[EventLocation], files: &[String]) {
    let count = events.len() + files.len();
    if count == 0 {
        return;
    }
    theme::label(
        ui,
        &format!("{}   ·   {count}", l.t("關聯記錄", "Related records")),
    );
    ScrollArea::vertical()
        .id_salt("related.records")
        .auto_shrink([false, true])
        .max_height(146.)
        .show_rows(ui, 29., count, |ui, range| {
            for index in range {
                if let Some(e) = events.get(index) {
                    let channel = Some(e.channel.as_str());
                    let record = Some(e.event_record_id);
                    let provider = format!("{} {}", e.provider, e.event_id);
                    let code = match &e.code {
                        Some(signature) => format!("LKE {signature}"),
                        None => diag_model::code_catalog::lookup(&provider)
                            .first()
                            .map_or_else(|| provider.clone(), |d| d.code.to_owned()),
                    };
                    row(
                        ui,
                        29.,
                        |ui| {
                            let r = line(
                                ui,
                                [42., 33., 25.],
                                [
                                    Cell::code(
                                        crate::clock::get(ui)
                                            .tagged(e.timestamp_utc, "%m-%d %H:%M:%S"),
                                    ),
                                    Cell::code(&code).tint(BLUE),
                                    Cell::number(format!("#{}", e.event_record_id)).tint(MUTED),
                                ],
                                29.,
                                Row::Link,
                            );
                            codes::event_explain(r, l, &code, None, channel, record).on_hover_text(
                                format!("{}  ·  {provider}  ·  #{}", e.channel, e.event_record_id),
                            );
                        },
                        |ui| jump::event(ui, l, channel, record),
                    );
                } else {
                    let path = &files[index - events.len()];
                    row(
                        ui,
                        29.,
                        |ui| {
                            line(
                                ui,
                                [27., 73.],
                                [Cell::code("Report.wer"), Cell::code(path).tint(MUTED)],
                                29.,
                                Row::Data,
                            );
                        },
                        |ui| jump::file(ui, l, path),
                    );
                }
            }
        });
}
