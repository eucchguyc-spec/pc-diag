use crate::{
    state::{Lang, State},
    theme,
};
use eframe::egui::{self, Align2, FontId, Rect, Sense, StrokeKind, Ui, vec2};

fn key() -> egui::Id {
    egui::Id::new("pc-diag.time-base")
}
pub fn set(ctx: &egui::Context, local: bool) {
    ctx.data_mut(|d| d.insert_temp(key(), local));
}
pub fn get(ui: &Ui) -> diag_core::DisplayClock {
    diag_core::DisplayClock(ui.data(|d| d.get_temp::<bool>(key()).unwrap_or(false)))
}
pub fn zone(ui: &Ui, l: Lang) -> &'static str {
    if get(ui).0 {
        l.t("本機", "Local")
    } else {
        "UTC"
    }
}
pub fn selector(ui: &mut Ui, area: Rect, state: &mut State, rail: bool) {
    let l = state.lang;
    let p = ui.painter();
    p.rect_filled(area, 7., theme::BG);
    p.rect_stroke(area, 7., (1., theme::BORDER), StrokeKind::Inside);
    for (i, local) in [true, false].into_iter().enumerate() {
        let selected = state.local_time == local;
        if rail && !selected {
            continue;
        }
        let w = if rail {
            area.width()
        } else {
            area.width() / 2.
        };
        let left = area.left() + if rail { 0. } else { i as f32 * w };
        let slot =
            Rect::from_min_size(egui::pos2(left, area.top()), vec2(w, area.height())).shrink(3.);
        let name = if !local {
            "UTC"
        } else if rail {
            l.t("本機", "LOC")
        } else {
            l.t("本機時間", "Local")
        };
        let response = ui
            .interact(slot, ui.id().with(("clock", local)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if selected || response.hovered() {
            p.rect_filled(
                slot,
                5.,
                if selected {
                    egui::Color32::from_rgb(25, 39, 62)
                } else {
                    theme::HOVER
                },
            );
        }
        crate::shell::focus(ui, &response);
        p.text(
            slot.center(),
            Align2::CENTER_CENTER,
            name,
            FontId::proportional(13.),
            if selected { theme::BLUE } else { theme::MUTED },
        );
        if response.clicked() {
            state.local_time = if rail { !local } else { local };
            ui.ctx().request_repaint();
        }
        response.on_hover_text(l.t(
            "切換 Windows 本機時間與 UTC。報告保留 UTC。",
            "Switch Windows local time and UTC. Reports keep UTC.",
        ));
    }
}
