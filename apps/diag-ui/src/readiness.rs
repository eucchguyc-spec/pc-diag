//! Presentation only. Report status and native observations are supplied by diag-platform.
use crate::{
    codes::code_badge,
    state::Lang,
    theme::{self, AMBER, BLUE, GREEN, MUTED, RED, TEXT},
};
use diag_model::{OverallReadiness, ReadinessCheckItem, ReadinessStatus, ValorantReadinessReport};
use eframe::egui::{self, Align, Color32, Layout, RichText, Ui};

fn verdict(r: &ValorantReadinessReport, l: Lang) -> (String, Color32) {
    match r.overall {
        OverallReadiness::Ready => ("READY".into(), GREEN),
        OverallReadiness::ReadyWithWarnings => (format!("WARN  ·  {}", r.warning_count), AMBER),
        OverallReadiness::NotReady => (
            format!(
                "NOT READY  ·  {} {}",
                r.blocker_count,
                l.t(
                    "項阻擋",
                    if r.blocker_count == 1 {
                        "blocker"
                    } else {
                        "blockers"
                    }
                )
            ),
            RED,
        ),
    }
}
fn status(s: ReadinessStatus) -> (&'static str, Color32) {
    match s {
        ReadinessStatus::Pass => ("PASS", MUTED),
        ReadinessStatus::Info => ("INFO", MUTED),
        ReadinessStatus::Warn => ("WARN", AMBER),
        ReadinessStatus::Fail => ("FAIL", RED),
    }
}

struct Columns {
    name: f32,
    observed: f32,
    stack_code: bool,
}

fn columns(ui: &Ui, r: &ValorantReadinessReport) -> Columns {
    // Reserve one shared column using the actual font and padding of theme::badge.
    let badge_width = r
        .checks
        .iter()
        .filter_map(|c| c.related_code.as_ref())
        .map(|code| {
            ui.painter()
                .layout_no_wrap(
                    code.clone(),
                    egui::FontId::proportional(theme::SECTION_SIZE),
                    BLUE,
                )
                .size()
                .x
                .ceil()
                + 2. * ui.spacing().button_padding.x
                + 4.
        })
        .fold(96., f32::max);
    let width = ui.available_width();
    let name = (width * 0.26).clamp(190., 244.);
    let gap = ui.spacing().item_spacing.x;
    let remaining = width - name - 73. - 2. * gap;
    // Move the badge below the row before abbreviating an HVCI measurement.
    let inline = remaining - badge_width - gap;
    let stack_code = r
        .checks
        .iter()
        .find(|c| c.id == "hvci" && c.related_code.is_some())
        .is_some_and(|c| {
            ui.painter()
                .layout_no_wrap(
                    c.observed_value.clone(),
                    egui::FontId::monospace(theme::DATA_SIZE),
                    TEXT,
                )
                .size()
                .x
                .ceil()
                + 2.
                > inline
        });
    Columns {
        name,
        observed: if stack_code { remaining } else { inline },
        stack_code,
    }
}

fn item(
    ui: &mut Ui,
    l: Lang,
    c: &ReadinessCheckItem,
    columns: &Columns,
    report: &ValorantReadinessReport,
) {
    let (word, color) = status(c.status);
    let g = report.guide_for(c, l == Lang::En);
    let abnormal = matches!(c.status, ReadinessStatus::Warn | ReadinessStatus::Fail);
    let label = g.map(|r| r.label).unwrap_or(&c.label);
    let Columns {
        name,
        observed,
        stack_code,
    } = *columns;
    ui.horizontal(|ui| {
        let response = ui
            .allocate_ui_with_layout(
                egui::vec2(name, 25.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(name);
                    ui.add(egui::Label::new(RichText::new(label).color(TEXT)).truncate())
                },
            )
            .inner;
        if let Some(guide) = g {
            response.on_hover_ui(|ui| {
                ui.set_max_width(360.);
                ui.label(guide.spec);
                if abnormal {
                    theme::label(ui, &guide.causes.join(" · "));
                }
            });
        }
        ui.allocate_ui_with_layout(
            egui::vec2(observed, 25.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(observed);
                ui.add(egui::Label::new(RichText::new(&c.observed_value).monospace()).truncate())
            },
        )
        .inner
        .on_hover_text(&c.observed_value);
        ui.allocate_ui_with_layout(
            egui::vec2(73., 25.),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.set_width(73.);
                ui.label(RichText::new(format!("[{word}]")).monospace().color(color));
            },
        );
        if !stack_code && let Some(code) = &c.related_code {
            code_badge(ui, l, code, None);
        }
    });
    if stack_code && let Some(code) = &c.related_code {
        code_badge(ui, l, code, None);
    }
    if abnormal {
        let location = if l == Lang::En
            && let Some(guide) = g
        {
            guide.check_locations.join("  /  ")
        } else {
            c.check_location.clone().unwrap_or_default()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(l.t("檢查位置", "Check"))
                    .color(MUTED)
                    .size(12.5),
            );
            ui.label(RichText::new(location).monospace().size(12.5).color(MUTED));
            if c.id == "vanguard" {
                crate::jump::services(ui, l);
            }
        });
        if let Some(guide) = g {
            ui.collapsing(l.t("觸發條件與成因", "Spec and causes"), |ui| {
                ui.label(guide.spec);
                theme::label(ui, &guide.causes.join(" · "));
            });
        }
    }
}

fn evidence(ui: &mut Ui, l: Lang, h: &diag_model::HvciReport) {
    let name = (ui.available_width() * 0.30).clamp(166., 224.);
    for (key, value) in h.rows(l == Lang::En) {
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(name, 16.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(name);
                ui.add(egui::Label::new(RichText::new(key).color(MUTED).size(13.)).wrap());
            });
            ui.add(
                egui::Label::new(RichText::new(value).monospace().size(13.).color(TEXT))
                    .wrap()
                    .selectable(true),
            );
        });
    }
}

pub fn card(ui: &mut Ui, l: Lang, r: &ValorantReadinessReport, overview: bool) {
    let (caption, color) = verdict(r, l);
    let id = ui.make_persistent_id(("readiness.expanded", overview));
    let mut expanded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(!overview);
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            theme::section_label(ui, "VALORANT / VANGUARD READINESS");
            if theme::badge(ui, &caption, color).clicked() {
                expanded = !expanded;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .link(if expanded {
                        l.t("收起", "Collapse")
                    } else {
                        l.t("全部檢查", "All checks")
                    })
                    .clicked()
                {
                    expanded = !expanded;
                }
                if overview && !expanded {
                    let passed = r
                        .checks
                        .iter()
                        .filter(|c| c.status == ReadinessStatus::Pass)
                        .count();
                    theme::mono(ui, &format!("{passed} PASS   ·   {} WARN", r.warning_count));
                }
            });
        });
        ui.spacing_mut().item_spacing.y = 4.;
        let columns = columns(ui, r);
        for c in &r.checks {
            if expanded || matches!(c.status, ReadinessStatus::Warn | ReadinessStatus::Fail) {
                ui.separator();
                ui.push_id(&c.id, |ui| {
                    item(ui, l, c, &columns, r);
                    if c.id == "hvci"
                        && let Some(h) = &r.hvci
                    {
                        let panel =
                            egui::CollapsingHeader::new(l.t("HVCI 診斷證據", "HVCI evidence"));
                        #[cfg(debug_assertions)]
                        let panel = panel.default_open(ui.data(|d| {
                            d.get_temp::<bool>(egui::Id::new("show.hvci"))
                                .unwrap_or(false)
                        }));
                        panel.show(ui, |ui| evidence(ui, l, h));
                    }
                });
            }
        }
        if expanded {
            let v = &r.vanguard_services;
            ui.horizontal_wrapped(|ui| {
                theme::mono(
                    ui,
                    &format!(
                        "vgk   {} / {}     ·     vgc   {} / {}",
                        v.vgk_status, v.vgk_start_type, v.vgc_status, v.vgc_start_type
                    ),
                );
            });
        }
    });
    ui.data_mut(|d| d.insert_temp(id, expanded));
}
#[test]
fn readiness_card_fits_bilingual_warning_and_unavailable_rows() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let r = ValorantReadinessReport {
        overall: OverallReadiness::NotReady,
        blocker_count: 1,
        checks: vec![ReadinessCheckItem {
            id: "tpm".into(),
            status: ReadinessStatus::Fail,
            related_code: Some("VAN9001".into()),
            observed_value: "Unavailable".repeat(40),
            check_location: Some("UEFI > Security > TPM 2.0".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    for lang in [Lang::Zh, Lang::En] {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(756., 560.),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let available = ui.available_width();
                let rect = ui.scope(|ui| card(ui, lang, &r, false)).response.rect;
                assert!(
                    rect.width() <= available + 1.,
                    "{lang:?} {available} {rect:?}"
                );
            });
        });
    }
}

#[test]
fn hvci_badge_and_measurement_are_visible_in_narrow_and_full_cards() {
    const CODE: &str = "VAN: RESTRICTION: 5";
    const OBS: &str = "HVCI Off · VBS Running · CI 0xE001";
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let r = ValorantReadinessReport {
        warning_count: 1,
        checks: vec![
            ReadinessCheckItem {
                id: "tpm".into(),
                status: ReadinessStatus::Pass,
                observed_value: "Context OK".into(),
                ..Default::default()
            },
            ReadinessCheckItem {
                id: "hvci".into(),
                status: ReadinessStatus::Warn,
                related_code: Some(CODE.into()),
                observed_value: OBS.into(),
                check_location: Some("Windows Security > Core isolation".into()),
                ..Default::default()
            },
        ],
        hvci: Some(Default::default()),
        ..Default::default()
    };
    for width in [712., 832., 1120.] {
        for lang in [Lang::Zh, Lang::En] {
            for overview in [false, true] {
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 600.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let available = ui.available_width();
                            let rect = ui.scope(|ui| card(ui, lang, &r, overview)).response.rect;
                            assert!(
                                rect.width() <= available + 1.,
                                "{lang:?} {available} {rect:?}"
                            );
                        });
                    },
                );
                let text_x = |value: &str| {
                    output
                        .shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            egui::Shape::Text(t) if t.galley.text() == value => {
                                assert!(!t.galley.elided, "Truncated {value} at {width}");
                                Some(t.pos.x)
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("Missing {value} at {width}"))
                };
                text_x(CODE);
                text_x(OBS);
                text_x(lang.t("HVCI 診斷證據", "HVCI evidence"));
                if !overview {
                    assert!((text_x("[PASS]") - text_x("[WARN]")).abs() < 1.);
                }
            }
        }
    }
}

#[test]
fn passing_hvci_row_keeps_its_evidence_and_wraps_long_file_names() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let driver = format!("{}.sys", "driver".repeat(40));
    let r = ValorantReadinessReport {
        overall: OverallReadiness::Ready,
        checks: vec![ReadinessCheckItem {
            id: "hvci".into(),
            status: ReadinessStatus::Pass,
            observed_value: "Running".into(),
            ..Default::default()
        }],
        hvci: Some(diag_model::HvciReport {
            state: diag_model::HvciState::Running,
            vbs_status: "Running".into(),
            history: diag_model::HvciHistory {
                readable: true,
                events_3087: 1,
                driver_files: vec![driver.clone()],
                ..Default::default()
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    let render = |events, time| {
        ctx.run(
            egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(712., 1400.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let available = ui.available_width();
                    let rect = ui.scope(|ui| card(ui, Lang::En, &r, false)).response.rect;
                    assert!(rect.width() <= available + 1., "{available} {rect:?}");
                });
            },
        )
    };
    let initial = render(vec![], 0.);
    let pos = initial
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "HVCI evidence" => {
                Some(t.pos + egui::vec2(5., 5.))
            }
            _ => None,
        })
        .unwrap();
    for (time, pressed) in [(0.1, true), (0.2, false)] {
        let _ = render(
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            time,
        );
    }
    let expanded = render(vec![], 1.);
    assert!(expanded.shapes.iter().any(
        |s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==driver && !t.galley.elided)
    ));
}
