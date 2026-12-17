use super::*;
use chrono::DateTime;
use diag_events::{Evidence, correlate, parse_event_xml};
use diag_model::IncidentCategory;

fn snapshot(raw_xml: bool) -> SystemSnapshot {
    let events = [
        r#"<Event><System><Provider Name="Display"/><EventID>4101</EventID>
        <TimeCreated SystemTime="2026-01-01T00:00:00Z"/></System>
        <EventData><Data>drv|one&#10;test</Data></EventData></Event>"#,
        r#"<Event><System><Provider Name="Microsoft-Windows-Kernel-Power"/><EventID>41</EventID>
        <TimeCreated SystemTime="2026-01-01T00:00:25Z"/></System>
        <EventData><Data Name="BugcheckCode">0</Data><Data Name="PowerButtonTimestamp">1</Data></EventData></Event>"#,
    ].iter().map(|xml| parse_event_xml(xml, raw_xml).unwrap()).collect();
    let report = correlate(Evidence {
        events,
        permission_warnings: vec!["System".into()],
        ..Evidence::default()
    });
    SystemSnapshot::new("2026-01-02T00:00:00Z".parse().unwrap(), 14, Some(report))
}

fn render(format: Format, raw_xml: bool) -> String {
    let mut buf = Vec::new();
    output::write(&mut buf, &snapshot(raw_xml), format).unwrap();
    String::from_utf8(buf).unwrap()
}

#[test]
fn table_counts_secondary_tags_without_duplicating_incidents() {
    let table = render(Format::Table, false);
    assert!(table.contains("ForcedPowerOff=1"));
    assert!(table.contains("GpuTdr=1"));
    assert!(table.contains("PermissionDenied=System"));
    assert!(table.lines().take(2).all(|line| line.len() <= 80));
    assert_eq!(
        table.lines().last(),
        Some("2026-01-01T00:00:25Z | ForcedPowerOff | KP41 | drv¦one test")
    );
}

#[test]
fn table_columns_align_across_subseconds_and_stop_names() {
    let mut snapshot = snapshot(false);
    let report = snapshot.events.as_mut().unwrap();
    let mut bsod = report.incidents[0].clone();
    bsod.timestamp_utc -= chrono::TimeDelta::microseconds(1);
    bsod.category = IncidentCategory::Bsod;
    bsod.primary_code = "0x00000116".into();
    bsod.bugcheck_name = Some("VIDEO_TDR_FAILURE".into());
    bsod.device_or_file = Some("a.dmp".into());
    report.incidents.push(bsod);
    let mut out = Vec::new();
    output::write(&mut out, &snapshot, Format::Table).unwrap();
    let table = String::from_utf8(out).unwrap();
    let rows: Vec<_> = table
        .lines()
        .skip_while(|s| !s.starts_with("Timestamp"))
        .collect();
    assert_eq!(rows.len(), 3);
    let separators = |row: &str| row.match_indices('|').map(|(i, _)| i).collect::<Vec<_>>();
    for row in &rows[1..] {
        assert_eq!(separators(rows[0]), separators(row));
    }
    assert!(rows[2].contains("0x00000116 VIDEO_TDR_FAILURE"));
}

#[test]
fn markdown_protects_columns_and_line_breaks() {
    let md = render(Format::Md, false);
    assert!(md.contains("| --- | --- | --- | --- |"));
    assert!(md.ends_with(" | drv\\|one test |\n"));
}

#[test]
fn rendered_cells_strip_unicode_line_breaks_and_directional_overrides() {
    let name = "GPU\u{2028}1\u{2029}\u{202e}exe\u{2069}\u{1b}[31m";
    assert_eq!(output::cell(name, false), "GPU 1  exe  [31m");
    assert_eq!(output::cell(name, true), "GPU 1  exe  \\[31m");
}

#[test]
fn config_errors_identify_the_key_or_position_without_echoing_input() {
    let mut app = AppConfig::default();
    app.sensors.poll_interval_ms = 10;
    assert_eq!(
        config_error(&app.validate().unwrap_err()).to_string(),
        "InvalidConfig=config.toml key=sensors.poll_interval_ms"
    );
    let malformed = toml::from_str::<AppConfig>("[events]\nlookback_days='PRIVATE'").unwrap_err();
    let detail = config_error(&io::Error::new(
        io::ErrorKind::InvalidData,
        malformed.to_string(),
    ))
    .to_string();
    assert!(
        detail.starts_with("InvalidConfig=config.toml line=2 column="),
        "{detail}"
    );
    assert!(!detail.contains("PRIVATE"));
}

#[test]
fn absent_event_report_does_not_become_a_zero_count() {
    let absent = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, None);
    let captured = snapshot(false);
    let zero = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, Some(Default::default()));
    for (a, b, expected) in [
        (&absent, &captured, "— | 1"),
        (&captured, &absent, "1 | —"),
        (&zero, &captured, "0 | 1"),
    ] {
        for format in [Format::Table, Format::Md] {
            let mut out = Vec::new();
            diff::write(&mut out, &diag_core::diff_snapshots(a, b), format).unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(
                text.contains(&format!("ForcedPowerOff | Count | {expected}")),
                "{text}"
            );
        }
    }
}

#[test]
fn json_only_retains_raw_payload_when_selected() {
    for raw in [false, true] {
        let json = render(Format::Json, raw);
        assert_eq!(json.contains("\"raw_xml\""), raw);
        assert_eq!(
            serde_json::from_str::<SystemSnapshot>(&json).unwrap(),
            snapshot(raw)
        );
    }
}

#[test]
fn cli_validates_format_and_lookback() {
    for args in [
        ["events", "--days", "0"],
        ["events", "--days", "-1"],
        ["events", "--format", "xml"],
    ] {
        assert!(Cli::try_parse_from(std::iter::once("diag-cli").chain(args)).is_err());
    }
    let cli = Cli::try_parse_from([
        "diag-cli",
        "events",
        "--days",
        "14",
        "--format",
        "json",
        "--include-raw-xml",
        "--out",
        "scan.json",
    ])
    .unwrap();
    assert!(matches!(
        cli.command,
        Command::Events {
            days: Some(14),
            format: Some(Format::Json),
            include_raw_xml: true,
            out: Some(_)
        }
    ));
}

#[test]
fn diff_consumes_saved_snapshots_relative_to_the_executable() {
    let base = env::current_exe()
        .unwrap()
        .with_file_name(format!("diff-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    fs::write(
        base.join("config.toml"),
        "\u{feff}days = 5\nformat = 'md'\n",
    )
    .unwrap();
    let config = settings(&base).unwrap().events;
    assert_eq!(config.lookback_days, 5);
    assert_eq!(config.format.as_deref(), Some("md"));

    let old = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, None);
    fs::write(base.join("old.json"), serde_json::to_vec(&old).unwrap()).unwrap();
    fs::write(base.join("new.json"), render(Format::Json, false)).unwrap();
    let args = Command::Diff {
        old: "old.json".into(),
        new: "new.json".into(),
        format: Format::Json,
    };
    let mut buf = Vec::new();
    run(args, &base, &mut buf).unwrap();
    for file in ["config.toml", "old.json", "new.json"] {
        fs::remove_file(base.join(file)).unwrap();
    }
    fs::remove_dir(&base).unwrap();
    let diff: diag_model::SnapshotDiff = serde_json::from_slice(&buf).unwrap();
    assert_eq!(diff.by_category_delta[&IncidentCategory::ForcedPowerOff], 1);
    assert_eq!(diff.new_incidents.len(), 1);
}

#[test]
fn reads_windows_redirected_json_and_rejects_invalid_utf16() {
    let path = env::current_exe()
        .unwrap()
        .with_file_name(format!("encoded-{}.json", std::process::id()));
    let mut expected = snapshot(true);
    expected.events.as_mut().unwrap().incidents[0].device_or_file = Some("裝置📁".into());
    let json = serde_json::to_string(&expected).unwrap();
    fs::write(&path, format!("\u{feff}{json}\r\n")).unwrap();
    assert_eq!(read_snapshot(&path).unwrap(), expected);
    let bytes: Vec<_> = format!("\u{feff}{json}\r\n")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(&path, bytes).unwrap();
    assert_eq!(read_snapshot(&path).unwrap(), expected);
    for bad in [b"\xff\xfe\x00".as_slice(), b"\xff\xfe\x00\xd8"] {
        fs::write(&path, bad).unwrap();
        assert!(matches!(read_snapshot(&path), Err(Error::Utf16)));
    }
    expected.schema_version = SCHEMA_VERSION + 1;
    fs::write(&path, serde_json::to_vec(&expected).unwrap()).unwrap();
    assert!(matches!(read_snapshot(&path), Err(Error::Schema(_))));
    fs::remove_file(path).unwrap();
}

#[cfg(windows)]
#[test]
fn phase4_cli_validates_targets_formats_and_limits() {
    let accepts = |args: &str| {
        Cli::try_parse_from(std::iter::once("diag-cli").chain(args.split_whitespace())).is_ok()
    };
    for args in [
        "snapshot --days 14 --format md --save --out report.md",
        "session record --target-pid 9 --interval-ms 100 --duration 1 --format json --compact --save",
        "session record --interval-ms 500 --target-exe sample.exe --no-etw",
        "diff a.json b.json --format table",
        "diff a.json b.json --format md",
    ] {
        assert!(accepts(args), "{args}");
    }
    for args in [
        "session record --target-pid 1 --target-exe demo",
        "session record --target-pid 0",
        "session record --interval-ms 99",
        "session record --interval-ms 501",
        "session record --duration 0",
        "session record --format md",
        "snapshot --days 0",
    ] {
        assert!(!accepts(args), "{args}");
    }
}

#[test]
fn shipped_config_roundtrips_with_all_thresholds() {
    let app: diag_core::AppConfig =
        toml::from_str(include_str!("../../../config.example.toml")).unwrap();
    app.validate().unwrap();
    assert_eq!(app.session, diag_core::SessionSettings::default());
    assert_eq!(app.storage, diag_core::StorageConfig::default());
    assert_eq!(
        toml::from_str::<diag_core::AppConfig>(&toml::to_string(&app).unwrap()).unwrap(),
        app
    );
}

#[test]
fn diff_table_and_markdown_keep_values_in_a_single_cell() {
    let old = SystemSnapshot::new(DateTime::UNIX_EPOCH, 14, None);
    let mut d = diag_core::diff_snapshots(&old, &old);
    d.session_changes = Some(vec![diag_model::HardwareChange {
        target: "row|\nname".into(),
        field: "fps_avg".into(),
        old: serde_json::json!(60),
        new: serde_json::json!(80),
    }]);
    for (format, rows) in [(Format::Table, 2), (Format::Md, 3)] {
        let mut buf = Vec::new();
        diff::write(&mut buf, &d, format).unwrap();
        let text = String::from_utf8(buf).unwrap();
        assert_eq!(text.lines().count(), rows);
        assert!(text.contains("Session") && text.contains("60 | 80"));
    }
}

#[test]
fn elevation_is_explicit_global_and_mutually_exclusive() {
    for (args, expected) in [
        (vec!["diag-cli", "events"], (false, false)),
        (vec!["diag-cli", "events", "--no-elevate"], (false, true)),
        (vec!["diag-cli", "--elevate", "events"], (true, false)),
    ] {
        let cli = Cli::try_parse_from(args).unwrap();
        assert_eq!((cli.elevate, cli.no_elevate), expected);
    }
    assert!(Cli::try_parse_from(["diag-cli", "--elevate", "--no-elevate", "events"]).is_err());
}
