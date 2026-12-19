use super::*;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Shape};
fn state(lang: Lang) -> State {
    let mut s = State {
        lang,
        ..Default::default()
    };
    let map = Map {
        p_core_count: 8,
        e_core_count: 16,
        logical_count: 32,
        processor_name: "Test processor".into(),
        cores: (0..24)
            .map(|id| PhysicalCoreInfo {
                core_index: id,
                is_p_core: id < 8,
                is_favored: id < 2,
                logical_processor_ids: vec![id as u32],
                affinity_mask: 1 << id,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    s.cpu.info = Some(Box::new((map, Default::default())));
    s
}

#[test]
fn core_matrix_distinguishes_partial_coverage_and_unavailable_whea_from_zero() {
    for lang in [Lang::Zh, Lang::En] {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        for (reason, whea, complete) in [
            ("Cancelled", true, false),
            ("CompletedWheaUnavailable", false, false),
            ("Completed", true, true),
        ] {
            let mut s = state(lang);
            s.cpu.show_result = true;
            let mut report = Report {
                topology: s.cpu.info.as_ref().unwrap().0.clone(),
                overall_passed: complete,
                stop_reason: reason.into(),
                whea_available: whea,
                core_results: vec![diag_model::CoreDegradationResult {
                    verified_blocks: 14,
                    verdict: Verdict::Pass,
                    ..Default::default()
                }],
                ..Default::default()
            };
            if !whea {
                report.core_results.push(diag_model::CoreDegradationResult {
                    core_index: 1,
                    verdict: Verdict::Fail,
                    whea_19_count: 2,
                    ..Default::default()
                });
            }
            s.cpu.report = Some(Box::new(report));
            let frame = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 910.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| show(ui, &mut s));
                },
            );
            let has = |text: &str| {
                frame
                    .shapes
                    .iter()
                    .any(|item| matches!(&item.shape, Shape::Text(t) if t.galley.text()==text))
            };
            assert_eq!(has("1 PASS"), complete);
            assert_eq!(has(lang.t("1 已取樣", "1 SAMPLED")), !complete);
            assert_eq!(has("WHEA 0/0"), whea);
            if !whea {
                assert!(has("WHEA —/—"));
                assert!(has("WHEA 2+/—") && has("FAIL"));
            }
        }
    }
}

#[test]
fn no_selection_and_unverified_favored_never_start() {
    let mut s = state(Lang::En);
    assert!(s.cpu.ready());
    s.cpu.config.core_selection = Selection::FavoredPCoresOnly;
    for c in &mut s.cpu.info.as_mut().unwrap().0.cores {
        c.is_favored = false;
    }
    assert!(!s.cpu.ready());
    s.cpu.config.core_selection = Selection::CustomCores;
    s.cpu.config.selected_core_indices = vec![99];
    assert!(!s.cpu.ready());
    s.cpu.config.selected_core_indices = vec![1];
    assert!(s.cpu.ready());
    for w in &mut s.cpu.config.stages {
        w.duration_secs = 0;
    }
    assert!(!s.cpu.ready());
}
#[test]
fn narrow_selector_presets_single_core_and_stop_are_reachable() {
    for lang in [Lang::Zh, Lang::En] {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut s = state(lang);
        let click = |s: &mut State, text: &str| {
            let mut frame = |events| {
                ctx.run(
                    RawInput {
                        events,
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 910.))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| show(ui, s));
                    },
                )
            };
            let output = frame(vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|draw| {
                    if let Shape::Text(t) = &draw.shape
                        && t.galley.text() == text
                    {
                        let p = t.pos + t.galley.size() * 0.5;
                        assert!(
                            !t.galley.elided && draw.clip_rect.contains(p),
                            "clipped {text}"
                        );
                        Some(p)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| panic!("Missing {text}"));
            let button = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            for e in [Event::PointerMoved(pos), button(true), button(false)] {
                frame(vec![e]);
            }
            frame(vec![]);
        };
        click(&mut s, lang.t("僅特挑 P-Core", "Favored P"));
        assert_eq!(s.cpu.config.core_selection, Selection::FavoredPCoresOnly);
        click(&mut s, "P1");
        assert_eq!(s.cpu.config.selected_core_indices, [0]);
        click(&mut s, lang.t("標準排查 · 4 輪", "Standard · 4"));
        let setup = lang.t("6. 模擬安裝 Windows 部署", "6. Windows setup");
        assert_eq!(
            s.cpu.config.estimate_secs(&s.cpu.info.as_ref().unwrap().0),
            560
        );
        click(&mut s, setup);
        assert_eq!(
            s.cpu.config.estimate_secs(&s.cpu.info.as_ref().unwrap().0),
            460
        );
        click(&mut s, setup);
        click(&mut s, lang.t("隨機抖動 · 1–5 ms", "Jitter · 1–5 ms"));
        let stage = |kind| s.cpu.config.stages.iter().find(|x| x.kind == kind).unwrap();
        assert!(stage(Kind::JitTlsBurst).pulse_jitter);
        let deployment = stage(Kind::WindowsSetupSimulation);
        assert!(!deployment.pulse_jitter);
        assert_eq!(deployment.pulse_active_ms, Some(35));
        assert_eq!(deployment.pulse_idle_ms, Some(3));
        assert_eq!(deployment.thread_count(1, 2), 1);
        assert_eq!(
            s.cpu.config.estimate_secs(&s.cpu.info.as_ref().unwrap().0),
            560
        );
        click(&mut s, lang.t("摺疊設定", "Hide stages"));
        assert!(s.cpu.folded);
        click(&mut s, lang.t("開始檢測", "Start test"));
        assert!(matches!(s.actions.pop(), Some(Action::StartCpu)));
        s.job = Some(Job::Benchmark);
        click(&mut s, lang.t("開始檢測", "Start test"));
        assert!(s.actions.is_empty());
        s.job = Some(Job::CpuDiag);
        click(&mut s, lang.t("停止檢測", "Stop"));
        assert!(matches!(s.actions.pop(), Some(Action::StopCpu)));
        s.job = None;
        s.cpu.show_result = true;
        s.cpu.report = Some(Box::new(Report {
            anomalies: vec![diag_model::DegradationAnomaly {
                kind: "WheaCorrected19".into(),
                physical_core: Some(4),
                apic_id: Some(8),
                workload: Kind::WindowsSetupSimulation,
                event_record_id: Some(77892),
                channel: Some("System".into()),
                ..Default::default()
            }],
            ..Default::default()
        }));
        click(&mut s, lang.t("事件檢視器", "Event Viewer"));
        assert_eq!(
            crate::jump::take(&ctx),
            Some(diag_model::NativeJumpTarget::event_record("System", 77892))
        );
    }
}

#[test]
fn deployment_anomalies_keep_exact_workload_and_physical_identity() {
    for lang in [Lang::Zh, Lang::En] {
        let mut s = state(lang);
        s.cpu.show_result = true;
        let anomalies = ["ChecksumMismatch", "WheaCorrected19", "WheaFatal18"]
            .into_iter()
            .enumerate()
            .map(|(i, kind)| diag_model::DegradationAnomaly {
                workload: Kind::WindowsSetupSimulation,
                kind: kind.into(),
                loop_index: 1,
                physical_core: Some(1 + i),
                apic_id: Some(10 + i as u32),
                ..Default::default()
            })
            .collect();
        s.cpu.report = Some(Box::new(Report {
            anomalies,
            ..Default::default()
        }));
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(760., 910.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| show(ui, &mut s));
            },
        );
        for core in 1..=3 {
            let actual = output
                .shapes
                .iter()
                .find_map(|draw| {
                    if let Shape::Text(t) = &draw.shape
                        && t.galley.text().contains("WindowsSetupSimulation")
                        && t.galley
                            .text()
                            .contains(&format!("#{core} · APIC {}", 9 + core))
                    {
                        Some(t)
                    } else {
                        None
                    }
                })
                .expect("setup anomaly with physical core and APIC");
            assert!(!actual.galley.elided);
        }
    }
}
