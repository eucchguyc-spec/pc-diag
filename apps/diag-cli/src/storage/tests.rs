use super::*;
use crate::{Cli, Command};
use clap::Parser;
use diag_model::{AtaSmartData, DriveMediaKind, DriveStorageReport, PcieLinkInfo};

fn parse(args: &[&str]) -> Result<Action, clap::Error> {
    let cli = Cli::try_parse_from(
        ["diag-cli", "storage"]
            .into_iter()
            .chain(args.iter().copied()),
    )?;
    let Command::Storage { action } = cli.command else {
        panic!("storage subcommand")
    };
    Ok(action)
}

#[test]
fn benchmark_cli_defaults_to_raw_and_writes_require_an_explicit_mount() {
    use diag_model::{BenchMode, BenchProfileKind};
    let Action::Bench(raw) = parse(&["bench", "--drive", "0"]).unwrap() else {
        panic!()
    };
    let c = raw.config().unwrap();
    assert_eq!(c.mode, BenchMode::ReadOnlyRaw);
    assert_eq!(
        (c.passes, c.test_size_mib, c.profiles().len()),
        (5, 1024, 4)
    );
    assert!(parse(&["bench", "--drive", "0", "--mode", "rw"]).is_err());
    let Action::Bench(rw) = parse(&[
        "bench",
        "--drive",
        "2",
        "--mode",
        "rw",
        "--volume",
        r"C:\",
        "--passes",
        "3",
        "--size-mib",
        "256",
        "--profile",
        "rnd4kq32t16",
        "--format",
        "json",
    ])
    .unwrap() else {
        panic!()
    };
    let c = rw.config().unwrap();
    assert_eq!(c.mode, BenchMode::ReadWrite);
    assert_eq!(c.profiles(), [BenchProfileKind::Rnd4KQ32T16]);
    assert_eq!(c.drive_index, 2);
    assert!(matches!(rw.format, Format::Json));
    for pair in [
        ["--size-mib", "1"],
        ["--passes", "0"],
        ["--profile", "seq1mq1t1"],
        ["--volume", "D:"],
    ] {
        let Action::Bench(b) = parse(&["bench", "--drive", "1", pair[0], pair[1]]).unwrap() else {
            panic!()
        };
        assert!(b.config().is_err());
    }
    let Action::Bench(real) = parse(&[
        "bench",
        "--drive",
        "0",
        "--preset",
        "realworld",
        "--profile",
        "seq1mq1t1",
    ])
    .unwrap() else {
        panic!()
    };
    assert_eq!(
        real.config().unwrap().profiles(),
        [BenchProfileKind::Seq1MQ1T1]
    );
}

#[test]
fn benchmark_table_reports_decimal_units_and_absent_writes() {
    use diag_model::{BenchMetric, BenchProfileResult, DriveBenchmarkReport};
    let report = DriveBenchmarkReport {
        profiles: vec![BenchProfileResult {
            read: Some(BenchMetric {
                mb_per_sec: 4096.,
                iops: 1e6,
                latency_avg_us: 0.86,
                ..Default::default()
            }),
            actual_threads: 1,
            ..Default::default()
        }],
        start_temp_c: Some(39),
        peak_temp_c: Some(45),
        ..Default::default()
    };
    let mut out = vec![];
    bench::table(&mut out, &report).unwrap();
    let s = String::from_utf8(out).unwrap();
    assert!(s.contains("4096.00 (1000000 / 0.86)"));
    assert!(
        s.lines()
            .any(|line| line.starts_with("SEQ1M Q8T1") && line.ends_with('—'))
    );
    assert!(s.contains("Temp: 39 -> 45 °C") && s.contains("PCIe Link: —"));
}

#[test]
fn selftest_requires_explicit_start_and_poll_does_not_imply_start() {
    for args in [
        &["selftest", "--drive", "2"][..],
        &["selftest", "--poll", "--drive", "2"],
    ] {
        assert!(matches!(
            parse(args).unwrap(),
            Action::Selftest {
                drive: 2,
                start: false,
                ..
            }
        ));
    }
    assert!(matches!(
        parse(&["selftest", "--drive", "3", "--start", "--poll"]).unwrap(),
        Action::Selftest {
            drive: 3,
            start: true,
            poll: true,
            ..
        }
    ));
    assert!(parse(&["smart", "--drive", "2", "--start"]).is_err());
    assert!(parse(&["list", "--start"]).is_err());
}

#[test]
fn status_reuses_inspection_but_start_always_checks_the_live_device() {
    let cached = SelfTestRecord {
        supported: true,
        last_status: "NoResult".into(),
        log_readable: Some(true),
        ..Default::default()
    };
    let status = resolve_test(Some(cached.clone()), false, |_| panic!("duplicate read")).unwrap();
    assert_eq!(status, cached);
    let status = resolve_test(None, false, |start| {
        assert!(!start);
        Ok(cached.clone())
    })
    .unwrap();
    assert_eq!(status, cached);
    let err = resolve_test(Some(cached), true, |start| {
        assert!(start);
        Err(io::Error::from_raw_os_error(5))
    });
    assert!(matches!(err, Err(Error::Io(e)) if e.raw_os_error() == Some(5)));
}

#[test]
fn selftest_start_preserves_both_log_failures_in_json() {
    let detail = "NVMe:06:Device:Win32:1,NVMe:06:Adapter:AccessDenied:Win32:5";
    let error = resolve_test(None, true, |start| {
        assert!(start);
        Err(io::Error::other(detail))
    })
    .unwrap_err();
    assert_eq!(error_json(&error), serde_json::json!({"error": detail}));
    let denied = storage_error(io::Error::from_raw_os_error(5));
    assert_eq!(error_json(&denied)["os_code"], 5);
    for untrusted in ["C:/disk", "NVMe:06:Device:Bad\nOther", "foo:bar"] {
        assert!(matches!(
            storage_error(io::Error::other(untrusted)),
            Error::Io(_)
        ));
    }
}

#[test]
fn nvme_table_keeps_controller_support_separate_from_log_access() {
    let mut test = SelfTestRecord {
        supported: true,
        last_status: "NoResult".into(),
        nvme_oacs: Some(0x17),
        log_readable: Some(true),
        source: Some("NVMe:06".into()),
        ..Default::default()
    };
    let mut out = Vec::new();
    display::self_test(&mut out, &test).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Supported=true"));
    assert!(text.contains("OACS=0x0017"));
    assert!(text.contains("LogReadable=true"));
    assert!(text.contains("Source=NVMe:06"));
    assert!(text.contains("LastStatus=NoResult"));

    test.log_readable = Some(false);
    test.last_status = "LogUnavailable".into();
    test.error = Some("NVMe:06:Win32:1".into());
    let mut out = Vec::new();
    display::self_test(&mut out, &test).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Supported=true"));
    assert!(text.contains("LogReadable=false"));
    assert!(text.contains("Error=NVMe:06:Win32:1"));
    assert!(!text.contains("Unsupported"));
}

#[test]
fn inventory_shows_current_test_before_last_result_and_ata_sources_in_details() {
    let mut drive = DriveStorageReport {
        media_kind: DriveMediaKind::Hdd,
        ata_smart: Some(AtaSmartData {
            source: Some("SMART_RCV_DRIVE_DATA_EX".into()),
            threshold_source: Some("ATA_PASS_THROUGH".into()),
            ..Default::default()
        }),
        self_test: Some(SelfTestRecord {
            supported: true,
            last_status: "NoResult".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    display::details(&mut out, &drive).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.lines().next().unwrap().contains("SelfTest"));
    assert!(text.lines().nth(1).unwrap().contains("NoResult"));
    assert!(text.contains("SmartSource=SMART_RCV_DRIVE_DATA_EX"));
    assert!(text.contains("ThresholdSource=ATA_PASS_THROUGH"));
    drive.self_test.as_mut().unwrap().in_progress = true;
    let mut out = Vec::new();
    display::list(&mut out, &[drive]).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("InProgress"));
    assert!(!text.contains("NoResult"));
}

#[test]
fn scan_validates_index_temperature_and_mode_before_open() {
    let good = [
        "scan",
        "--drive",
        "1",
        "--mode",
        "allocated",
        "--temp-limit",
        "65",
        "--resume",
        "--format",
        "json",
    ];
    assert!(matches!(
        parse(&good).unwrap(),
        Action::Scan {
            drive: 1,
            mode: Mode::Allocated,
            resume: true,
            temp_limit: Some(65),
            format: Format::Json
        }
    ));
    for (position, value) in [
        (2, "-1"),
        (2, r"\\.\PhysicalDrive1"),
        (4, "erase"),
        (6, "0"),
        (6, "126"),
        (9, "md"),
    ] {
        let mut args = good;
        args[position] = value;
        assert!(parse(&args).is_err(), "{value}");
    }
}

#[test]
fn storage_config_is_optional_and_selected_by_media() {
    let settings: diag_core::AppConfig =
        toml::from_str("[storage]\nnvme_temp_limit=68\nhdd_temp_limit=52").unwrap();
    assert_eq!(settings.storage.limit(DriveMediaKind::Nvme), 68);
    assert_eq!(settings.storage.limit(DriveMediaKind::Hdd), 52);
    assert_eq!(settings.storage.limit(DriveMediaKind::SataSsd), 60);
    assert_eq!(diag_storage::temperature_limit(DriveMediaKind::SataSsd), 60);
}

#[test]
fn table_does_not_hide_unknown_attributes_or_merge_crc_and_media_errors() {
    let mut report = DriveStorageReport {
        device_index: 12,
        model: "Device|A\nB".into(),
        media_kind: DriveMediaKind::Hdd,
        ata_smart: Some(AtaSmartData {
            udma_crc_errors: Some(4),
            ..Default::default()
        }),
        ..Default::default()
    };
    diag_storage::health::evaluate(&mut report);
    let mut out = Vec::new();
    display::list(&mut out, &[report]).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.lines().count(), 3);
    assert!(text.contains("Health:IncompleteSmart"));
    assert!(text.contains("Device¦A B"));
    assert!(text.contains("05=- C5=- C6=- C7=4"));
    assert!(text.contains("InterfaceLink"));
    assert!(!text.contains("MediaHealth"));
}

#[test]
fn table_distinguishes_current_and_maximum_pcie_link() {
    let d = DriveStorageReport {
        media_kind: DriveMediaKind::Nvme,
        pcie_link: Some(PcieLinkInfo {
            current_gen: Some(3),
            current_width: Some(2),
            max_gen: Some(4),
            max_width: Some(4),
            is_downgraded: true,
        }),
        ..Default::default()
    };
    let mut out = Vec::new();
    display::details(&mut out, &d).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("Gen3x2/Gen4x4"));
}

#[test]
fn nvme_errors_remain_visible_when_health_page_cannot_be_read() {
    let d = DriveStorageReport {
        media_kind: DriveMediaKind::Nvme,
        nvme_error_log: vec![diag_model::NvmeErrorEntry {
            error_count: 40,
            status: 0x101,
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut out = Vec::new();
    display::details(&mut out, &d).unwrap();
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("40 | 0 | 0 | 0x0101")
    );
}
