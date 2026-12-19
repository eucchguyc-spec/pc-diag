//! Clipped UTC grid, fixed-cost lane rendering and pointer interaction.
use super::*;
use eframe::egui::{Align2, CursorIcon, FontId, Rect, Sense, pos2, vec2};
use std::time::Duration;

impl Timeline {
    pub(super) fn canvas(&mut self, ui: &mut Ui, l: Lang, snap: &SystemSnapshot, rows: &[Entry]) {
        let lane_h = if ui.ctx().content_rect().height() < 680. {
            19.
        } else {
            24.
        };
        let n = self.displayed_lanes();
        if n == 0 {
            theme::label(
                ui,
                l.t(
                    "篩選後沒有記錄。可切換至完整記錄或顯示全部泳道。",
                    "No matching entries. Try Full Log or show all lanes.",
                ),
            );
            return;
        }
        let size = vec2(ui.available_width(), 25. + n as f32 * lane_h);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        if !ui.is_rect_visible(rect) || rect.width() < 170. {
            return;
        }
        let plot = Rect::from_min_max(rect.min + vec2(128., 25.), rect.max - vec2(7., 0.));
        let pointer = response.hover_pos().filter(|pos| plot.contains(*pos));
        let span = self.window.span;
        let start = self.window.start;
        if response.dragged() {
            self.window
                .drag(f64::from(response.drag_delta().x / plot.width()));
        } else if let Some(pos) = pointer {
            // Consume the wheel only above the data field. Otherwise the outer
            // page receives it, e.g. when scrolling over a lane label.
            let wheel = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
            if wheel != 0. {
                self.window
                    .wheel(f64::from((pos.x - plot.left()) / plot.width()), wheel);
            }
        }
        if span != self.window.span || start != self.window.start {
            self.navigate(rows);
        }
        let w = self.window;
        let x = |t| plot.left() + plot.width() * w.fraction(t);
        let p = ui.painter_at(rect);
        let latest = rows.last().map_or(snap.captured_at_utc, |e| {
            e.timestamp_utc.max(snap.captured_at_utc)
        });
        let clock = crate::clock::get(ui);
        let tick = |at: i64| -> String {
            let offset = Duration::from_millis((latest.timestamp_millis() - at).unsigned_abs());
            let stamp = latest - offset;
            let fmt = if w.span < 60_000 {
                "%H:%M:%S%.3f"
            } else if w.span < HOUR {
                "%H:%M:%S"
            } else {
                "%m-%d %H:%M"
            };
            clock.plain(stamp, fmt)
        };
        let font = FontId::monospace(DATA_SIZE);
        p.text(
            rect.min + vec2(0., 10.),
            Align2::LEFT_CENTER,
            crate::clock::zone(ui, l),
            font.clone(),
            MUTED,
        );
        // Edge labels point inward, so leave 1.5 text widths between
        // ticks plus a readable gutter. Account for custom monospace fonts.
        let label = p.layout_no_wrap(tick(w.start), font.clone(), MUTED);
        let stride = label.size().x * 1.5 + 26.;
        let ticks = ((plot.width() / stride) as i64).clamp(1, 10);
        for i in 0..=ticks {
            let t = w.start + (w.span * i) / ticks;
            let x = x(t);
            p.vline(x, plot.top() - 4. ..=plot.top(), (1., BORDER_HAIRLINE));
            let align = if i == 0 {
                Align2::LEFT_CENTER
            } else if i == ticks {
                Align2::RIGHT_CENTER
            } else {
                Align2::CENTER_CENTER
            };
            p.text(
                pos2(x, rect.top() + 10.),
                align,
                tick(t),
                font.clone(),
                MUTED,
            );
        }
        if let Some(g) = self.index.groups.get(self.cluster) {
            let a = x(ms(&rows[g.first])).max(plot.left());
            let b = x(ms(&rows[g.last])).min(plot.right());
            if a <= b {
                p.rect_filled(
                    Rect::from_min_max(pos2(a - 2., plot.top()), pos2(b + 2., plot.bottom())),
                    0,
                    theme::BG_SUBTLE,
                );
            }
        }
        // Draw T0 behind the data so it never masks the severity colour.
        if let Some(row) = self.anchor {
            let at = ms(&rows[row]);
            if w.contains(at) {
                let x = x(at);
                p.vline(x, plot.y_range(), (1., theme::ACCENT));
                p.circle_filled(pos2(x, plot.top() + 3.), 3., theme::ACCENT);
            }
        }
        let mut y = plot.top() + lane_h / 2.;
        let mut near = None;
        let mut best = 9_f32;
        for lane in Lane::ALL {
            let key = lane as usize;
            if !self.lane_visible(key) {
                continue;
            }
            let cy = y;
            y += lane_h;
            if cy + lane_h / 2. < p.clip_rect().top() || cy - lane_h / 2. > p.clip_rect().bottom() {
                continue;
            }
            p.text(
                pos2(rect.left(), cy),
                Align2::LEFT_CENTER,
                lane_label(lane, l),
                FontId::proportional(theme::SECTION_SIZE),
                MUTED,
            );
            p.hline(
                rect.x_range(),
                cy + lane_h / 2. - 0.5,
                (1., BORDER_HAIRLINE),
            );
            let count =
                self.index.lanes[key].visit(w, (plot.width() / 5.) as usize, |row, count| {
                    let e = &rows[row];
                    let c = pos2(x(ms(e)), cy);
                    let color = tint(e);
                    let height = if count > 1 {
                        13.
                    } else if e.kind == Kind::Activity {
                        7.
                    } else {
                        10.
                    };
                    p.rect_filled(Rect::from_center_size(c, vec2(3., height)), 0., color);
                    if self.selected == Some(row) {
                        p.circle_stroke(c, 7., (1., TEXT));
                    }
                    if let Some(pos) = pointer {
                        let distance = c.distance(pos);
                        if distance < best {
                            near = Some((row, c, count));
                            best = distance;
                        }
                    }
                });
            p.text(
                pos2(plot.left() - 15., cy),
                Align2::RIGHT_CENTER,
                count.to_string(),
                font.clone(),
                if count == 0 { TEXT_MUTED } else { TEXT },
            );
        }
        if let Some((row, c, count)) = near.filter(|_| !response.dragged()) {
            p.circle_stroke(c, 7., (1.5, TEXT));
            if response.clicked() {
                self.pick(row, true);
            }
            response
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_ui(|ui| {
                    ui.set_max_width(366.);
                    let e = &rows[row];
                    source_label(ui, e);
                    theme::label(ui, &clock.tagged(e.timestamp_utc, "%Y-%m-%d  %H:%M:%S%.3f"));
                    ui.label(&e.summary);
                    if count > 1 {
                        theme::label(
                            ui,
                            &format!(
                                "{count}  {}",
                                l.t(
                                    "筆重疊記錄 · 完整明細見下表",
                                    "overlapping entries · all rows below"
                                )
                            ),
                        );
                    }
                });
        } else if response.dragged() {
            response.on_hover_cursor(CursorIcon::Grabbing);
        } else if pointer.is_some() {
            response.on_hover_cursor(CursorIcon::Grab);
        }
    }
}
