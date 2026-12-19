//! Fixed-height virtual rows. A narrow split pane uses two lines per row.
use super::*;
use crate::{codes, jump, views::native};
use eframe::egui::{
    Align, CursorIcon, FontId, Layout, Response, ScrollArea, Sense, pos2,
    text::{LayoutJob, TextWrapping},
    vec2,
};

#[derive(Clone, Copy)]
struct Columns {
    compact: bool,
}
impl Columns {
    fn height(self) -> f32 {
        if self.compact { 46. } else { 28. }
    }

    fn line(
        self,
        ui: &mut Ui,
        cells: [&str; 5],
        color: Color32,
        header: bool,
        selected: bool,
    ) -> Response {
        let (rect, r) = ui.allocate_exact_size(
            vec2(ui.available_width(), self.height()),
            if header {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        if !ui.is_rect_visible(rect) {
            return r;
        }
        let p = ui.painter_at(rect);
        theme::row(
            ui,
            rect,
            !header && (r.hovered() || r.has_focus()),
            selected,
        );
        let row_h = if self.compact {
            rect.height() / 2.
        } else {
            rect.height()
        };
        let source = if self.compact {
            (rect.width() * 0.40).clamp(110., 205.)
        } else {
            (rect.width() * 0.24).clamp(179., 215.)
        };
        let mut x = rect.left();
        let mut y = rect.top();
        for (i, text) in cells.into_iter().enumerate() {
            if self.compact && i == 3 {
                x = rect.left();
                y += row_h;
            }
            let w = match i {
                0 if self.compact => (rect.width() * 0.42).min(153.),
                1 if self.compact => (rect.width() * 0.34).min(127.),
                0 => 153.,
                1 => 127.,
                2 if !self.compact => 94.,
                3 => source,
                _ => rect.right() - x - 8.,
            };
            let fg = if header {
                MUTED
            } else {
                match i {
                    0 | 2 => MUTED,
                    1 if text == "—" => TEXT_MUTED,
                    _ => TEXT,
                }
            };
            let font = if header || i == 2 {
                FontId::proportional(theme::SECTION_SIZE)
            } else {
                FontId::monospace(DATA_SIZE)
            };
            let marker = !header && i == 2;
            let indent = if marker { 18. } else { 6. };
            if marker {
                p.circle_filled(pos2(x + 9., y + row_h / 2.), 3., color);
            }
            let mut job = LayoutJob::simple_singleline(text.into(), font, fg);
            job.wrap = TextWrapping::truncate_at_width((w - indent - 6.).max(1.));
            let g = p.layout_job(job);
            p.galley(pos2(x + indent, y + (row_h - g.size().y) / 2.), g, fg);
            x += w;
        }
        r
    }
}

// Only the artifact scanner's rows describe files. An arbitrary event may
// contain a field named FilePath that does not point to diagnostic evidence.
fn artifact_path(e: &Entry) -> Option<&str> {
    if !e.id.starts_with(['d', 'w']) {
        return None;
    }
    e.details
        .get("FilePath")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
}

fn row_location(ui: &mut Ui, l: Lang, e: &Entry) -> bool {
    if let (Some(channel), Some(id)) = (&e.channel, e.event_record_id) {
        return jump::timeline_record(ui, l, channel, id);
    }
    if let Some(path) = artifact_path(e) {
        jump::file(ui, l, path);
    }
    false
}

impl Timeline {
    pub(super) fn table(&mut self, ui: &mut Ui, l: Lang, rows: &[Entry]) {
        let available = ui.available_width();
        let detail = self.selected.map(|_| (available * 0.37).clamp(303., 465.));
        let width = available - detail.map_or(0., |w| w + ui.spacing().item_spacing.x);
        // The viewport height stays fixed while the enclosing page scrolls.
        // Sizing from cursor().top() would move the bottom out of reach.
        let lanes = self.displayed_lanes() as f32;
        let height = (ui.clip_rect().height() - 250. - lanes * 24.).clamp(270., 560.);
        let columns = Columns {
            compact: width - native::ACTION_WIDTH - ui.spacing().item_spacing.x < 730.,
        };
        // Keep an integer number of rows even at the end of the list, where
        // egui clamps the requested offset against the viewport height.
        let row_height = columns.height();
        let body_height = ((height - row_height) / row_height).floor() * row_height;
        let visible = self.index.visible(rows, self.window);
        let offset = self.scroll.take().map(|row| {
            let visible = &self.index.rows[visible.clone()];
            let target = visible.partition_point(|&i| i <= row);
            // Center on a complete row. Fractional offsets split a two-line
            // record just below the header when jumping from the canvas.
            let h = columns.height();
            let ahead = ((height / h - 2.) / 2.).round().max(0.) as usize;
            (visible.len() - target).saturating_sub(ahead) as f32 * h
        });
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(width, height), Layout::top_down(Align::Min), |ui| {
                let visible = &self.index.rows[visible];
                ui.set_width(width);
                ui.shrink_clip_rect(ui.max_rect());
                ui.spacing_mut().item_spacing.y = 0.;
                native::row(
                    ui,
                    row_height,
                    |ui| {
                        columns.line(
                            ui,
                            [
                                &format!(
                                    "{}   {}",
                                    l.t("時間", "Timestamp"),
                                    crate::clock::zone(ui, l)
                                ),
                                l.t("T± 時差", "T± Delta"),
                                l.t("泳道", "Lane"),
                                l.t("來源", "Source"),
                                l.t("摘要", "Summary"),
                            ],
                            MUTED,
                            true,
                            false,
                        )
                    },
                    |ui| theme::label(ui, l.t("事件檢視器", "Event Viewer")),
                );
                if visible.is_empty() {
                    ui.add_space(16.);
                    theme::label(
                        ui,
                        l.t(
                            "此時段沒有符合條件的記錄",
                            "No matching entries in this interval",
                        ),
                    );
                    return;
                }
                ui.shrink_clip_rect(ui.available_rect_before_wrap());
                let mut area = ScrollArea::vertical()
                    .id_salt("timeline.table")
                    .auto_shrink([false, true])
                    .max_height(body_height);
                if let Some(y) = offset {
                    area = area.vertical_scroll_offset(y);
                }
                let mut clicked = None;
                area.show_rows(ui, columns.height(), visible.len(), |ui, range| {
                    for rank in range {
                        let row = visible[visible.len() - rank - 1];
                        let e = &rows[row];
                        let delta = self.anchor.map_or_else(
                            || "—".into(),
                            |anchor| {
                                diag_core::format_delta_ms(
                                    (e.timestamp_utc - rows[anchor].timestamp_utc)
                                        .num_milliseconds(),
                                )
                            },
                        );
                        let r = native::row(
                            ui,
                            row_height,
                            |ui| {
                                columns.line(
                                    ui,
                                    [
                                        &crate::clock::get(ui)
                                            .plain(e.timestamp_utc, "%m-%d %H:%M:%S%.3f"),
                                        &delta,
                                        lane_label(e.lane, l),
                                        &e.source,
                                        &e.summary,
                                    ],
                                    tint(e),
                                    false,
                                    self.selected == Some(row),
                                )
                            },
                            |ui| {
                                if row_location(ui, l, e) {
                                    // The selected details and the native view must
                                    // agree, even when T0 is on a different row.
                                    clicked = Some(row);
                                }
                            },
                        )
                        .on_hover_cursor(CursorIcon::PointingHand);
                        if r.clicked() {
                            clicked = Some(row);
                        }
                        r.on_hover_ui(|ui| {
                            ui.set_max_width(360.);
                            source_label(ui, e);
                            theme::label(ui, &e.timestamp_utc.to_rfc3339());
                            ui.label(&e.summary);
                            if let Some(code) = &e.code
                                && let Some(d) =
                                    diag_model::code_catalog::lookup_localized(code, l == Lang::En)
                                        .first()
                            {
                                theme::mono(ui, d.symbol);
                                theme::label(ui, d.spec);
                            }
                        });
                    }
                });
                if let Some(row) = clicked {
                    if detail.is_none() {
                        // Keep the selected row in view when splitting the table
                        // changes its row height and previous scroll offset.
                        self.scroll = Some(row);
                    }
                    self.pick(row, false);
                }
            });
            if let Some(width) = detail
                && let Some(row) = self.selected
            {
                ui.allocate_ui_with_layout(
                    vec2(width, height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(width);
                        ui.shrink_clip_rect(ui.max_rect());
                        self.details(ui, l, rows, row, height);
                    },
                );
            }
        });
    }

    fn details(&mut self, ui: &mut Ui, l: Lang, rows: &[Entry], row: usize, height: f32) {
        let e = &rows[row];
        ui.horizontal(|ui| {
            if ui
                .button(if self.anchor == Some(row) {
                    l.t("清除 T0", "Clear T0")
                } else {
                    l.t("設定 T0", "Set T0")
                })
                .clicked()
            {
                if self.anchor == Some(row) {
                    self.anchor = None;
                } else {
                    self.pick(row, true);
                    if !self.window.contains(ms(e)) {
                        self.window.place(ms(e), self.window.span);
                    }
                }
            }
            if let Some((_, id)) = e.channel.as_ref().zip(e.event_record_id) {
                let copy = ui
                    .button(l.t("複製記錄號", "Copy RecordID"))
                    .on_hover_text(format!("EventRecordID  {id}"));
                if copy.clicked() {
                    ui.ctx().copy_text(id.to_string());
                }
                copy.context_menu(|ui| {
                    if ui
                        .button(l.t("複製時間軸 ID", "Copy timeline ID"))
                        .clicked()
                    {
                        ui.ctx().copy_text(e.id.clone());
                        ui.close();
                    }
                });
            } else if ui.button(l.t("複製 ID", "Copy ID")).clicked() {
                ui.ctx().copy_text(e.id.clone());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(l.t("收起", "Close")).clicked() {
                    self.selected = None;
                    self.scroll = Some(row);
                }
            });
        });
        let mut pane = ScrollArea::vertical()
            .id_salt("timeline.detail")
            .max_height(height - 35.)
            .auto_shrink([false, true]);
        let id = ui.make_persistent_id("timeline.last_row");
        if ui.data_mut(|d| d.get_temp::<usize>(id)) != Some(row) {
            ui.data_mut(|d| d.insert_temp(id, row));
            pane = pane.vertical_scroll_offset(0.);
        }
        pane.show(ui, |ui| {
            ui.set_width((ui.available_width() - 8.).max(1.));
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            ui.spacing_mut().item_spacing.y = 5.;
            source_label(ui, e);
            if let Some(id) = e.incident_id.as_ref().filter(|id| !id.is_empty())
                && ui
                    .link(l.t("查看關聯事故", "Open linked incident"))
                    .clicked()
            {
                self.related_request = Some(id.clone());
            }
            // Show both readings of the same instant when matching Event Viewer.
            // The selected time base stays first. Conversion failure yields UTC once.
            let clock = crate::clock::get(ui);
            let format = "%Y-%m-%d %H:%M:%S%.3f";
            let stamp = clock.tagged(e.timestamp_utc, format);
            theme::label(ui, &stamp);
            if let (Some(channel), Some(id)) = (&e.channel, e.event_record_id) {
                let other = diag_core::DisplayClock(!clock.0).tagged(e.timestamp_utc, format);
                if other != stamp {
                    theme::label(ui, &other);
                }
                theme::mono(ui, &format!("{channel}  ·  RecordID #{id}"));
                ui.horizontal_wrapped(|ui| {
                    jump::exact_button(ui, l, channel, id);
                    jump::event(ui, l, Some(channel), Some(id));
                    theme::label(ui, "±5");
                });
            }
            theme::mono(ui, &e.summary);
            ui.horizontal_wrapped(|ui| {
                if let Some(code) = &e.code {
                    codes::event_badge(
                        ui,
                        l,
                        code,
                        Some(&e.details),
                        e.channel.as_deref(),
                        e.event_record_id,
                    );
                }
                if let Some(path) = artifact_path(e) {
                    jump::file(ui, l, path);
                }
            });
            if let Some(code) = &e.code {
                codes::inline(ui, l, code, &e.details, e.channel.as_deref());
            }
            ui.separator();
            theme::section_label(ui, l.t("原始欄位", "Raw fields"));
            for (k, v) in [
                ("ID", Some(e.id.as_str())),
                ("Incident", e.incident_id.as_deref()),
                ("Timestamp", Some(e.timestamp_utc.to_rfc3339().as_str())),
                ("Lane", Some(format!("{:?}", e.lane).as_str())),
                ("Kind", Some(format!("{:?}", e.kind).as_str())),
                ("Severity", Some(format!("{:?}", e.severity).as_str())),
            ]
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k, v)))
            .chain(e.details.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            {
                if k == "DumpFile" && e.source == "BugCheck 1001" {
                    ui.horizontal_wrapped(|ui| {
                        theme::label(ui, k);
                        jump::file(ui, l, v);
                    });
                } else {
                    theme::label(ui, k);
                }
                ui.add(
                    egui::Label::new(RichText::new(v).monospace().size(DATA_SIZE))
                        .selectable(true)
                        .wrap(),
                );
            }
        });
    }
}
