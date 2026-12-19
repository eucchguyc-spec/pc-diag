//! Drive the same egui controls as the desktop without dispatching jobs.
use super::*;
use egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Shape};

fn draw(ctx: &Context, s: &mut State, size: egui::Vec2, events: Vec<Event>) -> egui::FullOutput {
    ctx.run(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let width = ui.available_width();
                show(ui, s);
                assert!(
                    ui.min_rect().width() <= width + 1.,
                    "page expanded beyond {width}"
                );
            });
        },
    )
}

fn click(ctx: &Context, s: &mut State, label: &str) {
    let size = vec2(752., 870.);
    let output = draw(ctx, s, size, vec![]);
    let pos = output
        .shapes
        .iter()
        .find_map(|item| {
            if let Shape::Text(t) = &item.shape
                && t.galley.text() == label
            {
                let pos = t.pos + t.galley.size() / 2.;
                assert!(
                    !t.galley.elided && item.clip_rect.contains(pos),
                    "clipped {label}"
                );
                Some(pos)
            } else {
                None
            }
        })
        .unwrap_or_else(|| panic!("Missing {label}"));
    let mouse = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for event in [Event::PointerMoved(pos), mouse(true), mouse(false)] {
        draw(ctx, s, size, vec![event]);
    }
}

#[test]
fn live_readback_cannot_claim_completion_or_show_pending_samples_as_empty() {
    assert_eq!(live_percent(0.375), "37.5%");
    assert_eq!(live_percent(0.99999), "99.9%");
    assert_eq!(live_percent(1.), "99.9%");
    assert_eq!(live_percent(f32::NAN), "—");
    for lang in [Lang::Zh, Lang::En] {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut s = State {
            lang,
            page: Page::Ram,
            job: Some(Job::Ram),
            ..Default::default()
        };
        s.ram.progress = Some(Box::new(Progress {
            report: Report {
                result: Outcome::Running,
                total_errors: 1,
                ..Default::default()
            },
            pass: 1,
            pattern_index: 1,
            pattern_count: 1,
            fraction: 0.99999,
            ..Default::default()
        }));
        s.ram.detail = Detail::Errors;
        let out = draw(&ctx, &mut s, vec2(752., 870.), vec![]);
        let shown = |text: &str| {
            out.shapes
                .iter()
                .any(|item| matches!(&item.shape, Shape::Text(t) if t.galley.text() == text))
        };
        assert!(shown("99.9%"));
        assert!(shown(
            lang.t("等待彙整錯位樣本", "Collecting error samples")
        ));
        assert!(!shown("Bits in Error Mask"));
        assert!(!shown(lang.t("沒有錯位樣本", "No error samples")));
    }
}

#[test]
fn page_does_not_auto_start_and_prevents_overlap() {
    for lang in [Lang::Zh, Lang::En] {
        let ctx = Context::default();
        theme::install(&ctx);
        let mut s = State {
            lang,
            page: Page::Ram,
            ..Default::default()
        };
        draw(&ctx, &mut s, vec2(752., 440.), vec![]);
        assert!(s.actions.is_empty() && !s.ram.config.enable_row_hammer);
        click(&ctx, &mut s, "5");
        assert_eq!(s.ram.config.passes, 5);
        click(&ctx, &mut s, lang.t("增量 Checkpoint", "Checkpoint"));
        assert_eq!(
            s.ram.config.checkpoint_path.as_deref(),
            Some(std::path::Path::new("data/ram/checkpoint.json"))
        );
        click(
            &ctx,
            &mut s,
            lang.t("匯入 MemTest86 XML", "Import MemTest86 XML"),
        );
        assert!(matches!(s.actions.pop(), Some(Action::ImportRam)));
        let start = lang.t("開始測試", "Start test");
        for job in [Job::CpuDiag, Job::Scan, Job::Benchmark, Job::Session] {
            s.job = Some(job);
            click(&ctx, &mut s, start);
            assert!(s.actions.is_empty());
        }
        s.job = None;
        click(&ctx, &mut s, start);
        assert!(matches!(s.actions.pop(), Some(Action::StartRam)));
        s.job = Some(Job::Ram);
        click(&ctx, &mut s, lang.t("停止測試", "Stop test"));
        assert!(matches!(s.actions.pop(), Some(Action::StopRam)));
        s.stopping = true;
        click(&ctx, &mut s, lang.t("正在停止", "Stopping"));
        assert!(s.actions.is_empty());
    }
}

#[test]
fn row_hammer_requires_explicit_click_and_empty_list_cannot_start() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        page: Page::Ram,
        ..Default::default()
    };
    click(&ctx, &mut s, "Clear");
    assert!(!s.ram.ready());
    click(&ctx, &mut s, "Start test");
    assert!(s.actions.is_empty());
    click(&ctx, &mut s, "Row Hammer simulation");
    assert_eq!(s.ram.config.patterns(), [Pattern::RowHammerBestEffort]);
    assert!(s.ram.config.enable_row_hammer);
    click(&ctx, &mut s, "Select 14 patterns");
    assert_eq!(s.ram.config.patterns().len(), 14);
    assert!(!s.ram.config.enable_row_hammer);
}

#[test]
fn external_and_native_results_remain_distinct_and_exportable() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut s = State {
        lang: Lang::En,
        page: Page::Ram,
        ..Default::default()
    };
    let local = Arc::new(Report {
        result: Outcome::AbortedWatchdog,
        watchdog_events: vec!["WatchdogWarning".into()],
        ..Default::default()
    });
    accept_report(&mut s, local.clone());
    assert_eq!(s.ram.detail, Detail::Events);
    let external = Arc::new(External {
        source_filename: "sample.xml".into(),
        total_errors: Some(44),
        ..Default::default()
    });
    accept_import(&mut s, external.clone());
    let snap = s.snapshot.as_deref().unwrap();
    assert_eq!(snap.ram_test_report.as_ref(), Some(local.as_ref()));
    assert_eq!(snap.imported_memtest86.as_ref(), Some(external.as_ref()));
    assert_eq!(s.ram.mode, Mode::External);
    click(&ctx, &mut s, "Results");
    click(&ctx, &mut s, "Export HTML");
    assert!(matches!(
        s.actions.pop(),
        Some(Action::ExportRam { html: true })
    ));
    click(&ctx, &mut s, "Export XML");
    assert!(matches!(
        s.actions.pop(),
        Some(Action::ExportRam { html: false })
    ));
}

#[cfg(debug_assertions)]
#[test]
fn synthetic_views_fit_and_yield_no_runnable_actions() {
    for lang in [Lang::Zh, Lang::En] {
        for view in 0..5 {
            let ctx = Context::default();
            theme::install(&ctx);
            let mut s = State {
                lang,
                page: Page::Ram,
                ..Default::default()
            };
            crate::verify::ram::fixture(&mut s, view);
            for size in [vec2(752., 438.), vec2(1076., 764.)] {
                draw(&ctx, &mut s, size, vec![]);
                assert!(s.actions.is_empty());
            }
        }
    }
}
