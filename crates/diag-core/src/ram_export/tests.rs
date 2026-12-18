use super::*;
use diag_model::{
    ErrorReReadClass, RamErrorSample, RamTestResult, SmbiosMemorySnapshot, SmbiosMemoryStickInfo,
    ThermalWarningEvent,
};
use quick_xml::{Reader, events::Event};
use std::fs;

fn fixture() -> RamTestReport {
    let payload = "<script>bad('\"&')</script>\0";
    RamTestReport {
        result: RamTestResult::Fail,
        allocated_mib: 16,
        passes_completed: 1,
        total_errors: 1,
        bits_in_error_mask_hex: "0x0000000000010020".into(),
        flip_0_to_1_count: 1,
        flip_1_to_0_count: 1,
        byte_lane_error_counts: [1, 0, 1, 0, 0, 0, 0, 0],
        bit_error_counts: std::array::from_fn(|i| u64::from(i == 5 || i == 16)),
        allocation_mode: payload.to_owned(),
        write_primitive_used: payload.to_owned(),
        flush_primitive_used: payload.to_owned(),
        core_types: vec![payload.into()],
        smbios_snapshot: Some(SmbiosMemorySnapshot {
            total_capacity_mib: Some(16384),
            slot_count: 2,
            sticks: vec![
                SmbiosMemoryStickInfo {
                    device_locator: Some(payload.into()),
                    part_number: Some(payload.into()),
                    configured_voltage_mv: Some(1350),
                    configured_speed_mts: Some(6000),
                    manufacturer: Some(payload.into()),
                    capacity_mib: Some(16384),
                    populated: true,
                },
                SmbiosMemoryStickInfo::default(),
            ],
        }),
        per_pattern_stats: vec![
            PatternStat {
                pattern_id: RamPatternId::CacheCoherencyContention,
                note: payload.into(),
                ..Default::default()
            },
            PatternStat {
                pattern_id: RamPatternId::RowHammerBestEffort,
                ..Default::default()
            },
        ],
        error_samples: vec![RamErrorSample {
            expected_hex: payload.into(),
            actual_hex: payload.into(),
            reread_hex: Some(payload.into()),
            reread_class: ErrorReReadClass::TransientOrReadError,
            ..Default::default()
        }],
        thermal_warnings: vec![ThermalWarningEvent {
            message: payload.into(),
            sensor_name: payload.into(),
            temp_c: 95.,
            ..Default::default()
        }],
        latest_temperatures: [(payload.to_owned(), 95.)].into(),
        watchdog_events: vec![payload.into()],
        warnings: vec![payload.into()],
        ..Default::default()
    }
}

#[test]
fn html_and_xml_escape_strings_from_every_report_section() {
    let report = fixture();
    let mut html = Vec::new();
    let mut xml = Vec::new();
    super::html::render(&mut html, &report).unwrap();
    super::xml::render(&mut xml, &report).unwrap();
    let html = String::from_utf8(html).unwrap();
    let xml = String::from_utf8(xml).unwrap();
    for page in [&html, &xml] {
        assert!(!page.contains("<script>") && !page.contains('\0'));
        assert!(page.contains("&lt;script&gt;bad(&#39;&quot;&amp;&#39;)&lt;/script&gt;"));
        for needle in [
            "FAIL",
            "0x0000000000010020",
            "TransientOrReadError",
            "DDR5 On-Die ECC",
            "6000",
            "1350",
            CACHED,
            HAMMER,
        ] {
            assert!(page.contains(needle), "missing {needle}");
        }
    }
    assert!(html.contains("@media print") && html.contains("default-src 'none'"));
    assert!(!html.contains("src=\"http") && !html.contains("href="));
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    assert_eq!(xml.matches("<ByteLane ").count(), 8);
    assert_eq!(xml.matches("<Bit ").count(), 64);
    let mut reader = Reader::from_str(&xml);
    reader.config_mut().enable_all_checks(true);
    loop {
        if matches!(reader.read_event().unwrap(), Event::Eof) {
            break;
        }
    }
    assert!(crate::memtest86_import::parse_memtest86_xml(xml.as_bytes(), "native.xml").is_err());
}

#[test]
fn portable_reports_replace_in_place_and_reject_unsafe_destinations() {
    let base = PortablePaths::current().unwrap();
    let stem = format!("ram-qa-{}", std::process::id());
    let xml = base.base().join(format!("{stem}.xml"));
    let html = base.base().join(format!("{stem}.html"));
    let mut r = fixture();
    export_ram_report_xml(&r, &xml).unwrap();
    export_ram_report_html(&r, &html).unwrap();
    assert!(
        fs::read_to_string(&xml)
            .unwrap()
            .contains("<Result>FAIL</Result>")
    );
    r = RamTestReport {
        result: RamTestResult::Pass,
        ..Default::default()
    };
    export_ram_report_xml(&r, &xml).unwrap();
    export_ram_report_html(&r, &html).unwrap();
    assert!(
        fs::read_to_string(&xml)
            .unwrap()
            .contains("<Result>PASS</Result>")
    );
    assert!(
        fs::read_to_string(&html)
            .unwrap()
            .contains(">PASS</strong>")
    );
    fs::remove_file(xml).unwrap();
    fs::remove_file(html).unwrap();
    assert!(export_ram_report_html(&r, Path::new("../bad.html")).is_err());
    assert!(export_ram_report_xml(&r, Path::new("config.toml")).is_err());
}
