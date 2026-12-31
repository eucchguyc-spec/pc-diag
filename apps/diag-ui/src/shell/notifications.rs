use super::{HOVER, MUTED, SELECTED, State, TEXT, focus, theme};
use eframe::egui::{
    CursorIcon, Popup, PopupCloseBehavior, Rect, RectAlign, Sense, Stroke, Ui, WidgetInfo,
    WidgetType, pos2, vec2,
};

pub(super) fn button(ui: &Ui, s: &mut State, right: &mut f32, y: f32) {
    let rect = Rect::from_center_size(pos2(*right - 15.5, y), vec2(31., 31.));
    *right = rect.left() - 5.;
    let l = s.lang;
    let label = l.t("測試完成提醒", "Test completion alerts");
    let response = ui
        .interact(rect, ui.id().with("completion-settings"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let popup = Popup::from_toggle_button_response(&response);
    let open = popup.is_open();
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, open, label));
    let p = ui.painter();
    let highlight = open || response.hovered() || response.has_focus();
    if highlight {
        p.rect_filled(
            rect,
            theme::RADIUS_CONTROL,
            if open { SELECTED } else { HOVER },
        );
    }
    focus(ui, &response);
    let point = |x, y| rect.center() + vec2(x, y);
    let pen = Stroke::new(1.4_f32, if highlight { TEXT } else { MUTED });
    p.line_segment([point(0., -8.), point(0., -6.)], pen);
    p.line(
        vec![
            point(-6.5, 4.),
            point(-5., 1.5),
            point(-4.5, -2.5),
            point(-3.5, -4.5),
            point(-2., -5.6),
            point(0., -6.),
            point(2., -5.6),
            point(3.5, -4.5),
            point(4.5, -2.5),
            point(5., 1.5),
            point(6.5, 4.),
            point(-6.5, 4.),
        ],
        pen,
    );
    p.line(vec![point(-1.6, 6.), point(0., 7.), point(1.6, 6.)], pen);
    if !open {
        response.on_hover_text(label);
    }
    if s.completion.visible() || s.wireless.alert.is_some() {
        if open {
            Popup::close_id(ui.ctx(), popup.get_id());
        }
        return;
    }
    popup
        .align(RectAlign::BOTTOM_END)
        .gap(6.)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(theme::modal_frame().inner_margin(12))
        .show(|ui| {
            ui.set_width(match l {
                super::Lang::Zh => 146.,
                super::Lang::En => 219.,
            });
            theme::section_label(ui, label);
            ui.separator();
            let alerts = &mut s.completion.settings;
            ui.checkbox(&mut alerts.popup, l.t("測試完成彈窗", "Show result popup"));
            ui.checkbox(
                &mut alerts.flash,
                l.t("背景閃爍工作列", "Flash taskbar in background"),
            );
            ui.checkbox(
                &mut alerts.sound,
                l.t("完成提示音", "Play completion sound"),
            );
        });
}

#[test]
fn alerts_can_be_toggled_independently_without_reopening_the_menu() {
    use super::{Lang, show};
    use eframe::egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Shape};

    for lang in [Lang::Zh, Lang::En] {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut state = State {
            lang,
            ..Default::default()
        };
        let size = vec2(960., 560.);
        let frame = |state: &mut State, events| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                },
                |ctx| show(ctx, state),
            )
        };
        let click = |state: &mut State, pos| {
            frame(state, vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(
                    state,
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
        };
        click(&mut state, pos2(855., 31.));
        for label in [
            lang.t("測試完成彈窗", "Show result popup"),
            lang.t("背景閃爍工作列", "Flash taskbar in background"),
            lang.t("完成提示音", "Play completion sound"),
        ] {
            let out = frame(&mut state, vec![]);
            let center = out
                .shapes
                .iter()
                .find_map(|shape| {
                    let Shape::Text(t) = &shape.shape else {
                        return None;
                    };
                    (t.galley.text() == label).then(|| t.pos + t.galley.size() * 0.5)
                })
                .unwrap_or_else(|| panic!("Missing settings checkbox {label}"));
            click(&mut state, center);
            assert!(Popup::is_any_open(&ctx));
        }
        let settings = state.completion.settings;
        assert!(!settings.popup && !settings.flash && settings.sound);
        click(&mut state, pos2(600., 400.));
        assert!(!Popup::is_any_open(&ctx));
        assert!(state.actions.is_empty());
    }
}
