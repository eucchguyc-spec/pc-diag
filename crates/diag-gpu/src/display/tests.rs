use super::*;

#[test]
fn primary_igpu_requires_a_proven_match_and_an_actual_discrete_gpu() {
    let integrated = GpuAdapterReport {
        luid: "i".into(),
        ..Default::default()
    };
    let discrete = GpuAdapterReport {
        luid: "d".into(),
        alias_luids: vec!["d2".into()],
        is_discrete: true,
        ..Default::default()
    };
    let software = GpuAdapterReport {
        luid: "s".into(),
        is_software: true,
        is_discrete: true,
        ..Default::default()
    };
    let adapters = [integrated, software, discrete];
    for (luid, primary, count, expected, discrete) in [
        ("i", true, 3, true, false),
        ("i", false, 3, false, false),
        ("i", true, 1, false, false),
        ("i", true, 2, false, false),
        ("d", true, 3, false, true),
        ("d2", true, 3, false, true),
        ("s", true, 3, false, false),
        ("unknown", true, 3, false, false),
    ] {
        let mut display = DisplayOutputReport {
            adapter_luid: luid.into(),
            is_primary: primary,
            ..Default::default()
        };
        classify(&mut display, &adapters[..count]);
        assert_eq!(
            display.tags.contains(&DiagnosticTag::OutputOnIgpu),
            expected
        );
        assert_eq!(display.adapter_is_discrete, discrete);
    }
}

#[test]
fn shared_desktop_modes_do_not_create_false_per_monitor_refresh_alerts() {
    for target in [Some(59.94), None] {
        let (current, maximum) = output_rates(target, false, Some(144), || {
            panic!("ambiguous GDI mode list")
        });
        assert_eq!(current, target.unwrap_or_default());
        assert_eq!(maximum, None);
        let mut panel = DisplayOutputReport {
            current_refresh_hz: current,
            max_refresh_hz_at_current_res: maximum,
            ..Default::default()
        };
        classify(&mut panel, &[]);
        assert!(!panel.tags.contains(&DiagnosticTag::RefreshRateMismatch));
    }
    assert_eq!(
        output_rates(None, true, Some(60), || Some(144.)),
        (60., Some(144.))
    );
    assert_eq!(
        output_rates(Some(59.94), true, Some(60), || Some(144.)),
        (59.94, Some(144.))
    );
    assert_eq!(output_rates(None, true, Some(1), || None), (0., None));
}

#[test]
fn refresh_rate_requires_an_observed_gap_of_at_least_five_hz() {
    for (current, max, expected) in [
        (60.0, Some(180.0), true),
        (60.0, Some(65.0), true),
        (59.94, Some(60.0), false),
        (144.05, Some(144.0), false),
        (60.0, None, false),
        (0.0, Some(144.0), false),
    ] {
        let mut display = DisplayOutputReport {
            current_refresh_hz: current,
            max_refresh_hz_at_current_res: max,
            ..Default::default()
        };
        classify(&mut display, &[]);
        assert_eq!(
            display.tags.contains(&DiagnosticTag::RefreshRateMismatch),
            expected
        );
    }
}

#[test]
fn only_matching_modes_are_counted_and_defaults_are_excluded() {
    let mode = |w, h, hz| DEVMODEW {
        dmPelsWidth: w,
        dmPelsHeight: h,
        dmDisplayFrequency: hz,
        ..Default::default()
    };
    let modes = [
        mode(1280, 720, 240),
        mode(1920, 1080, 120),
        mode(1920, 1080, 144),
        mode(1080, 1920, 1),
    ];
    assert_eq!(
        highest_hz(modes.into_iter(), 1920, 1080, false),
        Some(144.0)
    );
    assert_eq!(highest_hz(modes.into_iter(), 1080, 1920, false), None);
    assert_eq!(highest_hz(modes.into_iter(), 1080, 1920, true), Some(144.0));
    assert_eq!(highest_hz(modes.into_iter(), 3840, 2160, false), None);
    let rotated = modes.into_iter().chain([mode(1080, 1920, 60)]);
    assert_eq!(highest_hz(rotated, 1080, 1920, true), Some(60.0));
}

#[test]
fn a_target_uses_its_own_rational_and_checks_all_mode_indices() {
    let rate = DISPLAYCONFIG_RATIONAL {
        Numerator: 60000,
        Denominator: 1001,
    };
    let mut target = DISPLAYCONFIG_PATH_TARGET_INFO {
        refreshRate: rate,
        ..Default::default()
    };
    let expected = Some(60000.0 / 1001.0);
    assert_eq!(refresh_rate(target, &[]), expected);
    target.refreshRate.Denominator = 0;
    assert_eq!(refresh_rate(target, &[]), None);
    let mut mode = DISPLAYCONFIG_MODE_INFO {
        infoType: DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
        ..Default::default()
    };
    mode.Anonymous.targetMode.targetVideoSignalInfo.vSyncFreq = rate;
    assert_eq!(refresh_rate(target, &[mode]), expected);
    mode.infoType = DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;
    assert_eq!(refresh_rate(target, &[mode]), None);
    mode.infoType = DISPLAYCONFIG_MODE_INFO_TYPE_TARGET;
    mode.id = 1;
    assert_eq!(refresh_rate(target, &[mode]), None);
    target.Anonymous.modeInfoIdx = u32::MAX;
    assert_eq!(refresh_rate(target, &[mode]), None);
    let mut source = DISPLAYCONFIG_PATH_SOURCE_INFO::default();
    source.Anonymous.modeInfoIdx = u32::MAX;
    assert!(source_mode(source, &[mode]).is_none());
}

#[test]
fn source_mode_requires_the_exact_adapter_and_source() {
    let source = DISPLAYCONFIG_PATH_SOURCE_INFO::default();
    let mut mode = DISPLAYCONFIG_MODE_INFO {
        infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
        ..Default::default()
    };
    mode.Anonymous.sourceMode = DISPLAYCONFIG_SOURCE_MODE {
        width: 3840,
        height: 2160,
        ..Default::default()
    };
    assert_eq!(source_mode(source, &[mode]).unwrap().width, 3840);
    mode.adapterId.LowPart = 1;
    assert!(source_mode(source, &[mode]).is_none());
    mode.adapterId.LowPart = 0;
    mode.id = 1;
    assert!(source_mode(source, &[mode]).is_none());
}
