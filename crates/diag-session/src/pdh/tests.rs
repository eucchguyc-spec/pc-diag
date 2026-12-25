use super::*;

#[test]
fn picker_startup_checks_the_selected_pid_and_executable_before_sampling() {
    let names = || {
        Some(HashMap::from([
            (32, "Game.exe".into()),
            (80, "Edit.exe".into()),
        ]))
    };
    assert!(verify_selection(Some(32), Some(r"C:\Games\GAME.EXE"), names).is_ok());
    // Neither a vanished PID nor another program reusing it is a valid
    // substitute, even when a different PID has the expected image name.
    assert_eq!(
        verify_selection(Some(99), Some("Game.exe"), names)
            .unwrap_err()
            .to_string(),
        "Target:Missing:PID=99"
    );
    assert_eq!(
        verify_selection(Some(80), Some("Game.exe"), names)
            .unwrap_err()
            .to_string(),
        "Target:Reused:PID=80"
    );
    assert_eq!(
        verify_selection(Some(32), Some("Game.exe"), || None)
            .unwrap_err()
            .to_string(),
        "Target:Unverified:PID=32"
    );
    assert!(verify_selection(None, None, || panic!("foreground")).is_ok());
    assert!(verify_selection(Some(32), None, || panic!("CLI PID")).is_ok());
}

#[test]
fn partial_pdh_inventory_rechecks_the_selected_pid_before_engine_sampling() {
    let config = SessionConfig {
        target_pid: Some(32),
        ..Default::default()
    };
    let target = Target::selected(&config, Some("Game-Win64-Shipping.exe"));
    for initial in [None, Some("Game-Win64-Ship")] {
        let mut data = Activity::default();
        data.identify("Other", 99.);
        if let Some(name) = initial {
            data.identify(name, 32.);
        }
        let mut reasons = vec![];
        data.snapshot_if_needed(&target, &mut reasons, || {
            Some(HashMap::from([(32, "GAME-WIN64-SHIPPING.EXE".into())]))
        });
        data.snapshot_if_needed(&target, &mut reasons, || panic!("matched PID"));
        data.engine(&instance(32, "3D"), 71.);
        data.engine(&instance(99, "3D"), 92.);
        let mut sample = SessionSample::default();
        data.populate(&mut sample, &target, Some(99), 42, &config.thresholds);
        assert_eq!(sample.target_pid, Some(32));
        assert_eq!(sample.gpu_3d_pct, Some(71.));
        assert_eq!(sample.top_background_process.unwrap().pid, 99);
        assert!(!sample.target_missing && reasons.is_empty());
    }
}

#[test]
fn snapshot_fallback_rejects_reuse_and_cannot_switch_to_a_sibling() {
    let config = SessionConfig {
        target_pid: Some(32),
        ..Default::default()
    };
    let target = Target::selected(&config, Some("Game.exe"));
    for original in [None, Some("Unrelated")] {
        for snapshot in [
            None,
            Some(HashMap::from([(80, "Game.exe".into())])),
            Some(HashMap::from([(32, "Editor.exe".into())])),
            Some(HashMap::from([(32, "Game".into())])),
        ] {
            let mut data = Activity::default();
            if let Some(name) = original {
                data.identify(name, 32.);
            }
            data.snapshot_if_needed(&target, &mut vec![], || snapshot);
            let mut sample = SessionSample::default();
            data.populate(&mut sample, &target, Some(80), 42, &config.thresholds);
            assert!(sample.target_missing);
            assert!(sample.target_pid.is_none());
        }
    }
}

#[test]
fn complete_pdh_identity_and_automatic_targets_skip_toolhelp() {
    let mut data = Activity::default();
    data.identify("Game#1", 7.);
    for target in [
        Target::Selected(7, "Game.exe".into()),
        Target::Pid(7),
        Target::Foreground,
        Target::Exe("Other".into()),
    ] {
        data.snapshot_if_needed(&target, &mut vec![], || panic!("unnecessary snapshot"));
    }
}

#[test]
fn a_recycled_pid_during_recording_never_matches_another_image_or_foreground() {
    let config = SessionConfig {
        target_pid: Some(32),
        ..Default::default()
    };
    let target = Target::selected(&config, Some("Game.exe"));
    for (name, missing) in [
        ("Game#1", false),
        ("game.EXE", false),
        ("Editor", true),
        ("GameHelper", true),
    ] {
        let mut data = Activity::default();
        data.identify(name, 32.);
        data.identify("Game", 80.);
        data.engine(&instance(32, "3D"), 53.);
        data.engine(&instance(80, "3D"), 95.);
        let mut sample = SessionSample::default();
        data.populate(&mut sample, &target, Some(80), 42, &config.thresholds);
        assert_eq!(sample.target_missing, missing);
        assert_eq!(sample.target_pid, (!missing).then_some(32));
        assert_eq!(sample.gpu_3d_pct, (!missing).then_some(53.));
    }
}

#[test]
fn grouped_cores_and_disk_instances_ignore_totals_and_keep_the_peak() {
    let mut cores = None;
    for (name, pct) in [
        ("0,4", 44.),
        ("1,3", 99.),
        ("0,_Total", 100.),
        ("_Total", 100.),
        ("9", 98.),
    ] {
        if let Some(index) = core_index(name) {
            update_peak(&mut cores, index, pct);
        }
    }
    assert_eq!(cores, Some((67, 99.)));
    assert_eq!(core_index("1024,5"), None);
    let mut disks = None;
    for (name, secs) in [
        ("0 C:", 0.021),
        ("11 D: E:", 0.050),
        ("_Total", 0.082),
        ("8", 0.050),
    ] {
        if let Some(index) = disk_index(name) {
            update_peak(&mut disks, index, secs * 1000.);
        }
    }
    assert_eq!(disks, Some((8, 50.)));
}

#[test]
fn memory_matching_uses_both_luid_parts_including_the_high_sign_bit() {
    let wanted = hex("0x800000000000D855");
    assert_eq!(adapter_luid("luid_0x80000000_0x0000d855_phys_0"), wanted);
    assert_ne!(adapter_luid("luid_0x00000000_0x0000D855_phys_0"), wanted);
    assert_eq!(adapter_luid("luid_0x00000000_0x100000000_phys_0"), None);
    assert_eq!(adapter_luid("luid_0x00000000"), None);
    assert_eq!(adapter_luid("_Total"), None);
}

fn instance(pid: u32, kind: &str) -> String {
    format!("pid_{pid}_luid_0x00000000_0x0000d855_phys_0_eng_1_engtype_{kind}")
}

#[test]
fn automatic_target_keeps_one_ranked_alternate_only_when_foreground_is_missing() {
    let mut data = Activity::default();
    for (pid, name, used) in [
        (7, "game", 99.),
        (8, "browser", 41.),
        (9, "video", 41.),
        (10, "system", 98.),
    ] {
        data.identify(name, f64::from(pid));
        data.engine(&instance(pid, "3D"), used);
    }
    let mut sample = SessionSample::default();
    let alternate = data.populate(
        &mut sample,
        &Target::Foreground,
        None,
        42,
        &Default::default(),
    );
    assert_eq!(sample.top_background_process.as_ref().unwrap().pid, 7);
    assert_eq!(alternate.unwrap().pid, 8);
    assert!(
        data.populate(
            &mut sample,
            &Target::Foreground,
            Some(7),
            42,
            &Default::default()
        )
        .is_none()
    );
    assert_eq!(sample.top_background_process.as_ref().unwrap().pid, 8);
    // A recycled explicit PID must not obscure a real background candidate.
    data.populate(
        &mut sample,
        &Target::Selected(7, "old".into()),
        None,
        42,
        &Default::default(),
    );
    assert!(sample.target_missing);
    assert_eq!(sample.top_background_process.unwrap().pid, 8);
}

#[test]
fn executable_resolution_prefers_foreground_and_excludes_all_matching_instances() {
    let mut data = Activity::default();
    data.identify("遊戲", 50.);
    data.identify("遊戲#1", 51.);
    data.identify("other", 52.);
    data.engine(&instance(50, "3D"), 99.);
    data.engine(&instance(51, "3D"), 52.);
    data.engine(&instance(51, "Copy"), 15.);
    data.engine(&instance(51, "VideoDecode"), 100.);
    data.engine(&instance(52, "3D"), 12.);
    data.engine(&instance(52, "Copy"), 24.);
    let target = Target::new(&SessionConfig {
        target_exe: Some(r"C:\play\遊戲.EXE".into()),
        ..Default::default()
    });
    let mut sample = SessionSample::default();
    data.populate(&mut sample, &target, Some(51), 123, &Default::default());
    assert_eq!(sample.target_pid, Some(51));
    assert!(!sample.target_missing);
    assert_eq!(sample.gpu_3d_pct, Some(52.));
    assert_eq!(sample.gpu_copy_pct, Some(15.));
    let peak = sample.top_background_process.take().unwrap();
    assert_eq!((peak.pid, peak.gpu_pct), (52, 24.));
    assert!(peak.gpu_available && !peak.cpu_available);
    data.populate(&mut sample, &target, Some(52), 123, &Default::default());
    assert_eq!(sample.target_pid, Some(50));
    assert_eq!(sample.gpu_copy_pct, None);
}

#[test]
fn window_binding_uses_pid_even_with_same_exe_and_another_process_in_front() {
    let mut data = Activity::default();
    data.identify("Game", 50.);
    data.identify("Game#1", 51.);
    data.engine(&instance(50, "3D"), 38.);
    data.engine(&instance(51, "3D"), 95.);
    let mut sample = SessionSample::default();
    let mut config = SessionConfig {
        target_pid: Some(50),
        target_window_title: Some("Old label".into()),
        ..Default::default()
    };
    data.populate(
        &mut sample,
        &Target::new(&config),
        Some(51),
        123,
        &config.thresholds,
    );
    assert_eq!(sample.target_pid, Some(50));
    assert_eq!(sample.gpu_3d_pct, Some(38.));
    config.target_pid = None;
    data.populate(
        &mut sample,
        &Target::new(&config),
        Some(51),
        123,
        &config.thresholds,
    );
    assert_eq!(sample.target_pid, Some(51));
}

#[test]
fn missing_explicit_target_is_never_replaced_by_foreground() {
    let mut data = Activity::default();
    data.identify("Game", 7.);
    data.engine(&instance(7, "3D"), 0.);
    data.engine(&instance(7, "Copy"), 58.);
    data.engine(&instance(7, "COPY"), 78.);
    let mut sample = SessionSample::default();
    for target in [Target::Pid(8), Target::Exe("different".to_owned())] {
        data.populate(&mut sample, &target, Some(7), 42, &Default::default());
        assert!(sample.target_missing);
        assert_eq!(sample.target_pid, None);
        assert_eq!(sample.gpu_3d_pct, None);
        assert_eq!(sample.gpu_copy_pct, None);
    }
    for target in [
        Target::Pid(7),
        Target::Exe("game".to_owned()),
        Target::Foreground,
    ] {
        data.populate(&mut sample, &target, Some(7), 42, &Default::default());
        assert!(!sample.target_missing);
        assert_eq!(sample.target_pid, Some(7));
        assert_eq!(sample.gpu_3d_pct, Some(0.));
        assert_eq!(sample.gpu_copy_pct, Some(100.));
        assert!(sample.top_background_process.is_none());
    }
}

#[test]
fn process_rates_use_matching_ids_and_cpu_count_and_reject_recycled_instances() {
    let mut data = Activity::default();
    data.identify("app", 30.);
    data.identify("app#1", 31.);
    data.identify("app#10", 35.);
    let previous = HashMap::from([
        ("app".to_owned(), 30),
        ("app#1".to_owned(), 31),
        ("app#10".to_owned(), 34),
    ]);
    data.cpu(&previous, 8, "app#1", 160.);
    data.cpu(&previous, 8, "app", 80.);
    data.cpu(&previous, 8, "app#10", 800.);
    let mut sample = SessionSample::default();
    data.populate(&mut sample, &Target::Pid(30), None, 42, &Default::default());
    let peak = sample.top_background_process.unwrap();
    assert_eq!((peak.pid, peak.cpu_pct), (31, 20.));
    assert!(peak.cpu_available && !peak.gpu_available);
    assert_eq!(peak.name, "app");
}

#[test]
fn never_report_system_target_or_the_sampler_as_contention() {
    let mut data = Activity::default();
    for (pid, name) in [
        (4, "kernel"),
        (100, "Idle"),
        (101, "_Total"),
        (102, "SYSTEM"),
        (103, "pc-diag"),
        (104, "diag-cli.exe"),
        (107, "DIAG-UI.exe"),
        (105, "renamed"),
        (106, "game"),
    ] {
        data.identify(name, f64::from(pid));
        data.engine(&instance(pid, "3D"), 90.);
    }
    let mut sample = SessionSample::default();
    data.populate(
        &mut sample,
        &Target::Pid(106),
        None,
        105,
        &Default::default(),
    );
    assert!(sample.top_background_process.is_none());
}

#[test]
fn unequal_thresholds_do_not_hide_real_background_contention() {
    use diag_model::DiagnosticTag::BackgroundContention;
    // Include boundary equality, both crossing and both below the limit.
    for (cpu, gpu, cpu_limit, gpu_limit, expected, alert) in [
        (19., 38., 19., 40., 30, true),
        (50., 12., 55., 12., 31, true),
        (50., 38., 15., 15., 30, true),
        (18., 38., 19., 40., 31, false),
        (15., 15., 15., 15., 30, true),
    ] {
        let mut data = Activity::default();
        data.identify("game", 42.);
        data.identify("cpu", 30.);
        data.identify("gpu", 31.);
        data.cpu(&HashMap::from([("cpu".into(), 30)]), 1, "cpu", cpu);
        data.engine(&instance(31, "3D"), gpu);
        let config = SessionConfig {
            target_pid: Some(42),
            thresholds: SessionThresholds {
                background_cpu_pct: cpu_limit,
                background_gpu_pct: gpu_limit,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut sample = SessionSample::default();
        data.populate(
            &mut sample,
            &Target::new(&config),
            None,
            123,
            &config.thresholds,
        );
        assert_eq!(
            sample.top_background_process.as_ref().unwrap().pid,
            expected
        );
        let spike = crate::rules::live(&[sample], &config, false, false);
        assert_eq!(
            spike
                .as_ref()
                .is_some_and(|s| s.tags.contains(&BackgroundContention)),
            alert
        );
        if alert {
            assert_eq!(
                spike.unwrap().trigger_metrics["bg_pid"],
                expected.to_string()
            );
        }
    }
}
