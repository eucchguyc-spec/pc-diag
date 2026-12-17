use super::gallery::Artwork;
use super::*;
use egui::{Color32, Painter, Stroke, StrokeKind, TextureHandle};

const FOCUS: Color32 = Color32::from_rgb(70, 198, 255);
const PAPER: Color32 = Color32::from_rgb(27, 32, 41);
pub(super) const GAP: f32 = 12.;

fn image(p: &Painter, rect: Rect, tex: &TextureHandle) {
    let size = tex.size_vec2();
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    p.image(
        tex.id(),
        Rect::from_center_size(rect.center(), size * scale),
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        Color32::WHITE,
    );
}

pub(super) fn app_icon(p: &Painter, rect: Rect, icon: Option<&TextureHandle>, name: &str) {
    if let Some(tex) = icon {
        image(p, rect, tex);
        return;
    }
    let r = rect.width();
    let ch = name.chars().find(|c| c.is_alphanumeric());
    if let Some(ch) = ch {
        let palette = [
            (38, 96, 159),
            (55, 101, 108),
            (113, 74, 156),
            (51, 94, 155),
            (131, 77, 88),
        ];
        let (red, g, b) = palette[ch as usize % palette.len()];
        p.rect_filled(rect, (r * 0.23) as u8, Color32::from_rgb(red, g, b));
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            ch.to_ascii_uppercase(),
            FontId::proportional(r * 0.62),
            TEXT,
        );
    } else {
        let tile = r * 0.39;
        for x in [rect.left(), rect.right() - tile] {
            for y in [rect.top(), rect.bottom() - tile] {
                p.rect_stroke(
                    Rect::from_min_size(pos2(x, y), vec2(tile, tile)),
                    2.,
                    (1.5, BLUE),
                    StrokeKind::Inside,
                );
            }
        }
    }
}

fn tag(p: &Painter, label: &str, origin: egui::Pos2, right: bool, selected: bool) -> f32 {
    let shape = p.layout_no_wrap(
        label.to_owned(),
        FontId::proportional(11.5),
        if selected { Color32::WHITE } else { TEXT },
    );
    let width = shape.size().x + 13.;
    let pos = if right {
        origin - vec2(width, 0.)
    } else {
        origin
    };
    let rect = Rect::from_min_size(pos, vec2(width, 20.));
    p.rect_filled(
        rect,
        5.,
        if selected {
            Color32::from_rgb(35, 92, 192)
        } else {
            Color32::from_rgba_unmultiplied(19, 25, 34, 227)
        },
    );
    p.rect_stroke(
        rect,
        5.,
        (1., Color32::from_white_alpha(30)),
        StrokeKind::Inside,
    );
    p.galley(rect.center() - shape.size() * 0.5, shape, TEXT);
    width + 4.
}

fn backdrop(p: &Painter, rect: Rect) {
    let mut m = egui::Mesh::default();
    for (v, c) in [
        (rect.left_top(), Color32::from_rgb(38, 46, 61)),
        (rect.right_top(), Color32::from_rgb(30, 38, 52)),
        (rect.left_bottom(), Color32::from_rgb(21, 27, 38)),
        (rect.right_bottom(), Color32::from_rgb(17, 22, 31)),
    ] {
        m.colored_vertex(v, c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 2, 3);
    p.add(m);
}

fn caption(p: &Painter, area: Rect, w: &Candidate, icon: Option<&TextureHandle>) {
    let y = area.center().y;
    app_icon(
        p,
        Rect::from_center_size(pos2(area.left() + 19., y), vec2(18., 18.)),
        icon,
        &w.title,
    );
    let x = area.left() + 36.;
    let right = area.right() - 8.;
    let title = Rect::from_min_max(pos2(x, y - 20.), pos2(right, y + 1.));
    fitted(p, title, &w.title, FontId::proportional(14.), TEXT);
    let line = title.translate(vec2(0., 19.));
    let full = metadata(w);
    let compact = full.replace(" · ", "·");
    let font = FontId::monospace(11.5);
    let measure = |s: &str| p.layout_no_wrap(s.into(), font.clone(), MUTED).size().x;
    if measure(&full) <= line.width() || w.process_name.is_empty() {
        fitted(p, line, &full, font, MUTED);
    } else if measure(&compact) <= line.width() {
        fitted(p, line, &compact, font, MUTED);
    } else {
        // A long executable must never push its PID out of view.
        let tail = format!(" · PID {} · {}×{}", w.pid, w.window_size.0, w.window_size.1);
        let tail = if line.width() - measure(&tail) < 48. {
            format!(" · PID {}", w.pid)
        } else {
            tail
        };
        let mut exe = line;
        exe.max.x = (right - measure(&tail)).max(x);
        fitted(p, exe, &w.process_name, font.clone(), MUTED);
        p.text(
            pos2(exe.right(), line.center().y),
            Align2::LEFT_CENTER,
            tail,
            font,
            MUTED,
        );
    }
}

pub(super) fn card(ui: &mut Ui, rect: Rect, index: usize, w: &Candidate, s: &State) -> bool {
    let l = s.lang;
    let item = s.gallery.items.get(&w.hwnd_raw);
    let icon = item.and_then(|a| a.icon.as_ref());
    let preview = item.and_then(|a| a.thumbnail.as_ref());
    let locked = s.target_hwnd == Some(w.hwnd_raw) && s.session_config.target_pid == Some(w.pid);
    let key = ui.id().with(("window-card", w.hwnd_raw, w.pid));
    let response = ui
        .interact(rect, key, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            locked,
            format!("{} {}", w.title, metadata(w)),
        )
    });
    let active = s.gallery.focus == index || response.hovered();
    let p = ui.painter_at(rect);
    p.rect_filled(
        rect,
        8.,
        if active {
            Color32::from_rgb(30, 50, 68)
        } else {
            PAPER
        },
    );
    let top = rect.shrink(4.);
    let still = Rect::from_min_size(top.min, vec2(top.width(), top.width() * 9. / 16.));
    if let Some(t) = preview {
        p.rect_filled(still, 4., Color32::from_rgb(13, 16, 22));
        image(&p, still, t);
    } else {
        backdrop(&p, still);
        let size = (still.height() * 0.4).min(48.);
        app_icon(
            &p,
            Rect::from_center_size(still.center(), vec2(size, size)),
            icon,
            &w.title,
        );
        if let Some(reason) = reason(item, w, s) {
            tag(&p, reason, still.right_top() + vec2(-6., 6.), true, false);
        }
    }
    let mut position = still.min + vec2(6., 6.);
    let recent = w.z_order == 0 || w.is_foreground;
    for (show, label, highlight) in [
        (locked, l.t("已鎖定", "Locked"), true),
        (w.is_uwp_core_window, "UWP", false),
        (recent, l.t("最近", "Recent"), false),
    ] {
        if show {
            let max = still.right()
                - if preview.is_none() && reason(item, w, s).is_some() {
                    92.
                } else {
                    4.
                };
            if position.x + 58. > max {
                position = still.min + vec2(6., position.y - still.top() + 23.);
            }
            position.x += tag(&p, label, position, false, highlight);
        }
    }
    let bottom = Rect::from_min_max(pos2(rect.left(), still.bottom()), rect.max);
    caption(&p, bottom, w, icon);
    p.rect_stroke(
        rect,
        8.,
        if active {
            Stroke::new(2.0_f32, FOCUS)
        } else {
            Stroke::new(1.0_f32, theme::OUTLINE)
        },
        StrokeKind::Inside,
    );
    if s.gallery.scroll_to_focus && s.gallery.focus == index {
        response.scroll_to_me(None);
    }
    response
        .on_hover_ui(|ui| {
            ui.set_max_width(440.);
            ui.strong(&w.title);
            theme::mono(ui, &metadata(w));
            if let Some(host) = w.host_pid {
                theme::label(ui, &format!("ApplicationFrameHost.exe · PID {host}"));
            }
            if let Some(why) = item.and_then(|a| a.reason.as_deref()) {
                theme::label(ui, why);
            }
        })
        .clicked()
}

fn reason(item: Option<&Artwork>, w: &Candidate, s: &State) -> Option<&'static str> {
    let l = s.lang;
    let why = item.and_then(|a| a.reason.as_deref());
    if w.is_minimized || why == Some("Minimized") {
        Some(l.t("最小化", "Minimized"))
    } else if why.is_some() || s.gallery.loading.is_none_or(|t| t.elapsed().as_secs() >= 2) {
        Some(l.t("無預覽", "No preview"))
    } else {
        None
    }
}
