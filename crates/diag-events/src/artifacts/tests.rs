use super::{bugcheck_name, collect, parse};
use crate::Evidence;
use chrono::DateTime;
use std::{fs, io};

const WER: &str = "Version=1\r\nEventType=LiveKernelEvent\r\nEventTime=133485408001234567\r\n\
    Sig[0].Name=代碼\r\nSig[0].Value=141\r\nSig[1].Value=aa\r\nSig[2].Value=01\r\n\
    Sig[3].Value=2\r\nSig[4].Value=ffff\r\nSig[5].Value=10.0.1\r\n";

fn header(code: u32) -> [u8; 0x2000] {
    let mut bytes = [0u8; 0x2000];
    bytes[..8].copy_from_slice(b"PAGEDU64");
    bytes[0x38..0x3c].copy_from_slice(&code.to_le_bytes());
    bytes[0x3c..0x40].fill(0xaa);
    bytes[0x40..0x48].copy_from_slice(&0xfedc_ba98_7654_3210u64.to_le_bytes());
    bytes[0x48..0x50].copy_from_slice(&2u64.to_le_bytes());
    bytes[0x50..0x58].copy_from_slice(&3u64.to_le_bytes());
    bytes[0x58..0x60].copy_from_slice(&u64::MAX.to_le_bytes());
    bytes[0xfa8..0xfb0].copy_from_slice(&133_485_408_001_234_567u64.to_le_bytes());
    bytes
}

#[test]
fn x64_header_skips_alignment_padding_and_keeps_all_parameter_bits() {
    let parsed = parse::dump(&header(0x116)).unwrap();
    assert_eq!(parsed.code, Some(0x116));
    assert_eq!(
        parsed.code.and_then(bugcheck_name),
        Some("VIDEO_TDR_FAILURE")
    );
    assert_eq!(parsed.params, [0xfedc_ba98_7654_3210, 2, 3, u64::MAX]);
    assert_eq!(
        parsed.time,
        DateTime::from_timestamp(1_704_067_200, 123_456_700)
    );
}

#[test]
fn names_use_the_original_dump_namespace() {
    assert_eq!(bugcheck_name(0x124), Some("WHEA_UNCORRECTABLE_ERROR"));
    assert_eq!(
        super::live_dump_name(0x141),
        Some("VIDEO_ENGINE_TIMEOUT_DETECTED")
    );
}

#[test]
fn unknown_bugcheck_retains_code_and_has_no_invented_name() {
    let parsed = parse::dump(&header(0xfeed)).unwrap();
    assert_eq!(parsed.code, Some(0xfeed));
    assert_eq!(parsed.code.and_then(bugcheck_name), None);
}

#[test]
fn invalid_embedded_times_do_not_hide_valid_dump_and_report_data() {
    let modified = DateTime::from_timestamp(1_704_067_200, 0).unwrap();
    for ticks in [0, 1, u64::from_le_bytes(*b"PAGEPAGE"), u64::MAX] {
        let mut bytes = header(0x124);
        bytes[0xfa8..0xfb0].copy_from_slice(&ticks.to_le_bytes());
        let parsed = parse::dump(&bytes).unwrap();
        assert_eq!(parsed.time, None, "ticks={ticks}");
        assert_eq!(parsed.code, Some(0x124));
        let text = format!("EventType=BlueScreen\nEventTime={ticks}\nSig[0].Value=124");
        let report = parse::wer(text.as_bytes(), String::new(), || Some(modified)).unwrap();
        assert_eq!(report.timestamp_utc, modified, "ticks={ticks}");
        assert_eq!(report.code.as_deref(), Some("124"));
    }
}

#[test]
fn corrupt_or_short_dump_is_rejected() {
    let bytes = header(0x124);
    for n in 0..0x60 {
        assert!(parse::dump(&bytes[..n]).is_err());
    }
    for bad in [b"PAGEBAD!", b"BAD!DU64", b"MDMP0000"] {
        let mut corrupt = bytes;
        corrupt[..8].copy_from_slice(bad);
        assert!(parse::dump(&corrupt).is_err());
    }
}

#[test]
fn watchdog_extracts_only_complete_code_tokens() {
    assert_eq!(parse::watchdog_code("WATCHDOG_141.DMP"), Some(0x141));
    assert_eq!(parse::watchdog_code("LKE-0x00000193-1.dmp"), Some(0x193));
    assert_eq!(parse::watchdog_code("WATCHDOG-00000117.dmp"), Some(0x117));
    assert_eq!(parse::watchdog_code("WATCHDOG-20240117-0141.dmp"), None);
}

#[test]
fn utf16le_and_utf8_wer_use_the_same_signature_indices_and_filetime() {
    let mut utf16 = vec![0xff, 0xfe];
    utf16.extend(WER.encode_utf16().flat_map(u16::to_le_bytes));
    let utf8_bom = format!("\u{feff}{WER}");
    for bytes in [&utf16[..], WER.as_bytes(), utf8_bom.as_bytes()] {
        let wer = parse::wer(bytes, "LiveKernelEvent".into(), || None).unwrap();
        assert_eq!(wer.event_type, "LiveKernelEvent");
        assert_eq!(wer.code.as_deref(), Some("141"));
        assert_eq!(
            wer.timestamp_utc,
            "2024-01-01T00:00:00.1234567Z"
                .parse::<DateTime<chrono::Utc>>()
                .unwrap()
        );
        for (index, value) in ["aa", "01", "2", "ffff", "10.0.1"].iter().enumerate() {
            assert_eq!(&wer.params[&format!("P{}", index + 1)], value);
        }
    }
}

#[test]
fn malformed_wer_is_rejected_and_missing_time_uses_modification_time() {
    for bytes in [
        b"\xff\xfe\x00".as_slice(),
        b"\xff\xfe\x00\xd8",
        b"\x80",
        b"EventType=LiveKernelEvent\0junk\nSig[0].Value=141",
        b"Sig[0]=141",
    ] {
        assert!(parse::wer(bytes, String::new(), || Some(DateTime::UNIX_EPOCH)).is_err());
    }
    let wer = parse::wer(b"EventType=BlueScreen\nSig[0]=3b", String::new(), || {
        Some(DateTime::UNIX_EPOCH)
    })
    .unwrap();
    assert_eq!(wer.timestamp_utc, DateTime::UNIX_EPOCH);
    assert_eq!(wer.code.as_deref(), Some("3b"));
}

#[test]
fn malformed_duplicates_do_not_replace_valid_wer_fields() {
    let bytes = b"EventType=BlueScreen\nEventTime=2024-01-01T01:00:00+01:00\nEventTime=invalid\n\
                  Sig[0].Value=116\nSig[+0].Value=999\0";
    let wer = parse::wer(bytes, String::new(), || None).unwrap();
    assert_eq!(
        wer.timestamp_utc,
        DateTime::from_timestamp(1_704_067_200, 0).unwrap()
    );
    assert_eq!(wer.code.as_deref(), Some("116"));
    let missing = parse::wer(
        b"EventType=BlueScreen\nEventTime=invalid",
        String::new(),
        || None,
    );
    assert_eq!(missing, Err("MissingEventTime"));
}

#[test]
fn scan_filters_sources_and_prefers_embedded_time_for_copied_files() -> io::Result<()> {
    let root = std::env::current_exe()?.with_file_name(format!("artifacts-{}", std::process::id()));
    fs::create_dir(&root)?;
    for dir in [
        "Minidump",
        "LiveKernelReports/WATCHDOG/extra",
        "Microsoft/Windows/WER/ReportArchive/Kernel_LiveKernelEvent_141",
        "Microsoft/Windows/WER/ReportArchive/AppCrash",
    ] {
        fs::create_dir_all(root.join(dir))?;
    }
    fs::write(root.join("Minidump/one.DMP"), header(0x9f))?;
    fs::write(root.join("Minidump/other.log"), header(0x116))?;
    fs::write(
        root.join("LiveKernelReports/WATCHDOG/extra/watchdog-117.dmp"),
        b"MDMP",
    )?;
    for archive in ["Kernel_LiveKernelEvent_141", "AppCrash"] {
        fs::write(
            root.join("Microsoft/Windows/WER/ReportArchive")
                .join(archive)
                .join("Report.wer"),
            WER,
        )?;
    }
    let mut data = Evidence::default();
    let when = DateTime::from_timestamp(1_704_067_200, 123_456_700).unwrap();
    collect(&root, &root, when, when, &mut data);
    let mut all = Evidence::default();
    collect(
        &root,
        &root,
        DateTime::UNIX_EPOCH,
        DateTime::<chrono::Utc>::MAX_UTC,
        &mut all,
    );
    fs::remove_dir_all(&root)?;
    assert!(data.collection_errors.is_empty());
    assert_eq!(data.dumps.len(), 1);
    assert_eq!(data.dumps[0].file_size_bytes, 0x2000);
    assert_eq!(data.wer.len(), 1);
    assert!(data.live_dumps.is_empty());
    assert_eq!(all.live_dumps.len(), 1);
    assert_eq!(all.live_dumps[0].bugcheck_code, Some(0x117));
    assert!(all.live_dumps[0].parse_error.is_some());
    Ok(())
}

#[test]
fn scan_falls_back_to_mtime_and_skips_oversized_reports() -> io::Result<()> {
    let root = std::env::current_exe()?.with_file_name(format!("fallback-{}", std::process::id()));
    fs::create_dir(&root)?;
    fs::create_dir(root.join("Minidump"))?;
    let dump = root.join("Minidump/fault.dmp");
    let mut bytes = header(0x9f);
    bytes[0xfa8..0xfb0].copy_from_slice(b"PAGEPAGE");
    fs::write(&dump, bytes)?;
    let modified = DateTime::from(dump.metadata()?.modified()?);
    let archives = root.join("Microsoft/Windows/WER/ReportArchive");
    fs::create_dir_all(archives.join("BlueScreen_oversized"))?;
    fs::File::create(archives.join("BlueScreen_oversized/Report.wer"))?
        .set_len(4 * 1024 * 1024 + 1)?;
    fs::create_dir(archives.join("BlueScreen_valid"))?;
    let wer = archives.join("BlueScreen_valid/Report.wer");
    fs::write(&wer, b"EventType=BlueScreen\nSig[0]=9f\nEventTime=0")?;
    let wer_modified = DateTime::from(wer.metadata()?.modified()?);
    let mut data = Evidence::default();
    collect(
        &root,
        &root,
        modified.min(wer_modified),
        modified.max(wer_modified),
        &mut data,
    );
    fs::remove_dir_all(&root)?;
    assert_eq!(data.dumps.len(), 1);
    assert_eq!(data.dumps[0].timestamp_utc, modified);
    assert_eq!(data.dumps[0].bugcheck_code, Some(0x9f));
    assert_eq!(data.wer.len(), 1);
    assert_eq!(data.wer[0].timestamp_utc, wer_modified);
    assert_eq!(
        data.wer[0].file_path.as_deref().map(std::path::Path::new),
        Some(wer.as_path())
    );
    assert_eq!(data.collection_errors.len(), 1);
    assert!(data.collection_errors[0].ends_with("Report.wer=WerTooLarge"));
    Ok(())
}

#[test]
fn watchdog_and_wer_correlate_with_power_loss_without_creating_a_bsod() -> io::Result<()> {
    let root = std::env::current_exe()?.with_file_name(format!("combined-{}", std::process::id()));
    let watchdog = root.join("LiveKernelReports/WATCHDOG/subdir");
    let archive = root.join("Microsoft/Windows/WER/ReportArchive/LiveKernelEvent_141");
    fs::create_dir(&root)?;
    fs::create_dir_all(&watchdog)?;
    fs::create_dir_all(&archive)?;
    fs::write(watchdog.join("WATCHDOG-20240101-0000.dmp"), header(0x141))?;
    let mut utf16 = vec![0xff, 0xfe];
    utf16.extend(WER.encode_utf16().flat_map(u16::to_le_bytes));
    fs::write(archive.join("Report.wer"), utf16)?;

    let event = crate::parse_event_xml(
        r#"<Event><System><Provider Name="Microsoft-Windows-Kernel-Power"/>
        <EventID>41</EventID><Level>1</Level><TimeCreated SystemTime="2024-01-01T00:01:00.1234567Z"/>
        </System><EventData><Data Name="BugcheckCode">0</Data>
        <Data Name="PowerButtonTimestamp">0</Data></EventData></Event>"#,
        false,
    ).unwrap();
    let until = event.timestamp_utc;
    let mut data = Evidence {
        events: vec![event],
        ..Evidence::default()
    };
    collect(
        &root,
        &root,
        until - chrono::TimeDelta::days(14),
        until,
        &mut data,
    );
    fs::remove_dir_all(&root)?;
    let report = crate::correlate(data);
    assert_eq!(report.incidents.len(), 1);
    let incident = &report.incidents[0];
    assert_eq!(
        incident.category,
        diag_model::IncidentCategory::PowerDropGpuTimeout
    );
    assert_eq!(incident.related_dumps.len(), 1);
    assert_eq!(incident.related_dumps[0].bugcheck_code, Some(0x141));
    assert_eq!(incident.related_wer.len(), 1);
    assert_eq!(incident.related_wer[0].code.as_deref(), Some("141"));
    Ok(())
}
