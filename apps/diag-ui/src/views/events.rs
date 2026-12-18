use super::*;
use crate::{
    codes::{self, Fields},
    jump,
};
use diag_model::{EventsReport, Incident, RawEventRecord};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Filter {
    #[default]
    All,
    Type(IncidentCategory),
    Tag(Tag),
}

#[derive(Default)]
pub(super) struct Events {
    filter: Filter,
    matching: Vec<usize>,
    selected: Option<usize>,
    jump: Option<usize>,
}

const WEIGHTS: [f32; 4] = [29., 22., 18., 31.];
const HEIGHT: f32 = 28.;

#[derive(Default, Clone, Copy)]
struct Location<'a> {
    channel: Option<&'a str>,
    record: Option<u64>,
    file: Option<&'a str>,
}

impl Location<'_> {
    fn show(self, ui: &mut Ui, l: Lang) {
        if let Some(path) = self.file {
            jump::file(ui, l, path);
        } else {
            jump::event(ui, l, self.channel, self.record);
        }
    }
}

fn power(e: &RawEventRecord) -> bool {
    e.event_id == 41
        && e.provider
            .eq_ignore_ascii_case("Microsoft-Windows-Kernel-Power")
}

fn bugcheck_event(r: &RawEventRecord) -> bool {
    r.event_id == 1001
        && (r.provider.eq_ignore_ascii_case("BugCheck")
            || r.provider
                .eq_ignore_ascii_case("Microsoft-Windows-WER-SystemErrorReporting"))
}

fn stop(e: &RawEventRecord) -> Option<u32> {
    let value = e.fields.get("BugcheckCode")?.trim();
    value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .map_or_else(|| value.parse().ok(), |s| u32::from_str_radix(s, 16).ok())
}

// A grouped incident may contain other faults. In particular a WHEA incident
// can be anchored on Kernel-Power. Never send its code to that unrelated ID.
fn primary(i: &Incident) -> Location<'_> {
    let code = i.primary_code.as_str();
    let bugcheck = code
        .strip_prefix("0x")
        .and_then(|s| u32::from_str_radix(s, 16).ok());
    let lke = code
        .strip_prefix("LKE-")
        .and_then(|s| u32::from_str_radix(s, 16).ok());
    let qualified = code
        .rsplit_once('-')
        .and_then(|(p, n)| Some((p, n.parse::<u32>().ok()?)));
    let raw = i
        .related_events
        .iter()
        .filter(|r| r.channel.is_some() && r.event_record_id.is_some())
        .filter(|r| {
            if code == "KP41" {
                return power(r);
            }
            if i.category == IncidentCategory::Bsod {
                return (power(r) || bugcheck_event(r))
                    && (bugcheck == stop(r)
                        || r.timestamp_utc == i.timestamp_utc && stop(r).unwrap_or_default() == 0);
            }
            qualified.is_some_and(|(p, n)| {
                r.event_id == n
                    && match p {
                        "WHEA" => {
                            r.timestamp_utc <= i.timestamp_utc
                                && r.provider
                                    .eq_ignore_ascii_case("Microsoft-Windows-WHEA-Logger")
                        }
                        _ => r.provider.eq_ignore_ascii_case(p),
                    }
            })
        })
        .min_by_key(|r| {
            (
                bugcheck.is_some() && stop(r) != bugcheck,
                (r.timestamp_utc - i.timestamp_utc).abs(),
            )
        });
    if let Some(r) = raw {
        return Location {
            channel: r.channel.as_deref(),
            record: r.event_record_id,
            file: None,
        };
    }
    let Some(n) = bugcheck.or(lke) else {
        return Location::default();
    };
    let wer = i
        .related_wer
        .iter()
        .filter(|r| {
            r.event_type.eq_ignore_ascii_case(if lke.is_some() {
                "LiveKernelEvent"
            } else {
                "BlueScreen"
            }) && r
                .code
                .as_deref()
                .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
                == Some(n)
        })
        .min_by_key(|r| {
            (
                r.channel.is_none() || r.event_record_id.is_none(),
                (r.timestamp_utc - i.timestamp_utc).abs(),
            )
        });
    if let Some(r) = wer
        && let (Some(channel), Some(id)) = (&r.channel, r.event_record_id)
    {
        return Location {
            channel: Some(channel),
            record: Some(id),
            file: None,
        };
    }
    let file = i
        .related_dumps
        .iter()
        .filter(|d| d.bugcheck_code == Some(n))
        .min_by_key(|d| (d.timestamp_utc - i.timestamp_utc).abs())
        .map(|d| d.file_path.as_str())
        .or_else(|| wer?.file_path.as_deref());
    Location {
        file,
        ..Default::default()
    }
}

pub(super) fn incident_row(ui: &mut Ui, l: Lang, i: &Incident, selected: bool) -> Response {
    let origin = primary(i);
    let row = native::row(
        ui,
        HEIGHT,
        |ui| {
            line(
                ui,
                WEIGHTS,
                [
                    Cell::code(crate::clock::get(ui).plain(
                        i.timestamp_utc,
                        if ui.available_width() >= 840. {
                            "%Y-%m-%d %H:%M:%S%.3f"
                        } else {
                            "%m-%d %H:%M:%S%.3f"
                        },
                    ))
                    .tint(MUTED),
                    Cell::new(category(l, i.category)),
                    Cell::code(&i.primary_code),
                    Cell::code(i.device_or_file.as_deref().unwrap_or(NA)).tint(MUTED),
                ],
                HEIGHT,
                if selected { Row::Selected } else { Row::Link },
            )
        },
        |ui| origin.show(ui, l),
    );
    // Use the existing cell gutter for a compact severity marker. Keep the
    // source text and identifiers neutral, with their hit targets unchanged.
    if i.severity != Severity::Info {
        ui.painter().circle_filled(
            pos2(
                row.rect.left() + row.rect.width() * WEIGHTS[0] / 100.,
                row.rect.center().y,
            ),
            3.,
            color(i.severity),
        );
    }
    let mut bounds = row.rect;
    bounds.min.x += row.rect.width() * (WEIGHTS[0] + WEIGHTS[1]) / 100.;
    bounds.set_width(row.rect.width() * WEIGHTS[2] / 100.);
    let code = ui.interact(bounds, row.id.with("primary_code"), Sense::click());
    let fields = code.clicked().then(|| incident_context(i));
    codes::event_explain(
        code,
        l,
        &i.primary_code,
        fields.as_ref(),
        origin.channel,
        origin.record,
    );
    row
}

fn dump_fields(params: &[u64; 4]) -> Fields {
    params
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("P{}", i + 1), format!("0x{p:X}")))
        .collect()
}

// A grouped incident can include multiple crashes. Match the primary code
// before passing evidence to the decoder.
fn incident_context(event: &Incident) -> Fields {
    let kp = event.related_events.iter().filter(|e| power(e));
    if event.primary_code == "KP41" {
        return kp
            .min_by_key(|e| {
                (e.timestamp_utc - event.timestamp_utc)
                    .num_milliseconds()
                    .unsigned_abs()
            })
            .map(|e| e.fields.clone())
            .unwrap_or_default();
    }
    if let Some(n) = event
        .primary_code
        .strip_prefix("0x")
        .and_then(|v| u32::from_str_radix(v, 16).ok())
    {
        if let Some(d) = event
            .related_dumps
            .iter()
            .filter(|d| d.bugcheck_code == Some(n) && d.parse_error.is_none())
            .min_by_key(|d| {
                (d.timestamp_utc - event.timestamp_utc)
                    .num_milliseconds()
                    .unsigned_abs()
            })
        {
            return dump_fields(&d.params);
        }
        if let Some(r) = kp.filter(|e| stop(e) == Some(n)).min_by_key(|e| {
            (e.timestamp_utc - event.timestamp_utc)
                .num_milliseconds()
                .unsigned_abs()
        }) {
            return r.fields.clone();
        }
        if let Some(w) = event.related_wer.iter().find(|w| {
            w.event_type.eq_ignore_ascii_case("BlueScreen")
                && w.code
                    .as_deref()
                    .and_then(|c| u32::from_str_radix(c.trim_start_matches("0x"), 16).ok())
                    == Some(n)
        }) {
            return w.params.clone();
        }
    }
    Fields::new()
}

impl Events {
    pub(super) fn rebuild(&mut self, events: Option<&EventsReport>) {
        self.matching.clear();
        self.selected = None;
        self.jump = None;
        if let Some(events) = events {
            self.matching
                .extend(
                    events
                        .incidents
                        .iter()
                        .enumerate()
                        .filter_map(|(i, incident)| {
                            let hit = match self.filter {
                                Filter::All => true,
                                Filter::Type(c) => incident.category == c,
                                Filter::Tag(t) => incident.tags.contains(&t),
                            };
                            hit.then_some(i)
                        }),
                );
            self.matching
                .sort_by_key(|&i| std::cmp::Reverse(events.incidents[i].timestamp_utc));
            self.selected = self.matching.first().copied();
        }
    }

    pub(super) fn open(&mut self, idx: usize) {
        self.jump = Some(idx);
    }

    pub(super) fn show(&mut self, ui: &mut Ui, s: &mut State, events: Option<&EventsReport>) {
        let l = s.lang;
        ui.horizontal_wrapped(|ui| {
            theme::label(ui, l.t("查詢範圍", "Time range"));
            ui.add_enabled_ui(!s.busy(), |ui| {
                ui.horizontal(|ui| {
                    for days in [7, 14, 30] {
                        if theme::tab(ui, s.days == days, &format!("{days}d")).clicked()
                            && s.days != days
                        {
                            s.days = days;
                            s.send(Action::Refresh);
                        }
                    }
                });
            });
            if let Some(r) = events {
                ui.separator();
                theme::label(ui, l.t("正常關機", "Normal shutdowns"));
                theme::mono(ui, &r.summary.normal_shutdown_count.to_string());
            }
        });
        let Some(r) = events else {
            empty(ui, l);
            return;
        };
        if let Some(tag) = s.focus.take() {
            self.filter = Filter::Tag(tag);
            self.rebuild(Some(r));
            self.selected = self.matching.first().copied();
        }
        if let Some(idx) = self.jump.take() {
            self.filter = Filter::All;
            self.rebuild(Some(r));
            self.selected = Some(idx);
        }
        let mut choice = self.filter;
        ui.horizontal_wrapped(|ui| {
            let mut tab = |filter, label: &str, count: usize| {
                let active = filter == self.filter;
                if theme::count_tab(ui, active, label, count, None).clicked() {
                    choice = if active { Filter::All } else { filter };
                }
            };
            tab(Filter::All, l.t("全部", "All"), r.incidents.len());
            for c in IncidentCategory::ALL {
                tab(
                    Filter::Type(c),
                    category(l, c),
                    r.summary.by_category.get(&c).copied().unwrap_or(0) as usize,
                );
            }
            if let Filter::Tag(t) = self.filter {
                tab(self.filter, tag_text(l, t), self.matching.len());
            }
        });
        if choice != self.filter {
            self.filter = choice;
            self.rebuild(Some(r));
        }
        theme::group_gap(ui);
        theme::section().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::section_label(ui, l.t("事故時間軸", "Incident timeline"));
                theme::mono(ui, &self.matching.len().to_string());
            });
            ui.spacing_mut().item_spacing.y = 0.;
            native::row(
                ui,
                HEIGHT,
                |ui| {
                    line(
                        ui,
                        WEIGHTS,
                        [
                            Cell::new(format!(
                                "{}  {}",
                                l.t("時間", "Time"),
                                crate::clock::zone(ui, l)
                            )),
                            Cell::new(l.t("分類", "Category")),
                            Cell::new(l.t("主要代碼", "Primary code")),
                            Cell::new(l.t("裝置 / 檔案", "Device / File")),
                        ],
                        HEIGHT,
                        Row::Header,
                    )
                },
                |ui| native::heading(ui, l),
            );
            if self.matching.is_empty() {
                theme::label(ui, l.t("沒有相符的事故記錄", "No matching incidents"));
                return;
            }
            ScrollArea::vertical()
                .id_salt(("timeline", format!("{:?}", self.filter)))
                .auto_shrink([false, true])
                .max_height(305.)
                .show_rows(ui, HEIGHT, self.matching.len(), |ui, range| {
                    for &idx in &self.matching[range] {
                        let selected = self.selected == Some(idx);
                        if incident_row(ui, l, &r.incidents[idx], selected).clicked() {
                            self.selected = (!selected).then_some(idx);
                        }
                    }
                });
        });
        if let Some(idx) = self.selected
            && let Some(event) = r.incidents.get(idx)
        {
            theme::group_gap(ui);
            ui.push_id(("evidence", idx), |ui| {
                theme::section().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let origin = primary(event);
                    ui.horizontal_wrapped(|ui| {
                        theme::section_label(ui, category(l, event.category));
                        codes::event_badge(
                            ui,
                            l,
                            &event.primary_code,
                            Some(&incident_context(event)),
                            origin.channel,
                            origin.record,
                        );
                        origin.show(ui, l);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button(l.t("收起", "Collapse")).clicked() {
                                self.selected = None;
                            }
                            if ui.button(l.t("複製全部", "Copy all")).clicked() {
                                ui.ctx().copy_text(format!("{event:#?}"));
                            }
                        });
                    });
                    theme::divider(ui);
                    tags(ui, l, &event.tags);
                    if let Some(name) = &event.bugcheck_name {
                        theme::mono(ui, name);
                    }
                    if let Some(path) = &event.device_or_file {
                        ui.horizontal_wrapped(|ui| {
                            theme::mono(ui, path);
                            if let Some(d) =
                                event.related_dumps.iter().find(|d| &d.file_name == path)
                                && origin.file.is_none()
                            {
                                jump::file(ui, l, &d.file_path);
                            }
                        });
                    }
                    evidence(ui, l, event);
                });
            });
        }
        warnings(ui, l, &r.summary.permission_warnings);
        warnings(ui, l, &r.collection_errors);
    }
}

fn evidence(ui: &mut Ui, l: Lang, event: &Incident) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 18.;
        for (kind, n) in [
            ("XML", event.related_events.len()),
            ("Minidump", event.related_dumps.len()),
            ("WER", event.related_wer.len()),
        ] {
            let color = if n == 0 { theme::TEXT_MUTED } else { MUTED };
            ui.label(
                RichText::new(format!("{kind}  {n}"))
                    .monospace()
                    .size(theme::DATA_SIZE)
                    .color(color),
            );
        }
    });
    // Render only the expanded payload. Large records stay within an
    // independently scrollable area instead of growing the entire screen.
    for (n, r) in event.related_events.iter().enumerate() {
        let mut label = egui::text::LayoutJob::default();
        let font = FontId::monospace(theme::DATA_SIZE);
        label.append(
            &crate::clock::get(ui).tagged(r.timestamp_utc, "%H:%M:%S%.3f"),
            0.,
            egui::TextFormat::simple(font.clone(), MUTED),
        );
        label.append(
            &format!("   ·   {}  {}", r.provider, r.event_id),
            0.,
            egui::TextFormat::simple(font, TEXT),
        );
        egui::CollapsingHeader::new(label)
            .id_salt(("record", n))
            .default_open(n == 0)
            .show(ui, |ui| {
                let key = format!("{} {}", r.provider, r.event_id);
                ui.horizontal_wrapped(|ui| {
                    if let Some(d) = diag_model::code_catalog::lookup(&key).first() {
                        codes::event_badge(
                            ui,
                            l,
                            d.code,
                            Some(&r.fields),
                            r.channel.as_deref(),
                            r.event_record_id,
                        );
                    }
                    jump::event(ui, l, r.channel.as_deref(), r.event_record_id);
                    if let (Some(channel), Some(record)) = (&r.channel, r.event_record_id) {
                        theme::label(ui, &format!("{channel}  ·  #{record}"));
                    }
                    if bugcheck_event(r)
                        && let Some(path) = r.fields.get("DumpFile")
                    {
                        jump::file(ui, l, path);
                    }
                });
                if let Some(xml) = &r.raw_xml {
                    payload(ui, l, xml);
                } else {
                    payload(ui, l, &format!("{:#?}", r.fields));
                }
            });
    }
    for (n, r) in event.related_dumps.iter().enumerate() {
        egui::CollapsingHeader::new(&r.file_name)
            .id_salt(("dump", n))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Some(code) = r.bugcheck_code {
                        let live = r
                            .file_path
                            .to_ascii_lowercase()
                            .contains("\\livekernelreports\\")
                            || r.file_name.to_ascii_lowercase().starts_with("watchdog");
                        let key = if live {
                            format!("LKE 0x{code:X}")
                        } else {
                            format!("0x{code:08X}")
                        };
                        let fields = r.parse_error.is_none().then(|| dump_fields(&r.params));
                        codes::code_badge(ui, l, &key, fields.as_ref());
                    }
                    jump::file(ui, l, &r.file_path);
                });
                let data = format!(
                    "{}\n{}    {} B\nBugCheck  {}  {}\n{}{}",
                    r.file_path,
                    r.timestamp_utc,
                    r.file_size_bytes,
                    r.bugcheck_code
                        .map_or_else(|| NA.into(), |c| format!("0x{c:08X}")),
                    r.bugcheck_name.as_deref().unwrap_or(NA),
                    r.params
                        .iter()
                        .enumerate()
                        .map(|(i, p)| format!("P{}  0x{p:016X}\n", i + 1))
                        .collect::<String>(),
                    r.parse_error.as_deref().unwrap_or("")
                );
                payload(ui, l, &data);
            });
    }
    for (n, r) in event.related_wer.iter().enumerate() {
        let path = r.file_path.as_deref().unwrap_or(&r.archive_name);
        egui::CollapsingHeader::new(format!(
            "WER   {}   {}",
            r.event_type,
            r.code.as_deref().unwrap_or(NA)
        ))
        .id_salt(("wer", n))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if let Some(code) = &r.code {
                    let key = if r.event_type.eq_ignore_ascii_case("LiveKernelEvent") {
                        format!("LKE {code}")
                    } else {
                        code.clone()
                    };
                    codes::event_badge(
                        ui,
                        l,
                        &key,
                        Some(&r.params),
                        r.channel.as_deref(),
                        r.event_record_id,
                    );
                }
                jump::event(ui, l, r.channel.as_deref(), r.event_record_id);
                if let Some(file) = &r.file_path {
                    jump::file(ui, l, file);
                }
            });
            let data = format!(
                "{}\n{}\n{}   {}\n{:#?}",
                path,
                r.timestamp_utc,
                r.event_type,
                r.code.as_deref().unwrap_or(NA),
                r.params
            );
            payload(ui, l, &data);
        });
    }
}

fn payload(ui: &mut Ui, l: Lang, text: &str) {
    copy(ui, l, text);
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ScrollArea::vertical().max_height(242.).show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(text)
                        .monospace()
                        .size(theme::DATA_SIZE)
                        .color(MUTED),
                )
                .wrap()
                .selectable(true),
            );
        });
    });
}
