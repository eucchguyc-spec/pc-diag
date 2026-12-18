use super::*;
use cards::GAP;
use egui::{Align, Context, Key, Layout};

fn navigate(index: usize, count: usize, columns: usize, key: Key, shift: bool) -> usize {
    if count == 0 {
        return 0;
    }
    let last = count - 1;
    let i = index.min(last);
    let cols = columns.max(1);
    match key {
        Key::Tab if shift => i.checked_sub(1).unwrap_or(last),
        Key::Tab => (i + 1) % count,
        Key::ArrowLeft => i.saturating_sub(1),
        Key::ArrowRight => (i + 1).min(last),
        Key::ArrowUp => i.checked_sub(cols).unwrap_or(i),
        Key::ArrowDown if i / cols < last / cols => i.saturating_add(cols).min(last),
        _ => i,
    }
}

fn keys(ctx: &Context) -> Vec<(Key, bool)> {
    ctx.input_mut(|input| {
        let mut out = Vec::new();
        input.events.retain(|event| {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                repeat,
                ..
            } = event
                && !modifiers.alt
                && !modifiers.command
                && !modifiers.ctrl
                && matches!(
                    key,
                    Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::ArrowUp
                        | Key::ArrowDown
                        | Key::Tab
                        | Key::Enter
                        | Key::Escape
                )
            {
                if !repeat || !matches!(key, Key::Escape | Key::Enter) {
                    out.push((*key, modifiers.shift));
                }
                return false;
            }
            true
        });
        out
    })
}

fn toolbar(ui: &mut Ui, s: &mut State, search: &mut String) -> (bool, bool) {
    let l = s.lang;
    let mut refresh = false;
    let mut close = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 9.;
        let narrow = ui.available_width() < 880.;
        let title = if s.show_background {
            l.t("目標程序", "Processes")
        } else if narrow {
            l.t("選擇目標視窗", "Select window")
        } else {
            l.t("選擇目標視窗 · 最近使用", "Select window · Recent first")
        };
        ui.label(
            RichText::new(title)
                .color(TEXT)
                .size(if narrow { 16. } else { 18. })
                .strong(),
        );
        let count = if s.show_background {
            s.processes.len()
        } else {
            s.windows.len()
        };
        let suffix = if s.show_background {
            l.t(" 個程序", " processes")
        } else {
            l.t(" 個視窗", " windows")
        };
        theme::mono(ui, &format!("{count}{suffix}"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            close = ui
                .add_sized([86., 32.], Button::new(l.t("關閉  Esc", "Close  Esc")))
                .clicked();
            let label = if s.show_background {
                l.t("更新清單", "Refresh list")
            } else {
                l.t("重新擷取縮圖", "Refresh previews")
            };
            refresh = ui
                .add_sized(
                    [if l == Lang::En { 128. } else { 110. }, 32.],
                    Button::new(label),
                )
                .clicked();
            let hint = if s.show_background {
                l.t("搜尋 exe 或 PID", "Search exe or PID")
            } else {
                l.t("搜尋視窗標題、exe 或 PID", "Search title, exe or PID")
            };
            let query = ui.add_sized(
                [ui.available_width().max(60.), 32.],
                egui::TextEdit::singleline(search)
                    .id_salt("window-search")
                    .margin(egui::Margin::symmetric(9, 7))
                    .hint_text(hint),
            );
            if query.changed() {
                s.gallery.focus = 0;
                s.gallery.scroll_to_focus = true;
            }
            if std::mem::take(&mut s.gallery.refocus) {
                query.request_focus();
            }
        });
    });
    (refresh, close)
}

fn grid(ui: &mut Ui, s: &mut State, indices: &[usize], cols: usize, body: f32) -> Option<usize> {
    let mut clicked = None;
    let l = s.lang;
    let width = (ui.available_width() - 11. - (cols - 1) as f32 * GAP) / cols as f32;
    let height = if s.show_background {
        theme::ROW_HEIGHT
    } else {
        // At minimum height leave both captions visible. The thumbnail
        // renderer fits the original aspect ratio within the shorter slot.
        let natural = (width - 8.) * 9. / 16. + cards::CAPTION_SPACE;
        natural.min(((body - GAP) * 0.5).max(132.))
    };
    // Reserve the same height while typing or reloading. A compact list
    // should not leave an empty third row below the cards.
    let body = if s.show_background {
        body
    } else {
        let rows = if s.gallery.waiting {
            2
        } else {
            s.windows.len().div_ceil(cols).max(2)
        };
        body.min((height + GAP) * rows as f32 - GAP)
    };
    if indices.is_empty() {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), body));
        let label = if let Some(msg) = s.gallery.error.as_deref() {
            msg
        } else if s.gallery.waiting {
            l.t("正在讀取視窗…", "Loading windows…")
        } else if s.show_background {
            l.t("沒有相符程序", "No matching processes")
        } else {
            l.t("沒有相符視窗", "No matching windows")
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(15.),
            MUTED,
        );
        return None;
    }
    let n = indices.len().div_ceil(cols);
    let gap = if s.show_background { 0. } else { GAP };
    let stride = height + gap;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = gap;
        let mut area = ScrollArea::vertical()
            .id_salt(("alt-tab-grid", s.show_background))
            .max_height(body)
            .auto_shrink([false, false]);
        if s.gallery.scroll_to_focus {
            let row = s.gallery.focus / cols;
            let start = (row as f32 * stride - (body - height) / 2.).max(0.);
            area = area.vertical_scroll_offset(start.min((n as f32 * stride - gap - body).max(0.)));
        }
        area.show_rows(ui, height, n, |ui, range| {
            for row in range {
                let (_, line) = ui.allocate_space(vec2(ui.available_width(), height));
                for col in 0..cols {
                    let index = row * cols + col;
                    let Some(&i) = indices.get(index) else { break };
                    if s.show_background {
                        let process = &s.processes[i];
                        let text =
                            RichText::new(format!("{}  ·  PID {}", process.name, process.pid))
                                .monospace()
                                .size(theme::DATA_SIZE);
                        theme::row(
                            ui,
                            line,
                            ui.rect_contains_pointer(line),
                            index == s.gallery.focus,
                        );
                        if ui
                            .put(
                                line,
                                Button::selectable(index == s.gallery.focus, text)
                                    .frame(false)
                                    .truncate(),
                            )
                            .clicked()
                        {
                            clicked = Some(i);
                        }
                    } else {
                        let rect = Rect::from_min_size(
                            line.min + vec2(col as f32 * (width + GAP), 0.),
                            vec2(width, height),
                        );
                        if cards::card(ui, rect, index, &s.windows[i], s) {
                            clicked = Some(i);
                        }
                    }
                }
            }
        });
    });
    s.gallery.scroll_to_focus = false;
    clicked
}

fn confirm(s: &mut State, index: usize) {
    if s.show_background {
        s.select_process(&s.processes[index].clone());
    } else {
        let item = s.windows[index].clone();
        s.select_candidate(&item);
        s.gallery.selected_icon = s
            .gallery
            .items
            .get_mut(&item.hwnd_raw)
            .and_then(|a| a.icon.take());
    }
}

fn dismiss(s: &mut State, search: &mut String) {
    s.gallery.dismiss();
    s.windows.clear();
    s.processes.clear();
    s.show_background = false;
    search.clear();
}

pub(super) fn show(ctx: &Context, s: &mut State, search: &mut String) {
    let screen = ctx.content_rect().size();
    let w = (screen.x * 0.865).min(1460.) - 36.;
    let h = (screen.y * 0.8 - 36.).max(240.);
    let keys = keys(ctx);
    if keys.iter().any(|(k, _)| *k == Key::Escape) {
        dismiss(s, search);
        return;
    }
    let l = s.lang;
    let mut close = false;
    let frame = theme::modal_frame().inner_margin(17.);
    let modal = egui::Modal::new(egui::Id::new("fps-window-picker"))
        .frame(frame)
        .backdrop_color(theme::MODAL_SCRIM)
        .show(ctx, |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing.y = 12.;
            let (refresh, exit) = toolbar(ui, s, search);
            close = exit;
            if refresh {
                if s.show_background {
                    s.send(Action::ListProcesses);
                } else {
                    s.gallery.reload(&mut s.windows);
                }
            }
            let indices = matches(s, search);
            let cols = if s.show_background {
                1
            } else if w >= 976. {
                4
            } else {
                3
            };
            s.gallery.focus = s.gallery.focus.min(indices.len().saturating_sub(1));
            let mut enter = false;
            for (key, shift) in keys {
                if key == Key::Enter {
                    enter = true;
                    break;
                }
                s.gallery.focus = navigate(s.gallery.focus, indices.len(), cols, key, shift);
                s.gallery.scroll_to_focus = true;
                s.gallery.refocus = true;
            }
            let choice = grid(ui, s, &indices, cols, h - 90.);
            if let Some(i) =
                choice.or_else(|| indices.get(s.gallery.focus).copied().filter(|_| enter))
            {
                confirm(s, i);
                close = true;
            }
            ui.horizontal(|ui| {
                let auto =
                    s.session_config.target_pid.is_none() && s.session_config.target_exe.is_none();
                if ui
                    .add(Button::selectable(auto, automatic(l)).min_size(vec2(0., 28.)))
                    .clicked()
                {
                    s.select_auto();
                    close = true;
                }
                ui.add_space(8.);
                if ui
                    .checkbox(
                        &mut s.show_background,
                        l.t("顯示所有背景進程", "Show all background processes"),
                    )
                    .changed()
                {
                    s.gallery.focus = 0;
                    s.gallery.scroll_to_focus = true;
                    s.gallery.refocus = true;
                    search.clear();
                    if s.show_background {
                        s.gallery.dismiss();
                        s.gallery.visible = true;
                        s.windows.clear();
                        s.send(Action::ListProcesses);
                    } else {
                        s.processes.clear();
                        s.gallery.reload(&mut s.windows);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.available_width() > 224. {
                        theme::label(
                            ui,
                            l.t(
                                "Tab / 方向鍵  切換     Enter  選定",
                                "Tab / Arrows   Move     Enter   Select",
                            ),
                        );
                    }
                    if s.gallery.loading.is_some() {
                        ui.spinner();
                    }
                });
            });
        });
    if close || modal.should_close() {
        dismiss(s, search);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tab_wraps_and_grid_arrows_clamp_across_partial_rows() {
        assert_eq!(navigate(7, 8, 3, Key::Tab, false), 0);
        assert_eq!(navigate(0, 8, 4, Key::Tab, true), 7);
        assert_eq!(navigate(5, 8, 3, Key::ArrowDown, false), 7);
        assert_eq!(navigate(3, 6, 4, Key::ArrowDown, false), 5);
        assert_eq!(navigate(4, 6, 4, Key::ArrowUp, false), 0);
        for n in 0usize..35 {
            for cols in [0, 1, 3, 4] {
                for k in [
                    Key::ArrowDown,
                    Key::ArrowUp,
                    Key::ArrowLeft,
                    Key::ArrowRight,
                    Key::Tab,
                ] {
                    for i in 0..=n {
                        assert!(navigate(i, n, cols, k, false) < n.max(1));
                        assert!(navigate(i, n, cols, k, true) < n.max(1));
                    }
                }
            }
        }
    }
}
