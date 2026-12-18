//! Shared, offline reference panel. Capture source fields only on a click.
use crate::{
    jump,
    state::Lang,
    theme::{self, AMBER, BLUE, MUTED, TEXT},
};
use diag_model::code_catalog::{self, CodeCategory, CodeDefinition};
use eframe::egui::{self, Context, Response, RichText, Ui};
use std::collections::BTreeMap;

pub type Fields = BTreeMap<String, String>;
#[derive(Default, Clone)]
struct Request {
    query: String,
    fields: Fields,
    record: Option<(String, u64)>,
}
fn ticket() -> egui::Id {
    egui::Id::new("lookup.request")
}
pub fn open(ctx: &Context, code: &str, fields: Option<&Fields>) {
    open_at(ctx, code, fields, None);
}

fn open_at(ctx: &Context, code: &str, fields: Option<&Fields>, record: Option<(&str, u64)>) {
    ctx.data_mut(|d| {
        d.insert_temp(
            ticket(),
            Request {
                query: code.into(),
                fields: fields.cloned().unwrap_or_default(),
                record: record.map(|(name, id)| (name.into(), id)),
            },
        )
    });
    ctx.request_repaint();
}

pub fn code_badge(ui: &mut Ui, l: Lang, code: &str, fields: Option<&Fields>) -> Response {
    event_badge(ui, l, code, fields, None, None)
}

pub fn event_badge(
    ui: &mut Ui,
    l: Lang,
    code: &str,
    fields: Option<&Fields>,
    channel: Option<&str>,
    record_id: Option<u64>,
) -> Response {
    let r = theme::badge(ui, code, BLUE);
    event_explain(r, l, code, fields, channel, record_id)
}

pub fn explain(r: Response, l: Lang, code: &str, fields: Option<&Fields>) -> Response {
    event_explain(r, l, code, fields, None, None)
}

pub fn event_explain(
    r: Response,
    l: Lang,
    code: &str,
    fields: Option<&Fields>,
    channel: Option<&str>,
    record_id: Option<u64>,
) -> Response {
    if r.clicked() {
        open_at(&r.ctx, code, fields, channel.zip(record_id));
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.set_max_width(330.);
            let index = crate::rules::index(ui);
            let empty = Fields::new();
            let q = diag_core::rule_query(code, channel, fields.unwrap_or(&empty));
            if let Some(rule) = index.find(&q).filter(|r| use_rule(r, l)) {
                ui.label(RichText::new(&rule.title).monospace().color(BLUE));
                ui.label(&rule.spec);
            } else if let Some(d) = code_catalog::lookup_localized(code, l == Lang::En).first() {
                ui.label(
                    RichText::new(format!("{}   ·   {}", d.code, d.symbol))
                        .monospace()
                        .color(BLUE),
                );
                ui.label(d.spec);
            } else {
                theme::mono(ui, code);
                theme::label(ui, l.t("離線代碼查詢", "Offline code lookup"));
            }
        })
}

fn section(ui: &mut Ui, heading: &str, text: &str) {
    ui.label(RichText::new(heading).color(MUTED).size(12.));
    ui.label(RichText::new(text).color(TEXT));
}

fn definition(ui: &mut Ui, l: Lang, d: &CodeDefinition) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(d.code).monospace().color(BLUE).strong());
        ui.label(RichText::new(d.symbol).monospace().strong());
    });
    theme::label(ui, d.subsystem);
    section(ui, l.t("觸發條件", "Spec"), d.spec);
    if let Some(v) = d.param_spec {
        section(ui, l.t("參數", "Parameters"), v);
    }
    for (heading, values) in [
        (l.t("常見成因", "Causes"), d.causes),
        (l.t("檢查位置", "Check"), d.check_locations),
    ] {
        if !values.is_empty() {
            ui.label(RichText::new(heading).color(MUTED).size(12.));
            for v in values {
                ui.label(format!("•  {v}"));
            }
        }
    }
}

// Retain the bilingual definitions for unchanged curated entries when
// displaying English. Rules never supply links or native jump targets.
pub fn use_rule(rule: &diag_model::KnownErrorRule, l: Lang) -> bool {
    l == Lang::Zh || diag_model::builtin_known_errors_index().by_id(&rule.id) != Some(rule)
}

pub fn inline(ui: &mut Ui, l: Lang, code: &str, fields: &Fields, channel: Option<&str>) {
    let en = l == Lang::En;
    let base = code_catalog::lookup_localized(code, en);
    let decoded = code_catalog::decode_dynamic(code, fields, en);
    let index = crate::rules::index(ui);
    let rule = index
        .find(&diag_core::rule_query(code, channel, fields))
        .filter(|r| base.is_empty() || use_rule(r, l));
    if base.is_empty() && decoded.is_empty() && rule.is_none() {
        theme::label(ui, l.t("字典無此代碼", "No matching entry"));
        return;
    }
    if !decoded.is_empty() {
        ui.label(
            RichText::new(l.t("現場參數解碼", "Decoded parameters"))
                .color(AMBER)
                .strong(),
        );
        for (i, d) in decoded.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            definition(ui, l, d);
        }
        ui.separator();
    }
    if let Some(r) = rule {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(code).monospace().color(BLUE).strong());
            ui.label(RichText::new(&r.title).monospace().strong());
            if r.needs_review {
                theme::label(ui, l.t("上游代碼 · 待覆核", "Upstream · pending review"));
            }
        });
        if let [d] = base.as_slice() {
            theme::label(ui, d.subsystem);
            if let Some(params) = d.param_spec {
                section(ui, l.t("參數", "Parameters"), params);
            }
        }
        section(ui, l.t("觸發條件", "Spec"), &r.spec);
        if !r.causes.is_empty() {
            section(
                ui,
                l.t("常見成因", "Causes"),
                &r.causes
                    .iter()
                    .map(|s| format!("•  {s}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        if !r.check.is_empty() {
            section(ui, l.t("檢查位置", "Check"), &r.check);
        }
        if let [d] = base.as_slice()
            && d.category == CodeCategory::DeviceProblem
        {
            ui.collapsing(
                l.t("裝置管理員參考", "Device Manager reference"),
                |ui| definition(ui, l, d),
            );
        }
        return;
    }
    for (i, d) in base.iter().enumerate() {
        if i > 0 {
            ui.separator();
        }
        definition(ui, l, d);
    }
}

// Global lookup can offer only a channel. Use canonical dictionary codes,
// never search text or data copied from event payloads, for this mapping.
fn log_channel(matches: &[CodeDefinition]) -> Option<&'static str> {
    let map = |d: &CodeDefinition| {
        (d.category == CodeCategory::EventLog).then_some(match d.code {
            "AppError 1000" | "AppHang 1002" => "Application",
            "Servicing 2" | "Servicing 4" => "Setup",
            "Kernel-PnP 400" | "Kernel-PnP 410" | "Kernel-PnP 411" | "Kernel-PnP 420" => {
                "Microsoft-Windows-Kernel-PnP/Configuration"
            }
            _ => "System",
        })
    };
    let (first, rest) = matches.split_first()?;
    let channel = map(first)?;
    rest.iter()
        .all(|d| map(d) == Some(channel))
        .then_some(channel)
}

#[derive(Default)]
pub struct Lookup {
    visible: bool,
    query: String,
    fields: Fields,
    record: Option<(String, u64)>,
    focus: bool,
    list: Vec<CodeDefinition>,
    language: Option<Lang>,
}
impl Lookup {
    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn show(&mut self, ctx: &Context, l: Lang) {
        if crate::shell::pressed(ctx, egui::Modifiers::CTRL, egui::Key::K) {
            open(ctx, "", None);
        }
        if let Some(req) = ctx.data_mut(|d| d.remove_temp::<Request>(ticket())) {
            self.visible = true;
            self.focus = req.query.is_empty();
            self.query = req.query;
            self.fields = req.fields;
            self.record = req.record;
        }
        if !self.visible {
            return;
        }
        let mut close = false;
        let id = egui::Id::new("code.lookup");
        let modal = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).fade_in(false))
            .backdrop_color(egui::Color32::from_black_alpha(168))
            .frame(theme::card().inner_margin(22.))
            .show(ctx, |ui| {
                let height = (ctx.content_rect().height() - 200.).clamp(210., 485.);
                ui.set_width((ctx.content_rect().width() - 100.).clamp(320., 648.));
                ui.set_height(height + 72.);
                let en = l == Lang::En;
                let mut matches = code_catalog::lookup_localized(self.query.trim(), en);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(l.t("代碼快查", "Code Lookup"))
                            .strong()
                            .size(20.),
                    );
                    if ui.available_width() > 485. {
                        theme::label(ui, l.t("離線字典", "Offline reference"));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Esc").clicked() {
                            close = true;
                        }
                        if let Some((channel, id)) = &self.record {
                            close |= jump::lookup_record(ui, l, channel, *id);
                        } else if let Some(channel) = log_channel(&matches) {
                            close |= jump::lookup_channel(ui, l, channel);
                        }
                    });
                });
                let search = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .char_limit(96)
                        .hint_text("0x116   /   LKE 141   /   KP41   /   VAN9003   /   CM_PROB 43"),
                );
                if self.focus {
                    search.request_focus();
                    self.focus = false;
                }
                if search.changed() {
                    self.fields.clear();
                    self.record = None;
                    matches = code_catalog::lookup_localized(self.query.trim(), en);
                }

                ui.add_space(2.);
                let scroll = egui::ScrollArea::vertical()
                    .id_salt(("codes", &self.query))
                    .max_height(height)
                    .auto_shrink([false, false]);
                let query = self.query.trim();
                if self.language != Some(l) {
                    self.language = Some(l);
                    self.list = code_catalog::definitions(en).collect();
                }
                // While typing a partial code, offer only explicit prefixes.
                // Incident links keep their exact identity, even if unknown.
                let index = crate::rules::index(ui);
                let channel = self.record.as_ref().map(|(name, _)| name.as_str());
                let exact = !query.is_empty()
                    && index
                        .find(&diag_core::rule_query(query, channel, &self.fields))
                        .is_some();
                let suggestions = if !exact
                    && matches.is_empty()
                    && !query.is_empty()
                    && self.fields.is_empty()
                    && self.record.is_none()
                {
                    let prefix = query.to_ascii_lowercase();
                    self.list
                        .iter()
                        .filter(|d| {
                            d.code.to_ascii_lowercase().starts_with(&prefix)
                                || d.symbol.to_ascii_lowercase().starts_with(&prefix)
                        })
                        .copied()
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                // Upstream symbols are searchable without adding 'static strings to the
                // legacy catalog. Always keep the domain on the selected debugger code.
                let added: Vec<_> = if !exact
                    && self.fields.is_empty()
                    && self.record.is_none()
                    && matches.is_empty()
                {
                    index
                        .entries()
                        .iter()
                        .filter_map(|r| {
                            if r.source != "upstream-auto" {
                                return None;
                            }
                            let c = &r.match_criteria;
                            let (kind, hex) = if let Some(stop) = &c.bugcheck_code {
                                ("BugCheck", stop)
                            } else {
                                ("LKE", c.live_dump_code.as_ref()?)
                            };
                            if ![r.title.as_str(), hex.as_str(), kind].iter().any(|s| {
                                s.get(..query.len())
                                    .is_some_and(|part| part.eq_ignore_ascii_case(query))
                            }) {
                                return None;
                            }
                            Some((kind, hex, r))
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                if query.is_empty()
                    || (matches.len() > 1 && !exact)
                    || !suggestions.is_empty()
                    || !added.is_empty()
                {
                    let rows = if query.is_empty() {
                        &self.list
                    } else if !suggestions.is_empty() {
                        &suggestions
                    } else {
                        &matches
                    };
                    scroll.show_rows(ui, 26., rows.len() + added.len(), |ui, range| {
                        for pos in range {
                            let label;
                            let (code, symbol, spec) = if let Some(d) = rows.get(pos) {
                                (d.code, d.symbol, d.spec)
                            } else {
                                let (kind, hex, r) = added[pos - rows.len()];
                                label = format!("{kind} {hex}");
                                (label.as_str(), r.title.as_str(), r.spec.as_str())
                            };
                            ui.horizontal(|ui| {
                                if ui
                                    .add_sized(
                                        [195., 26.],
                                        egui::Button::new(
                                            RichText::new(code).monospace().color(BLUE),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(spec)
                                    .clicked()
                                {
                                    self.query = code.into();
                                    self.fields.clear();
                                    self.record = None;
                                }
                                ui.add(
                                    egui::Label::new(RichText::new(symbol).monospace()).truncate(),
                                )
                                .on_hover_text(spec);
                            });
                        }
                    });
                } else {
                    scroll.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.;
                        inline(ui, l, query, &self.fields, channel);
                    });
                }
            });
        if close || modal.should_close() {
            self.visible = false;
        }
    }
}

#[test]
fn shortcut_and_badge_open_without_reusing_measurements() {
    let mut panel = Lookup::default();
    let ctx = Context::default();
    let mut input = egui::RawInput::default();
    input.events.push(egui::Event::Key {
        key: egui::Key::K,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    });
    let _ = ctx.run(input, |ctx| panel.show(ctx, Lang::Zh));
    assert!(panel.visible);
    open_at(
        &ctx,
        "KP41",
        Some(&Fields::from([("BugcheckCode".into(), "0".into())])),
        Some(("System", 512)),
    );
    let _ = ctx.run(Default::default(), |ctx| panel.show(ctx, Lang::En));
    assert_eq!(panel.fields.len(), 1);
    assert_eq!(panel.record, Some(("System".into(), 512)));
    open(&ctx, "VAN9003", None);
    let _ = ctx.run(Default::default(), |ctx| panel.show(ctx, Lang::En));
    assert!(panel.fields.is_empty() && panel.record.is_none() && panel.query == "VAN9003");
}

#[test]
fn editing_a_live_code_detaches_the_original_evidence_and_escape_closes() {
    let mut panel = Lookup::default();
    let ctx = Context::default();
    open_at(
        &ctx,
        "",
        Some(&Fields::from([("BugcheckCode".into(), "292".into())])),
        Some(("System", 25)),
    );
    for _ in 0..3 {
        let _ = ctx.run(Default::default(), |ctx| panel.show(ctx, Lang::Zh));
    }
    let input = egui::RawInput {
        events: vec![egui::Event::Text("0x141".into())],
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| panel.show(ctx, Lang::Zh));
    assert!(panel.visible && panel.fields.is_empty() && panel.record.is_none());
    assert_eq!(panel.query, "0x141");
    let esc = egui::RawInput {
        events: vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
        ..Default::default()
    };
    let _ = ctx.run(esc, |ctx| panel.show(ctx, Lang::Zh));
    assert!(!panel.visible);
}

#[test]
fn offline_lookup_uses_the_event_provider_and_id_without_guessing_for_other_codes() {
    for (code, channel) in [
        ("KP41", "System"),
        ("stornvme 129", "System"),
        ("Application Hang 1002", "Application"),
        ("Servicing 4", "Setup"),
        ("Kernel-PnP 219", "System"),
        ("UMDF 10118", "System"),
        (
            "Kernel-PnP 411",
            "Microsoft-Windows-Kernel-PnP/Configuration",
        ),
    ] {
        for en in [true, false] {
            assert_eq!(
                log_channel(&code_catalog::lookup_localized(code, en)),
                Some(channel),
                "{code}"
            );
        }
    }
    for code in ["VAN9003", "CM_PROB 43", "LKE 141", "0x00000124", "missing"] {
        assert_eq!(log_channel(&code_catalog::lookup(code)), None, "{code}");
    }
}
