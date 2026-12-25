use super::*;
use crossbeam_channel::unbounded;
use diag_model::SessionSample;

fn test_folder() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap()
}

fn sample_report() -> SessionReport {
    let mut report = SessionReport::default();
    report.started_at_utc = SystemTime::now().into();
    report.ended_at_utc = report.started_at_utc;
    report.samples.push(SessionSample {
        offset_ms: 200,
        target_pid: Some(2),
        frame_pid: Some(2),
        fps_avg: Some(100.),
        timestamp_utc: report.ended_at_utc,
        ..Default::default()
    });
    report
}

#[test]
fn desktop_saves_even_if_no_ui_events_are_consumed() {
    let root = test_folder();
    let paths = PortablePaths::new(root.path());
    let path = filename(&paths);
    let file = path.clone();
    let task = TaskHandle::start("save-without-paint", move |_, tx| {
        let report = sample_report();
        let partial = checkpoint(&report);
        save(&paths, &file, &partial)?;
        assert!(std::fs::read_to_string(&file)?.contains("Session:Incomplete"));
        finish(&paths, file, report, tx)
    })
    .unwrap();
    task.join().unwrap();
    let snap: SystemSnapshot = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let report = snap.session.unwrap();
    assert_eq!(report.samples[0].fps_avg, Some(100.));
    assert!(
        !report
            .degraded_reasons
            .iter()
            .any(|s| s == "Session:Incomplete")
    );
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn save_failure_keeps_the_recording_and_explains_why() {
    let root = test_folder();
    let paths = PortablePaths::new(root.path());
    std::fs::write(root.path().join("data"), "existing file").unwrap();
    let (tx, rx) = unbounded();
    let event = finish(&paths, filename(&paths), sample_report(), &tx).unwrap();
    assert!(
        matches!(event,DiagEvent::Session(report) if report.samples.len()==1 && report.degraded_reasons[0].starts_with("Session:SaveFailed:"))
    );
    assert!(matches!(rx.try_recv(), Ok(DiagEvent::SessionNotice(_))));
    assert!(finish(&paths, filename(&paths), SessionReport::default(), &tx).is_err());
}

#[test]
fn countdown_resolves_on_the_worker_and_cancel_wins_over_a_pick() {
    let (tx, rx) = unbounded();
    let (events, ui) = unbounded();
    tx.send(PickerUpdate::Countdown(3)).unwrap();
    tx.send(PickerUpdate::Picked(WindowTargetInfo {
        pid: 54,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(
        wait_for_game(&rx, &AtomicBool::new(false), &events)
            .unwrap()
            .pid,
        54
    );
    assert!(matches!(ui.try_recv(), Ok(DiagEvent::SessionCountdown(3))));
    tx.send(PickerUpdate::Picked(WindowTargetInfo::default()))
        .unwrap();
    assert!(wait_for_game(&rx, &AtomicBool::new(true), &events).is_err());
}

#[test]
fn hud_does_not_show_a_previous_pid_after_switch() {
    let mut r = sample_report();
    assert_eq!(frame(&r, 10).unwrap().fps, Some(100.));
    assert!(frame(&r, 10).unwrap().waveform.is_some());
    assert!(frame(&r, 0).unwrap().waveform.is_none());
    r.samples.push(SessionSample {
        target_pid: Some(7),
        offset_ms: 400,
        ..Default::default()
    });
    assert_eq!(frame(&r, 10).unwrap().fps, None);
    r.samples.last_mut().unwrap().target_missing = true;
    assert!(frame(&r, 10).is_none());
}
