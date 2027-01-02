use super::*;
use diag_model::{DriveStorageReport, SelfTestRecord, SystemSnapshot, UpdateManifest};
use std::fs;

fn desktop(paths: &PortablePaths) -> Desktop {
    let config = AppConfig::load(paths, false).unwrap();
    let mut ui = Desktop::new(paths.clone(), config, false, UiPreferences::default(), None);
    ui.state.actions.clear();
    ui
}
fn offer() -> UpdateState {
    UpdateState::UpdateAvailable {
        manifest: UpdateManifest {
            version: "999.0.1".into(),
            ..Default::default()
        },
    }
}
fn deliver(ui: &mut Desktop) {
    let busy = ui.prompt_busy();
    ui.state
        .updates
        .accept_startup(offer(), busy, ui.controller.dismissed_in_session());
}
fn settle(ui: &mut Desktop) {
    let start = Instant::now();
    while ui.update_setting.is_some() {
        ui.poll_update_preference();
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(2));
    }
}
#[test]
fn completion_takes_priority_then_restores_the_same_startup_offer() {
    use diag_model::{TestCompletionSummary, TestCompletionVerdict};
    use egui::{Context, Event, Key, Modifiers, Pos2, RawInput, Rect, Shape, vec2};
    let ctx = Context::default();
    theme::install(&ctx);
    let frame = |ui: &mut Desktop, events| {
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024., 720.))),
                events,
                ..Default::default()
            },
            |ctx| ui.show_dialogs(ctx, false, false),
        );
        out.shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    for update_first in [true, false] {
        let mut ui = desktop(&PortablePaths::current().unwrap());
        if update_first {
            deliver(&mut ui);
            frame(&mut ui, vec![]);
        }
        let result = TestCompletionSummary {
            run_id: 1,
            title: "記憶體測試完成".into(),
            verdict: TestCompletionVerdict::Passed,
            duration_secs: 522.,
            ..Default::default()
        };
        ui.primary_event(DiagEvent::TestCompleted(result.clone()));
        if !update_first {
            deliver(&mut ui);
        }
        frame(&mut ui, vec![]);
        let first = frame(&mut ui, vec![]);
        assert!(
            first.contains("PASS") && first.contains("08:42") && !first.contains("999.0.1"),
            "{first}"
        );
        frame(
            &mut ui,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(ui.state.updates.visible && !ui.state.completion.visible());
        ui.primary_event(DiagEvent::TestCompleted(result));
        frame(&mut ui, vec![]);
        let second = frame(&mut ui, vec![]);
        assert!(
            !second.contains("PASS") && second.contains("999.0.1"),
            "{second}"
        );
        assert!(ui.state.actions.is_empty());
    }
}

#[test]
fn ping_completion_and_cancellation_keep_distinct_alert_policies() {
    use diag_model::{
        NavTab, PingTestReport, TestCompletionSummary, TestCompletionVerdict as Verdict,
    };
    for verdict in [
        Verdict::Passed,
        Verdict::CancelledByUser,
        Verdict::CompletedWithWarnings,
        Verdict::Failed,
    ] {
        let mut ui = desktop(&PortablePaths::current().unwrap());
        ui.state.job = Some(Job::Ping);
        let report = Arc::new(PingTestReport {
            cancelled: verdict == Verdict::CancelledByUser,
            samples_total: 42,
            ..Default::default()
        });
        ui.primary_event(DiagEvent::PingProgress(report.clone()));
        assert!(ui.state.ping.progress.is_some() && ui.state.ping.report.is_none());
        ui.primary_event(DiagEvent::PingReport(report));
        ui.primary_event(DiagEvent::TestCompleted(TestCompletionSummary {
            run_id: 1,
            target_tab: NavTab::Ping,
            test_kind: NavTab::Ping.test_kind(),
            verdict,
            ..Default::default()
        }));
        assert_eq!(
            ui.state.completion.visible(),
            verdict != Verdict::CancelledByUser
        );
        assert_eq!(ui.state.ping.report.as_ref().unwrap().samples_total, 42);
        assert!(ui.state.ping.progress.is_none());
    }
}

#[test]
fn every_job_and_hardware_self_test_get_only_a_badge_without_deferred_popup() {
    let paths = PortablePaths::current().unwrap();
    for job in [
        Job::Snapshot,
        Job::Scan,
        Job::Benchmark,
        Job::CpuDiag,
        Job::Ram,
        Job::AiGpu,
        Job::Ping,
        Job::Rma,
        Job::RmaSetup,
        Job::Session,
        Job::SelfTest,
        Job::Load,
        Job::Diff,
        Job::Export,
    ] {
        let mut ui = desktop(&paths);
        ui.state.job = Some(job);
        deliver(&mut ui);
        assert!(ui.state.updates.candidate().is_some() && !ui.state.updates.visible);
        ui.state.job = None;
        ui.poll_update();
        assert!(!ui.state.updates.visible);
    }
    let mut ui = desktop(&paths);
    let mut snapshot = SystemSnapshot::new(std::time::SystemTime::now().into(), 14, None);
    snapshot.storage = Some(vec![DriveStorageReport {
        self_test: Some(SelfTestRecord {
            in_progress: true,
            ..Default::default()
        }),
        ..Default::default()
    }]);
    ui.state.snapshot = Some(Arc::new(snapshot));
    deliver(&mut ui);
    assert!(!ui.can_install() && !ui.state.updates.visible && ui.state.updates.offered().is_some());
}
#[test]
fn startup_waits_for_a_complete_frame_and_cancels_without_stealing_focus() {
    let mut config = AppConfig::default();
    config.update.repo_owner = "!".into(); // This check must never need a live service.
    let ctrl = DiagController::new(config, PortablePaths::current().unwrap());
    let ctx = egui::Context::default();
    let mut startup = Startup::new(true);
    let _ = ctx.run(Default::default(), |ctx| {
        assert!(startup.poll(ctx, &ctrl).is_none());
        assert!(matches!(startup, Startup::AfterFirstFrame));
    });
    let _ = ctx.run(Default::default(), |ctx| {
        assert!(startup.poll(ctx, &ctrl).is_none());
    });
    assert!(matches!(startup, Startup::Checking(_)));
    startup.cancel();
    let start = Instant::now();
    while startup.pending() {
        assert!(startup.poll(&ctx, &ctrl).is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(2));
    }
    assert!(
        ctrl.start_startup_update_check_if_enabled()
            .unwrap()
            .is_none()
    );
}
#[test]
fn persistent_skip_reset_and_later_survive_desktop_recreation() {
    let base = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("ui-skip-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();
    let paths = PortablePaths::new(&base);
    fs::write(
        paths.config(),
        "[update]\nrules_auto_update=false # independent\n",
    )
    .unwrap();
    let mut ui = desktop(&paths);
    deliver(&mut ui);
    assert!(ui.state.updates.visible);
    ui.request_update(Intent::Skip);
    settle(&mut ui);
    assert!(!ui.state.updates.visible && ui.state.updates.candidate().is_none());
    drop(ui);
    let mut ui = desktop(&paths);
    deliver(&mut ui);
    assert!(!ui.state.updates.visible && ui.state.updates.candidate().is_none());
    // Simulate the successful result of a user-initiated check.
    ui.state.updates.visible = true;
    ui.state.updates.accept(offer());
    ui.request_update(Intent::ResetSkip);
    settle(&mut ui);
    assert!(ui.state.updates.skipped_version.is_empty());
    let before = fs::read(paths.config()).unwrap();
    ui.request_update(Intent::Later);
    assert!(ui.controller.dismissed_in_session());
    assert!(ui.state.updates.candidate().is_some() && !ui.state.updates.visible);
    drop(ui);
    assert_eq!(before, fs::read(paths.config()).unwrap());
    let mut ui = desktop(&paths);
    deliver(&mut ui);
    assert!(ui.state.updates.visible);
    ui.request_update(Intent::SetStartup(false));
    settle(&mut ui);
    let mut next = desktop(&paths);
    deliver(&mut next);
    assert!(!next.state.updates.visible);
    assert!(!next.state.rules.status.auto_update_enabled);
    assert!(
        fs::read_to_string(paths.config())
            .unwrap()
            .contains("# independent")
    );
    fs::remove_file(paths.config()).unwrap();
    fs::remove_dir(base).unwrap();
}
