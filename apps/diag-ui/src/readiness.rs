//! Service and process observations belong to the snapshot. Only this app's
//! sensor session comes directly from the live panel.
use crate::{
    codes::code_badge,
    sensors::Panel,
    state::Lang,
    theme::{self, AMBER, MUTED, RED, TEXT},
};
use diag_model::{
    OverallReadiness, ReadinessCheckItem, ReadinessStatus, ValorantReadinessReport,
    VanguardCondition,
};
use eframe::egui::{self, Align, Color32, Layout, RichText, Ui};

fn verdict(r: &ValorantReadinessReport, l: Lang) -> (String, Color32) {
    let (result, color) = match r.overall {
        OverallReadiness::Ready => (l.t("通過", "Pass").to_owned(), MUTED),
        OverallReadiness::ReadyWithWarnings => (
            format!("{} {}", l.t("警告", "Warn"), r.warning_count),
            AMBER,
        ),
        OverallReadiness::NotReady => (format!("{} {}", l.t("阻擋", "Fail"), r.blocker_count), RED),
    };
    (
        format!("{} · {result}", l.t("平台預檢", "Platform precheck")),
        color,
    )
}
fn status(s: ReadinessStatus) -> (&'static str, Color32) {
    match s {
        ReadinessStatus::Pass => ("PASS", MUTED),
        ReadinessStatus::Info => ("INFO", MUTED),
        ReadinessStatus::Warn => ("WARN", AMBER),
        ReadinessStatus::Fail => ("FAIL", RED),
    }
}

fn item(ui: &mut Ui, l: Lang, c: &ReadinessCheckItem, report: &ValorantReadinessReport) {
    let (word, color) = status(c.status);
    let g = report.guide_for(c, l == Lang::En);
    let abnormal = matches!(c.status, ReadinessStatus::Warn | ReadinessStatus::Fail);
    let label = g.map(|r| r.label).unwrap_or(&c.label);
    // Keep the measured result separate from the optional reference link.
    let width = ui.available_width();
    let name = (width * 0.26).clamp(190., 244.);
    let observed = width - name - 73. - 2. * ui.spacing().item_spacing.x;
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
    });
    if let Some(code) = &c.related_code {
        ui.horizontal_wrapped(|ui| {
            theme::label(ui, l.t("參考碼", "Reference code"));
            code_badge(ui, l, code, None);
            theme::label(
                ui,
                l.t(
                    "實際錯誤以 Riot 提示為準",
                    "Check the actual error in Riot Client or Vanguard.",
                ),
            );
        });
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

fn evidence(ui: &mut Ui, rows: Vec<(&str, String)>) {
    let name = (ui.available_width() * 0.30).clamp(210., 244.);
    for (key, value) in rows {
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

fn launch(ui: &mut Ui, l: Lang, r: &ValorantReadinessReport, sensors: &Panel, expanded: bool) {
    let snapshot_services = r
        .runtime
        .as_ref()
        .map_or(&r.vanguard_services, |sample| &sample.vanguard);
    let color = match snapshot_services.condition() {
        VanguardCondition::Disabled => RED,
        VanguardCondition::Incomplete | VanguardCondition::Unknown => AMBER,
        _ => TEXT,
    };
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, l.t("啟動證據", "Launch evidence"));
        ui.add(
            egui::Label::new(RichText::new(r.launch_summary(l == Lang::En)).color(color)).wrap(),
        );
        if let Some(runtime) = &r.runtime {
            let time = crate::clock::get(ui).tagged(runtime.observed_at_utc, "%Y-%m-%d %H:%M:%S");
            theme::label(ui, &format!("{} {time}", l.t("快照", "Snapshot")));
        }
    });
    ui.horizontal_wrapped(|ui| {
        theme::label(ui, "pc-diag · PawnIO");
        let session = match sensors.pending {
            Some(true) => l.t("連接中", "Connecting"),
            Some(false) => l.t("斷開中", "Disconnecting"),
            None if sensors.status.is_active() => l.t("目前已連接", "Connected now"),
            None => l.t("目前未連接", "Disconnected now"),
        };
        theme::mono(ui, session).on_hover_text(l.t(
            "關閉本程式的感測器後，系統版驅動仍可運行。",
            "The system driver may stay loaded after pc-diag disconnects.",
        ));
        if let Some(runtime) = &r.runtime {
            if !expanded {
                ui.add_space(9.);
                theme::label(ui, l.t("驅動快照", "Driver snapshot"));
                theme::mono(
                    ui,
                    &format!(
                        "PawnIO {}  ·  pc_diag_pawnio {}",
                        runtime.pawnio_service, runtime.managed_pawnio_service
                    ),
                );
            }
        } else {
            theme::label(
                ui,
                l.t(
                    "此快照沒有驅動及遊戲程序紀錄",
                    "No driver or game process data in this snapshot.",
                ),
            );
        }
    });
}

pub fn card(ui: &mut Ui, l: Lang, r: &ValorantReadinessReport, overview: bool, sensors: &Panel) {
    let (caption, color) = verdict(r, l);
    let id = ui.make_persistent_id(("readiness.expanded", overview));
    let mut expanded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(!overview);
    theme::section().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            theme::section_label(ui, "VALORANT / VANGUARD");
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
        launch(ui, l, r, sensors, expanded);
        for c in &r.checks {
            if expanded || matches!(c.status, ReadinessStatus::Warn | ReadinessStatus::Fail) {
                ui.separator();
                ui.push_id(&c.id, |ui| {
                    item(ui, l, c, r);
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
                        panel.show(ui, |ui| evidence(ui, h.rows(l == Lang::En)));
                    }
                });
            }
        }
        if expanded {
            ui.separator();
            theme::section_label(ui, l.t("啟動快照", "Launch snapshot"));
            let v = r
                .runtime
                .as_ref()
                .map_or(&r.vanguard_services, |sample| &sample.vanguard);
            ui.horizontal_wrapped(|ui| {
                theme::mono(
                    ui,
                    &format!(
                        "vgk   {} / {}     ·     vgc   {} / {}",
                        v.vgk_status, v.vgk_start_type, v.vgc_status, v.vgc_start_type
                    ),
                );
            });
            if let Some(runtime) = &r.runtime {
                evidence(ui, runtime.rows(l == Lang::En));
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(id, expanded));
}
#[test]
fn narrow_cards_separate_platform_snapshot_from_live_session_and_reference_codes() {
    use diag_model::{PawnioStatus, ValorantRuntimeEvidence, VanguardServiceState};
    let absent = VanguardServiceState {
        vgk_status: "Not Installed".into(),
        vgc_status: "Not Installed".into(),
        ..Default::default()
    };
    let report = ValorantReadinessReport {
        overall: OverallReadiness::ReadyWithWarnings,
        warning_count: 1,
        vanguard_services: absent.clone(),
        runtime: Some(ValorantRuntimeEvidence {
            vanguard: absent,
            pawnio_service: "Running".into(),
            managed_pawnio_service: "Not Installed".into(),
            valorant_game_running: Some(false),
            riot_client_running: Some(false),
            observed_at_utc: "2026-12-19T09:06:29Z".parse().unwrap(),
            ..Default::default()
        }),
        checks: vec![
            ReadinessCheckItem {
                id: "vanguard".into(),
                status: ReadinessStatus::Info,
                observed_value: "Not Installed".into(),
                ..Default::default()
            },
            ReadinessCheckItem {
                id: "hvci".into(),
                status: ReadinessStatus::Warn,
                observed_value: "Off (setting) · VBS Running".into(),
                related_code: Some("VAN: RESTRICTION: 5".into()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut sensors = crate::sensors::Panel::default();
    let ctx = egui::Context::default();
    theme::install(&ctx);
    for l in [Lang::Zh, Lang::En] {
        for active in [false, true] {
            sensors.transition(
                if active {
                    PawnioStatus::ActiveAttached
                } else {
                    PawnioStatus::Disabled
                },
                &mut None,
            );
            for overview in [true, false] {
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(960., 560.),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::SidePanel::left("rail")
                            .exact_width(208.)
                            .show(ctx, |_| {});
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let available = ui.available_width();
                            let rect = ui
                                .scope(|ui| card(ui, l, &report, overview, &sensors))
                                .response
                                .rect;
                            assert!(rect.width() <= available + 1., "{l:?} {available} {rect:?}");
                        });
                    },
                );
                let shown = |expected: &str| {
                    out.shapes.iter().any(|s| {
                        matches!(&s.shape,egui::Shape::Text(t)
                            if t.galley.text().contains(expected)
                            && !t.galley.elided
                            && s.clip_rect.contains(t.pos + t.galley.size()*0.5))
                    })
                };
                assert!(shown(l.t("平台預檢", "Platform precheck")));
                assert!(shown(l.t("Vanguard 未安裝", "Vanguard not installed")));
                assert!(shown(l.t("啟動證據", "Launch evidence")));
                assert!(shown("2026-12-19 09:06:29 UTC"));
                if overview {
                    assert!(shown("PawnIO Running"));
                    assert!(shown("pc_diag_pawnio Not Installed"));
                } else {
                    assert!(shown("VALORANT-Win64-Shipping.exe"));
                }
                assert!(shown(if active {
                    l.t("目前已連接", "Connected now")
                } else {
                    l.t("目前未連接", "Disconnected now")
                }));
                assert!(shown(l.t("參考碼", "Reference code")));
                assert!(shown("VAN: RESTRICTION: 5"));
                assert!(!shown("READY"));
            }
        }
    }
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
                let rect = ui
                    .scope(|ui| card(ui, lang, &r, false, &Panel::default()))
                    .response
                    .rect;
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
                            let rect = ui
                                .scope(|ui| card(ui, lang, &r, overview, &Panel::default()))
                                .response
                                .rect;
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
                    let rect = ui
                        .scope(|ui| card(ui, Lang::En, &r, false, &Panel::default()))
                        .response
                        .rect;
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
