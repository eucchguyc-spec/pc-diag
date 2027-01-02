//! Drive real egui actions without creating a DX12 device or writing preferences.
use super::*;
use diag_model::{AiGpuEvent, AiGpuRow, AiPcieRow, Severity};
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

fn device(index: u32, discrete: bool) -> Device {
    Device {
        gpu_index: index,
        luid: format!("0x{index:016X}"),
        name: format!("Test GPU {index}"),
        vram_mib: 8192,
        discrete,
        ..Default::default()
    }
}
fn state() -> State {
    let mut s = State {
        page: Page::AiGpu,
        lang: Lang::En,
        ..Default::default()
    };
    s.ai_gpu.inventory(vec![device(3, true), device(7, false)]);
    s
}

fn draw(ctx: &Context, s: &mut State, height: f32, events: Vec<Event>) -> egui::FullOutput {
    ctx.run(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(752., height))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let width = ui.available_width();
                show(ui, s);
                assert!(
                    ui.min_rect().width() <= width + 1.,
                    "page width {} > {width}",
                    ui.min_rect().width()
                );
            });
        },
    )
}

fn find(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
    output.shapes.iter().find_map(|item| {
        if let Shape::Text(t) = &item.shape
            && t.galley.text() == label
        {
            let point = t.pos + t.galley.size() * 0.5;
            (!t.galley.elided && item.clip_rect.contains(point)).then_some(point)
        } else {
            None
        }
    })
}

fn click(ctx: &Context, s: &mut State, label: &str) {
    let output = draw(ctx, s, 900., vec![]);
    let pos = find(&output, label).unwrap_or_else(|| panic!("clipped or missing {label}"));
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [Event::PointerMoved(pos), button(true), button(false)] {
        draw(ctx, s, 900., vec![event]);
    }
}

#[test]
fn read_only_session_uses_the_latest_limits_without_starting_a_writer() {
    let mut s = state();
    let ctrl = DiagController::new(
        diag_core::AppConfig::default(),
        diag_core::PortablePaths::current().unwrap(),
    );
    let panel = &mut s.ai_gpu;
    panel.config.max_core_temp_c = 72.;
    panel.dirty = true;
    // A UI preference write is outstanding. Coalesce the subsequent edit.
    assert!(!panel.poll(&ctrl, false, false));
    assert!(panel.pending() && !panel.writing());
    panel.config.max_core_temp_c = 60.;
    assert!(panel.poll(&ctrl, false, true));
    assert!(panel.temporary && !panel.pending());
    assert_eq!(panel.request(false).unwrap().0.max_core_temp_c, 60.);
    assert!(!panel.poll(&ctrl, false, true));
}

#[test]
fn guard_switches_are_independent_and_propagate_to_the_matrix_shortcut() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state();
    click(&ctx, &mut s, "Temperature & power limits");
    // Let the 100 ms expansion animate before hit testing its children.
    for _ in 0..10 {
        draw(&ctx, &mut s, 900., vec![]);
    }
    click(&ctx, &mut s, "Core");
    click(&ctx, &mut s, "Per GPU");
    click(&ctx, &mut s, "Total");
    click(&ctx, &mut s, "Cooldown pause");
    let cfg = s.ai_gpu.request(true).unwrap().0;
    assert!(s.ai_gpu.dirty);
    assert!(!cfg.core_enabled && cfg.vram_enabled && cfg.total_enabled && cfg.per_gpu_enabled);
    assert_eq!(cfg.on_trip, diag_model::AiGpuTripAction::CooldownPause);
    assert!(s.actions.is_empty());
}

#[test]
fn selection_follows_luid_not_enumeration_order_or_reused_index() {
    let mut s = state();
    let (_, selected) = s.ai_gpu.request(false).unwrap();
    assert_eq!(selected, [device(3, true)]);
    let mut same = device(3, true);
    same.gpu_index = 9;
    let mut replacement = device(8, true);
    replacement.gpu_index = 3;
    s.ai_gpu.inventory(vec![replacement.clone(), same.clone()]);
    assert_eq!(s.ai_gpu.request(false).unwrap().1, [same]);
    s.ai_gpu.inventory(vec![replacement]);
    assert!(s.ai_gpu.request(true).is_none());
}

#[test]
fn matrix_shortcut_and_preset_changes_keep_the_selected_compute_mode() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state();
    draw(&ctx, &mut s, 900., vec![]);
    assert!(s.actions.is_empty() && !s.ai_gpu.dirty && !s.ai_gpu.pending());
    click(&ctx, &mut s, "Pipeline");
    assert!(s.ai_gpu.dirty);
    assert!(s.ai_gpu.request(false).is_none());
    click(&ctx, &mut s, "Start test");
    assert!(s.actions.is_empty());
    click(&ctx, &mut s, "Run PCIe matrix");
    assert!(matches!(
        s.actions.pop(),
        Some(Action::StartAiGpu { matrix_only: true })
    ));
    assert_eq!(s.ai_gpu.request(true).unwrap().0.mode, Mode::PcieMatrixOnly);
    assert_eq!(s.ai_gpu.config.mode, Mode::MultiGpuPipeline);
    click(&ctx, &mut s, "All");
    click(&ctx, &mut s, "Balanced");
    click(&ctx, &mut s, "92%");
    click(&ctx, &mut s, "Continuous");
    let (config, devices) = s.ai_gpu.request(false).unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(config.mode, Mode::MultiGpuPipeline);
    assert_eq!(
        (config.vram_pct, config.fp16_ratio_pct, config.duration_secs),
        (92, 50, 0)
    );
    click(&ctx, &mut s, "Start test");
    assert!(matches!(
        s.actions.pop(),
        Some(Action::StartAiGpu { matrix_only: false })
    ));
    click(&ctx, &mut s, "None");
    assert!(s.ai_gpu.request(true).is_none());
}

fn report(n: u32) -> Report {
    let mut r = Report {
        verdict: Some(Verdict::Passed),
        ..Default::default()
    };
    for i in 0..n {
        let gpu_index = i * 3 + 1;
        r.gpus.push(AiGpuRow {
            device: device(gpu_index, true),
            ..Default::default()
        });
        r.matrix.rows.push(AiPcieRow {
            gpu_index,
            h2d: Some(12.34),
            d2h: Some(14.56),
            peers: vec![Some(7.89); n as usize],
            ..Default::default()
        });
    }
    r
}

#[test]
fn minimum_body_keeps_stop_and_exports_visible_and_matrix_coordinates_dense() {
    for lang in [Lang::Zh, Lang::En] {
        for n in [1, 2, 4] {
            let ctx = Context::default();
            theme::install(&ctx);
            let mut s = state();
            s.lang = lang;
            s.ai_gpu.begin(Mode::PcieMatrixOnly);
            s.job = Some(Job::AiGpu);
            let mut r = report(n);
            r.verdict = None;
            s.ai_gpu.progress = Some(Box::new(r));
            let out = draw(&ctx, &mut s, 392., vec![]);
            assert!(find(&out, lang.t("停止", "Stop")).is_some());
            assert!(find(&out, "12.34 / 14.56").is_some());
            assert_eq!(find(&out, "7.89").is_some(), n > 1);
            assert!(s.ai_gpu.report.is_none());
            click(&ctx, &mut s, lang.t("停止", "Stop"));
            assert!(matches!(s.actions.pop(), Some(Action::StopAiGpu)));
            s.job = None;
            s.ai_gpu.finish(Arc::new(report(n)));
            for tab in [Tab::Monitor, Tab::Events, Tab::Matrix] {
                s.ai_gpu.tab = tab;
                let out = draw(&ctx, &mut s, 392., vec![]);
                for label in [lang.t("開始測試", "Start test"), "JSON", "MD"] {
                    assert!(find(&out, label).is_some(), "{lang:?} {tab:?} {label}");
                }
            }
            click(&ctx, &mut s, "JSON");
            assert!(matches!(
                s.actions.pop(),
                Some(Action::ExportAiGpu(Export::Json))
            ));
            click(&ctx, &mut s, "MD");
            assert!(matches!(
                s.actions.pop(),
                Some(Action::ExportAiGpu(Export::Markdown))
            ));
        }
    }
}

#[test]
fn minimum_precision_is_not_presented_as_native_and_failed_probes_show_emulation() {
    let mut gpu = device(2, true);
    gpu.precision = "Native FP16".into();
    assert!(precision(Lang::Zh, &gpu).starts_with("FP16(模擬)"));
    gpu.fp16 = true;
    assert_eq!(precision(Lang::En, &gpu), "Native FP16");
    gpu.precision = "min16float".into();
    assert!(precision(Lang::En, &gpu).contains("minimum 16 bits"));
    assert!(!precision(Lang::Zh, &gpu).contains("原生"));
}

#[test]
fn unassigned_whea_is_red_above_the_matrix_without_blaming_a_slot() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state();
    let mut r = report(2);
    r.whea17_delta = Some(1);
    r.events.push(AiGpuEvent {
        event_id: Some(17),
        severity: Severity::Fail,
        ..Default::default()
    });
    s.ai_gpu.finish(Arc::new(r));
    s.ai_gpu.tab = Tab::Matrix;
    let out = draw(&ctx, &mut s, 900., vec![]);
    assert!(
        out.shapes
            .iter()
            .any(|shape| matches!(&shape.shape,Shape::Text(t)
        if t.galley.text()=="ERR · WHEA 17 Δ 1" && t.galley.job.sections[0].format.color==RED))
    );
    assert!(
        find(
            &out,
            "Unassigned WHEA 17 event. Check the PCI device location."
        )
        .is_some()
    );
    assert!(find(&out, "GPU #1 ERR").is_none());
    assert!(find(&out, "GPU #4 ERR").is_none());
}

#[test]
fn long_driver_messages_keep_the_tabs_above_the_fold_and_render_only_visible_events() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state();
    let mut r = report(2);
    r.status = "DXGI_ERROR_DEVICE_REMOVED ".repeat(96);
    r.gpus[0].device.name = "顯卡名稱 ABC".repeat(64);
    r.gpus[0].status = "A".repeat(128);
    r.events = vec![
        AiGpuEvent {
            message: "X".repeat(1024),
            severity: Severity::Fail,
            ..Default::default()
        };
        1024
    ];
    r.verdict = Some(Verdict::Failed);
    s.ai_gpu.finish(Arc::new(r));
    for tab in [Tab::Monitor, Tab::Matrix, Tab::Events] {
        s.ai_gpu.tab = tab;
        let out = draw(&ctx, &mut s, 392., vec![]);
        assert!(find(&out, "Monitor").is_some());
        assert!(find(&out, "PCIe matrix").is_some());
        assert!(find(&out, "JSON").is_some());
        if tab == Tab::Events {
            let rows = out
                .shapes
                .iter()
                .filter(|shape| matches!(&shape.shape,Shape::Text(t) if t.galley.text()=="ERR"))
                .count();
            assert!((1..20).contains(&rows), "Visible event rows = {rows}");
        }
    }
}

#[test]
fn guard_completion_reveals_readings_and_event_link_without_starting_a_new_test() {
    let mut r = report(1);
    r.verdict = Some(Verdict::AbortedByGuard);
    r.events.push(AiGpuEvent {
        message: "WHEA 17".into(),
        severity: Severity::Fail,
        event_id: Some(17),
        record_id: Some(8123),
        ..Default::default()
    });
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = state();
    s.ai_gpu.finish(Arc::new(r));
    assert_eq!(s.ai_gpu.tab, Tab::Events);
    let out = draw(&ctx, &mut s, 900., vec![]);
    assert!(find(&out, "ABORTED").is_some());
    click(&ctx, &mut s, "Event Viewer");
    assert!(matches!(
        crate::jump::take(&ctx),
        Some(diag_model::NativeJumpTarget::EventRecord {
            record_id: 8123,
            ..
        })
    ));
    assert!(s.actions.is_empty());
}
