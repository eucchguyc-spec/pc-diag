//! On-demand, per-HWND picking. Recording still binds to process identity only.
use super::{Action, Lang, State, fitted};
use crate::{
    state::PickerPreview,
    theme::{self, MUTED, TEXT},
};
use diag_model::CaptureWindowCandidate as Candidate;
use eframe::egui::{
    self, Align2, Button, FontId, Rect, RichText, ScrollArea, Sense, Ui, pos2, vec2,
};

mod cards;
mod gallery;
mod modal;
pub(crate) use gallery::WindowGallery;
#[cfg(test)]
mod tests;

fn automatic(l: Lang) -> &'static str {
    l.t("自動 · 前景視窗", "Auto · foreground window")
}

/// Editing the next recording never changes the source of an existing plot.
pub(super) fn previous_settings(s: &State) -> Option<String> {
    let recorded = &s.recording.as_ref()?.config;
    if recorded == &s.session_config {
        return None;
    }
    let identity = match recorded.target_pid {
        Some(pid) => format!("PID {pid}"),
        None => recorded
            .target_exe
            .clone()
            .unwrap_or_else(|| automatic(s.lang).into()),
    };
    let mut text = format!(
        "{}  ·  {}  ·  {} s / {} ms",
        s.lang.t("上次錄製設定", "Previous recording"),
        identity,
        recorded.duration_secs,
        recorded.interval_ms,
    );
    if let Some(title) = &recorded.target_window_title {
        text.push_str("  ·  ");
        text.push_str(title);
    }
    Some(text.replace(char::is_control, " "))
}

fn matches_query(query: &str, title: &str, exe: &str, pid: u32) -> bool {
    query.is_empty()
        || title.to_lowercase().contains(query)
        || exe.to_lowercase().contains(query)
        || pid.to_string().contains(query)
}

fn matches(s: &State, search: &str) -> Vec<usize> {
    let query = search.trim().to_lowercase();
    if s.show_background {
        s.processes
            .iter()
            .enumerate()
            .filter(|(_, p)| matches_query(&query, "", &p.name, p.pid))
            .map(|(i, _)| i)
            .collect()
    } else {
        s.windows
            .iter()
            .enumerate()
            .filter(|(_, w)| matches_query(&query, &w.title, &w.process_name, w.pid))
            .map(|(i, _)| i)
            .collect()
    }
}

fn metadata(w: &Candidate) -> String {
    let (width, height) = w.window_size;
    let size = if width == 0 || height == 0 {
        String::new()
    } else {
        format!(" · {width}×{height}")
    };
    if w.process_name.is_empty() {
        format!("PID {}{size}", w.pid)
    } else {
        format!("{} · PID {}{size}", w.process_name, w.pid)
    }
}

// Keep the PID and executable visible even when a browser or game title
// spans hundreds of characters. Never cut a UTF-8 string by byte index.
fn selected_label(ui: &Ui, rect: Rect, s: &State) -> String {
    let cfg = &s.session_config;
    let l = s.lang;
    let (title, tail) = match &s.picker {
        Some(PickerPreview::Click(hover)) => (
            hover
                .as_ref()
                .map_or(l.t("點選中", "Picking"), |w| w.window_title.as_str()),
            hover.as_ref().map_or_else(
                || l.t("Esc 取消", "Esc to cancel").into(),
                |w| format!("({})  ·  {}", w.pid, l.t("Esc 取消", "Esc to cancel")),
            ),
        ),
        Some(PickerPreview::Delay(_)) => (
            l.t("切換至目標視窗", "Switch to target window"),
            l.t("Esc 取消", "Esc to cancel").into(),
        ),
        None => match cfg.target_pid {
            Some(pid) => {
                let exe = s.target_name.as_deref().unwrap_or("");
                if let Some(title) = cfg.target_window_title.as_deref() {
                    (
                        title,
                        if exe.is_empty() {
                            format!("·  PID {pid}")
                        } else {
                            format!("·  {exe} (PID {pid})")
                        },
                    )
                } else {
                    (exe, format!("(PID {pid})"))
                }
            }
            None => (
                cfg.target_exe.as_deref().unwrap_or_else(|| automatic(l)),
                String::new(),
            ),
        },
    };
    let title = title.replace(char::is_control, " ");
    let p = ui.painter_at(rect);
    let font = FontId::proportional(14.);
    let mut title_rect = rect;
    if !tail.is_empty() {
        let mono = FontId::monospace(theme::DATA_SIZE);
        let tail_width = p.layout_no_wrap(tail.clone(), mono.clone(), MUTED).size().x;
        let title_width = p.layout_no_wrap(title.clone(), font.clone(), TEXT).size().x;
        let start = (rect.left() + title_width + 8.)
            .min(rect.right() - tail_width)
            .max(rect.left());
        title_rect.max.x = start - 7.;
        p.text(
            pos2(rect.right().min(start + tail_width), rect.center().y + 1.5),
            Align2::RIGHT_CENTER,
            &tail,
            mono,
            if s.picker.is_some() { TEXT } else { MUTED },
        );
    }
    if title_rect.width() > 5. {
        fitted(&p, title_rect, &title, font, TEXT);
    }
    format!("{title}  {tail}")
}

fn open(s: &mut State, search: &mut String, ctx: &egui::Context) {
    search.clear();
    s.show_background = false;
    s.gallery.reload(&mut s.windows);
    ctx.request_repaint();
}

fn selector(ui: &mut Ui, s: &mut State, search: &mut String, width: f32) {
    let l = s.lang;
    let picking = s.picker.is_some();
    let response = ui.add_enabled(!picking, Button::new("").min_size(vec2(width, 46.)));
    let rect = response.rect.shrink2(vec2(10., 0.));
    let p = ui.painter_at(rect);
    let icon = Rect::from_center_size(pos2(rect.left() + 13., rect.center().y), vec2(26., 26.));
    cards::app_icon(
        &p,
        icon,
        s.gallery.selected_icon.as_ref(),
        s.target_name.as_deref().unwrap_or(""),
    );
    let mut area = rect;
    area.min.x += 36.;
    let empty = s.session_config.target_pid.is_none() && s.session_config.target_exe.is_none();
    let full = if !picking && empty {
        let label = l.t(
            "選擇目標視窗…  (Alt+Tab 視圖)",
            "Select target window…  (Alt+Tab view)",
        );
        let mut top = area;
        top.max.y = area.center().y;
        fitted(&p, top, label, FontId::proportional(14.), TEXT);
        fitted(
            &p,
            top.translate(vec2(0., 19.)),
            automatic(l),
            FontId::proportional(12.),
            MUTED,
        );
        label.into()
    } else {
        selected_label(ui, area, s)
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &full)
    });
    if response.on_hover_text(full).clicked() {
        open(s, search, ui.ctx());
    }
}

fn action(ui: &mut Ui, label: &str, width: f32, enabled: bool, active: bool) -> bool {
    let button = Button::new(RichText::new(label).size(13.))
        .selected(active)
        .min_size(vec2(width, 46.));
    ui.add_enabled(enabled, button).clicked()
}

pub(super) fn show(ui: &mut Ui, s: &mut State, search: &mut String) {
    let l = s.lang;
    s.gallery
        .ensure_icon(s.target_hwnd.zip(s.session_config.target_pid));
    s.gallery.poll(ui.ctx(), &mut s.windows);
    ui.horizontal(|ui| {
        if ui.available_width() >= 825. {
            theme::label(ui, l.t("目標視窗", "Target"));
        }
        let idle = s.picker.is_none();
        let clicking = matches!(&s.picker, Some(PickerPreview::Click(_)));
        let delay = match &s.picker {
            Some(PickerPreview::Delay(n)) => Some(*n),
            _ => None,
        };
        let widths = [86., 104., 118.];
        let width =
            ui.available_width() - widths.iter().sum::<f32>() - 3. * ui.spacing().item_spacing.x;
        selector(ui, s, search, width.max(1.));
        if action(ui, l.t("更換視窗", "Change"), widths[0], idle, false) {
            open(s, search, ui.ctx());
        }
        let pick = if clicking {
            l.t("點選中", "Picking…")
        } else {
            l.t("點選視窗", "Pick window")
        };
        if action(ui, pick, widths[1], idle || clicking, clicking) {
            s.send(if clicking {
                Action::CancelPicker
            } else {
                Action::PickWindow
            });
        }
        let lock = delay.map_or_else(
            || l.t("3s 只選前景", "Lock in 3s").to_owned(),
            |n| format!("{n}s…"),
        );
        if action(
            ui,
            &lock,
            widths[2],
            idle || delay.is_some(),
            delay.is_some(),
        ) {
            s.send(if idle {
                Action::PickForeground
            } else {
                Action::CancelPicker
            });
        }
    });

    if s.gallery.visible {
        modal::show(ui.ctx(), s, search);
    }
}
