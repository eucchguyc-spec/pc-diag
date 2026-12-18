use super::*;

fn parse(xml: &str) -> io::Result<ImportedMemtest86Report> {
    parse_memtest86_xml(xml.as_bytes(), r"D:\sample\report.xml")
}

#[test]
fn structured_test_result_preserves_global_and_per_row_scopes() {
    let data = r#"<?xml version="1.0" encoding="UTF-8"?>
<Message><Header><MessageType>TestResult</MessageType><AppName>MemTest86 Pro</AppName>
<AppVersion>12.0</AppVersion></Header><SystemInfo><BIOS><Version>99</Version></BIOS>
<DIMM><DeviceLocator>DIMM_A1</DeviceLocator></DIMM></SystemInfo>
<Results><TestResult>FAIL</TestResult><PassesCompleted>2</PassesCompleted><NumErrors>9</NumErrors>
<NumCorrECCErrors>2</NumCorrECCErrors><NumUncorrECCErrors>1</NumUncorrECCErrors>
<ErrorBits>0x0000000000010020</ErrorBits><MinErrorAddr>0x20000</MinErrorAddr>
<MaxErrorAddr>0x20080</MaxErrorAddr>
<AllTests><Test><TestNo>15</TestNo><NumErrors>3</NumErrors></Test>
<Test id="16" errors="0"/><TestResult><TestNumber>18</TestNumber><ErrorCount>6</ErrorCount></TestResult>
</AllTests>
<Modules><DIMM slot="A2" errors="9"/><DIMM slot="B2" errors="0"/></Modules>
<ErrorLog><Error pass="1" test="15" cpu="4" address="0x20000" expected="0x0" actual="0x20"/>
<Error><Pass>2</Pass><Test>18</Test><CPU>1</CPU><Address>0x20080</Address></Error></ErrorLog>
</Results></Message>"#;
    let report = parse(data).unwrap();
    assert_eq!(report.source_filename, "report.xml");
    assert_eq!(report.tool_version.as_deref(), Some("12.0"));
    assert_eq!(report.edition.as_deref(), Some("Pro"));
    assert_eq!(report.result_status.as_deref(), Some("FAIL"));
    assert_eq!(report.passes_completed, Some(2));
    assert_eq!(report.total_errors, Some(9));
    assert_eq!(
        (report.ecc_corrected, report.ecc_uncorrected),
        (Some(2), Some(1))
    );
    assert_eq!(report.lowest_error_addr.as_deref(), Some("0x20000"));
    assert_eq!(report.highest_error_addr.as_deref(), Some("0x20080"));
    assert_eq!(
        report.bits_in_error_mask_hex.as_deref(),
        Some("0x0000000000010020")
    );
    assert_eq!(report.per_test_errors["15"], 3);
    assert_eq!(report.per_test_errors["16"], 0);
    assert_eq!(report.per_test_errors["18"], 6);
    assert_eq!(report.failing_dimms, ["A2"]);
    assert_eq!(report.recent_error_samples.len(), 2);
    assert!(report.recent_error_samples[1].contains("Pass 2 · Test 18"));
}

#[test]
fn namespace_attributes_bom_utf16_and_builtin_entities() {
    let xml = r#"<?xml version="1.0" encoding="utf-16"?><p:MemTest86Report xmlns:p="urn:report" version="12.0" Edition="Free">
<Summary Result="INCOMPLETE FAIL" Passes="2/4" TotalErrors="3"/>
<ECC corrected="2" uncorrected="1"/>
<FailingDIMMs><DIMM>通道 &#65; &amp; B</DIMM></FailingDIMMs>
<RecentErrorSamples><ErrorSample><![CDATA[<script>]]></ErrorSample></RecentErrorSamples></p:MemTest86Report>"#;
    let bytes: Vec<_> = std::iter::once(0xfeff)
        .chain(xml.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let report = parse_memtest86_xml(&bytes, "memory.xml").unwrap();
    assert_eq!(report.passes_completed, Some(2));
    assert_eq!(report.total_errors, Some(3));
    assert_eq!(report.result_status.as_deref(), Some("INCOMPLETE FAIL"));
    assert_eq!(report.tool_version.as_deref(), Some("12.0"));
    assert_eq!(
        (report.ecc_corrected, report.ecc_uncorrected),
        (Some(2), Some(1))
    );
    assert_eq!(report.failing_dimms, ["通道 A & B"]);
    assert_eq!(report.recent_error_samples, ["<script>"]);
}

#[test]
fn older_missing_fields_never_imply_pass_or_zero() {
    let legacy = parse(r#"<MemTest86 version="9"><Result>PASS</Result></MemTest86>"#).unwrap();
    assert_eq!(legacy.result_status.as_deref(), Some("PASS"));
    assert!(legacy.total_errors.is_none() && legacy.ecc_corrected.is_none());
    let blank = parse("<MemTest86/>").unwrap();
    assert_eq!(blank.result_status, None);
    assert!(blank.per_test_errors.is_empty());
    let missing =
        parse(r#"<TestResult><Tests><Test id="5"><Errors>4</Errors></Test></Tests></TestResult>"#)
            .unwrap();
    assert!(missing.total_errors.is_none());
    assert_eq!(missing.per_test_errors["5"], 4);
}

#[test]
fn malformed_dtd_and_external_references_fail_closed() {
    for bad in [
        "",
        "<TestResult>",
        "<TestResult></Test>",
        "<TestResult/><TestResult/>",
        "<MemTest86/>oops",
        "<MemTest86><A foo='1' foo='2'/></MemTest86>",
        "<MemTest86 first='1'second='2'/>",
        "<?xml version='1.0'encoding='UTF-8'?><MemTest86/>",
        "<MemTest86>foo\u{0}bar</MemTest86>",
        "<MemTest86>&#0;</MemTest86>",
        "<MemTest86>&unknown;</MemTest86>",
        "<MemTest86>&x</MemTest86>",
        "<!DOCTYPE MemTest86><MemTest86/>",
        r#"<!DOCTYPE MemTest86 [<!ENTITY x SYSTEM 'file:///test'>]><MemTest86>&x;</MemTest86>"#,
        "<MemTest86 version='&unknown;'/>",
        "<MemTest86><1bad/></MemTest86>",
        "<html><p>PASS</p></html>",
        "<Message><AppName>MemTest86</AppName><MessageType>Status</MessageType></Message>",
        "<TestResult><AppName>Other Tool</AppName></TestResult>",
        "<?xml version='1.0' encoding='bad'?><MemTest86/>",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    assert!(parse_memtest86_xml(b"<MemTest86>\xff</MemTest86>", "").is_err());
    assert!(parse_memtest86_xml(&[0xff, 0xfe, 0x30], "").is_err());
}

#[test]
fn v12_distinguishes_error_totals_from_truncated_logs_and_configuration() {
    let xml = r#"<MemTest86Report>
    <Summary><TotalErrors>120</TotalErrors><PassesCompleted>2</PassesCompleted></Summary>
    <Settings><Passes>4</Passes></Settings>
    <Errors count="1"><Error address="0xDEAD" dimm="A2"/></Errors>
    <ErrorLog><Entry><Test>17</Test><Pass>2</Pass><Address>0xCAFE</Address></Entry></ErrorLog>
    <FailingDIMMs><DIMM>-1</DIMM></FailingDIMMs>
    </MemTest86Report>"#;
    let r = parse(xml).unwrap();
    assert_eq!(r.total_errors, Some(120));
    assert_eq!(r.passes_completed, Some(2));
    assert_eq!(r.recent_error_samples.len(), 2);
    assert_eq!(r.failing_dimms, ["A2"]);
}

#[test]
fn byte_depth_attribute_and_history_limits() {
    assert!(parse_memtest86_xml(&vec![b' '; XML_LIMIT + 1], "large.xml").is_err());
    let nested = format!(
        "<MemTest86>{}{}</MemTest86>",
        "<a>".repeat(80),
        "</a>".repeat(80)
    );
    assert!(parse(&nested).is_err());
    let attrs = (0..100).map(|n| format!(" a{n}='x'")).collect::<String>();
    assert!(parse(&format!("<MemTest86{attrs}/>")).is_err());
    let rows = (0..105)
        .map(|n| format!("<Error>Sample {n}</Error>"))
        .collect::<String>();
    let report = parse(&format!("<MemTest86>{rows}</MemTest86>")).unwrap();
    assert_eq!(report.recent_error_samples.len(), 100);
    assert_eq!(report.recent_error_samples[0], "Sample 5");
}
