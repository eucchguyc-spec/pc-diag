use super::*;

fn event(provider: &str, id: u32, level: u8, data: &str) -> String {
    format!(
        r#"<Event xmlns="http://schemas.microsoft.com/win/2004/08/events/event">
          <System><Provider Name="{provider}"/><EventID Qualifiers="0">{id}</EventID>
          <Level>{level}</Level><TimeCreated SystemTime="2026-12-10T11:13:14.1234567+08:00"/>
          <EventRecordID>98765</EventRecordID><Channel>System</Channel></System>
          <EventData>{data}</EventData></Event>"#
    )
}

#[test]
fn every_provider_has_a_bounded_xpath_in_the_system_query() {
    let query = system_query(14);
    assert_eq!(
        query
            .matches("timediff(@SystemTime) &lt;= 1209600000")
            .count(),
        SOURCES.len()
    );
    for (provider, _) in SOURCES {
        assert!(query.contains(&format!("Provider[@Name='{provider}']")));
    }
    assert!(query.contains("(Level=2 or Level=3)"));
    assert!(query.contains("Provider[@Name='Disk']"));
    assert!(system_query(90).contains("7776000000"));
    assert!(!query.contains("10016"));
}

#[test]
fn selectors_reject_noise_and_wrong_provider_or_level() {
    for (provider, id, level) in [
        ("Microsoft-Windows-DistributedCOM", 10016, 3),
        ("Perflib", 1001, 2),
        ("disk", 41, 1),
        ("nvlddmkm", 15, 2),
        ("amdwddmg", 99, 4),
        ("amdwddmg", 99, 1),
    ] {
        assert!(matches!(
            parse_event_xml(&event(provider, id, level, ""), false),
            Err(EventXmlError::NotWhitelisted)
        ));
    }
    for (provider, id, level) in [("amdwddmg", 99, 2), ("amdwddmg", 20, 3), ("nvlddmkm", 0, 4)] {
        assert!(parse_event_xml(&event(provider, id, level, ""), false).is_ok());
    }
}

#[test]
fn kernel_power_preserves_utc_subseconds_record_id_and_optional_xml() {
    let xml = event(
        "Microsoft-Windows-Kernel-Power",
        41,
        1,
        "<Data Name='BugcheckCode'>278</Data><Data Name='PowerButtonTimestamp'>0</Data>\
         <Data Name='SleepInProgress'>1</Data>",
    );
    let record = parse_event_xml(&xml, true).unwrap();
    assert_eq!(
        record.timestamp_utc.to_rfc3339(),
        "2026-12-10T03:13:14.123456700+00:00"
    );
    assert_eq!(record.level, 1);
    assert_eq!(record.fields["BugcheckCode"], "278");
    assert_eq!(record.fields["PowerButtonTimestamp"], "0");
    assert_eq!(record.fields["SleepInProgress"], "1");
    assert_eq!(record.fields["EventRecordID"], "98765");
    assert_eq!(record.channel.as_deref(), Some("System"));
    assert_eq!(record.event_record_id, Some(98765));
    assert_eq!(record.raw_xml.as_ref(), Some(&xml));
    assert!(parse_event_xml(&xml, false).unwrap().raw_xml.is_none());
}

#[test]
fn only_the_system_header_supplies_native_coordinates() {
    let xml = event(
        "disk",
        153,
        3,
        "<Data Name='EventRecordID'>99</Data><Data Name='Channel'>System</Data>",
    );
    let header = "<EventRecordID>98765</EventRecordID><Channel>System</Channel>";
    for (new_header, channel, id) in [
        ("", None, None),
        ("<Channel>Application</Channel>", Some("Application"), None),
        ("<Channel/><EventRecordID>0</EventRecordID>", None, Some(0)),
        ("<EventRecordID>-1</EventRecordID>", None, None),
        (
            "<EventRecordID>18446744073709551616</EventRecordID>",
            None,
            None,
        ),
        (
            "<EventRecordID>18446744073709551615</EventRecordID><Channel>Setup</Channel>",
            Some("Setup"),
            Some(u64::MAX),
        ),
    ] {
        let record = decode_channel_xml(&xml.replace(header, new_header)).unwrap();
        assert_eq!(
            (record.channel.as_deref(), record.event_record_id),
            (channel, id)
        );
        assert!(record.raw_xml.is_none());
    }
}

#[test]
fn wer_1001_decodes_packed_bugcheck_and_escaped_dump_path() {
    let xml = event(
        "Microsoft-Windows-WER-SystemErrorReporting",
        1001,
        2,
        r#"<Data Name="param1">0x00000116 (0x1, 0x2, 0x3, 0xffffabcd)</Data>
           <Data Name="param2">C:\a&amp;b\file.dmp</Data><Data Name="param3">{id}</Data>"#,
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    assert_eq!(fields["BugcheckCode"], "0x00000116");
    assert_eq!(fields["Parameter1"], "0x1");
    assert_eq!(fields["Parameter4"], "0xffffabcd");
    assert_eq!(fields["DumpFile"], r"C:\a&b\file.dmp");
}

#[test]
fn user_data_template_extracts_named_fields_without_rendering_metadata() {
    let xml = event("BugCheck", 1001, 2, "").replace(
        "<EventData></EventData>",
        r#"<UserData><Crash xmlns="urn:example">
            <BugCheckCode>0x0000009F</BugCheckCode>
            <BugCheckParameter1>0x3</BugCheckParameter1>
            <DumpFile>C:\a&amp;b\crash.dmp</DumpFile>
        </Crash></UserData><RenderingInfo><Message>unused</Message></RenderingInfo>"#,
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    assert_eq!(fields["BugcheckCode"], "0x0000009F");
    assert_eq!(fields["Parameter1"], "0x3");
    assert_eq!(fields["DumpFile"], r"C:\a&b\crash.dmp");
    assert_eq!(fields["EventRecordID"], "98765");
    assert!(!fields.contains_key("@xmlns"));
    assert!(!fields.contains_key("Message"));
}

#[test]
fn packed_and_separate_bugcheck_values_keep_their_own_dump_slots() {
    for (first, second, sixth) in [
        ("0x116 (1, 2, 3, 4)", "crash.dmp", "other"),
        ("0x116", "1", "crash.dmp"),
    ] {
        let xml = event(
            "BugCheck",
            1001,
            2,
            &format!(
                "<Data>{first}</Data><Data>{second}</Data><Data>2</Data>\
             <Data>3</Data><Data>4</Data><Data>{sixth}</Data>"
            ),
        );
        let fields = parse_event_xml(&xml, false).unwrap().fields;
        assert_eq!(fields["BugcheckCode"], "0x116");
        assert_eq!(fields["Parameter1"], "1");
        assert_eq!(fields["Parameter4"], "4");
        assert_eq!(fields["DumpFile"], "crash.dmp");
    }
}

#[test]
fn user32_uses_the_original_insertion_positions_including_empty_values() {
    let xml = event(
        "User32",
        1074,
        4,
        "<Data>update.exe</Data><Data/><Data/><Data>0x80020010</Data><Data>restart</Data>",
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    assert_eq!(fields["ProcessName"], "update.exe");
    assert_eq!(fields["ReasonCode"], "0x80020010");
    assert_eq!(fields["ShutdownType"], "restart");
}

#[test]
fn shutdown_time_and_device_names_remain_verbatim() {
    let xml = event(
        "EventLog",
        6008,
        2,
        "<Data>下午 08:04:41</Data><Data>2026/12/09</Data><Binary>0FA0</Binary>",
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    assert_eq!(fields["UnexpectedShutdownTime"], "下午 08:04:41");
    assert_eq!(fields["UnexpectedShutdownDate"], "2026/12/09");
    for (provider, id, field) in [
        ("Display", 4101, "DriverName"),
        ("stornvme", 129, "DeviceName"),
        ("disk", 7, "DeviceName"),
        ("Ntfs", 137, "DeviceName"),
    ] {
        let xml = event(provider, id, 3, r"<Data><![CDATA[\Device\X]]></Data>");
        assert_eq!(
            parse_event_xml(&xml, false).unwrap().fields[field],
            r"\Device\X"
        );
    }
}

#[test]
fn ntfs_55_prefers_nonempty_device_name_then_volume_label() {
    for (value, expected) in [
        (r"\Device\HarddiskVolume2", r"\Device\HarddiskVolume2"),
        ("", "C:"),
    ] {
        let xml = event(
            "Microsoft-Windows-Ntfs",
            55,
            2,
            &format!("<Data Name='DriveName'>C:</Data><Data Name='DeviceName'>{value}</Data>"),
        );
        let fields = parse_event_xml(&xml, false).unwrap().fields;
        assert_eq!(fields["DeviceName"], expected);
    }
}

#[test]
fn ntfs_137_uses_the_volume_when_the_first_insertion_is_blank() {
    let xml = event(
        "Ntfs",
        137,
        2,
        r"<Data>   </Data><Data>\\?\Volume{abcd}</Data><Binary>00</Binary>",
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    assert_eq!(fields["DeviceName"], r"\\?\Volume{abcd}");
}

#[test]
fn disk_153_preserves_both_device_paths_and_their_insertion_strings() {
    let xml = event(
        "Disk",
        153,
        3,
        r"<Data>\Device\Harddisk3\DR2</Data><Data>0xabcd</Data>
          <Data>3</Data><Data>\Device\00000055</Data><Binary>01</Binary>",
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    assert_eq!(fields["DeviceName"], r"\Device\Harddisk3\DR2");
    assert_eq!(fields["LogicalBlockAddress"], "0xabcd");
    assert_eq!(fields["DiskNumber"], "3");
    assert_eq!(fields["PdoName"], r"\Device\00000055");
    assert_eq!(fields["PdoName"], fields["param4"]);
}

#[test]
fn disk_153_legacy_pdo_is_never_an_address() {
    let xml = event(
        "disk",
        153,
        3,
        r"<Data/><Data>\Device\00000033</Data><Data/><Data/>",
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    assert_eq!(fields["DeviceName"], r"\Device\00000033");
    assert_eq!(fields["PdoName"], fields["param2"]);
    assert!(!fields.contains_key("LogicalBlockAddress"));
}

#[test]
fn nvidia_153_distinguishes_a_video_device_from_a_driver_name() {
    let xml = event(
        "nvlddmkm",
        153,
        2,
        r"<Data>\Device\Video6</Data><Data>GPUID: 200</Data>",
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    assert_eq!(fields["DeviceName"], r"\Device\Video6");
    assert!(!fields.contains_key("DriverName"));
    assert!(!fields.contains_key("LogicalBlockAddress"));
}

#[test]
fn whea_normalizes_id_casing() {
    let xml = event(
        "Microsoft-Windows-WHEA-Logger",
        17,
        3,
        "<Data Name='VendorID'>0x1234</Data><Data Name='DeviceID'>0x5678</Data>\
         <Data Name='ErrorSource'>4</Data><Data Name='ApicId'>24</Data><Data Name='MCABank'>25</Data>",
    );
    let fields = parse_event_xml(&xml, false).unwrap().fields;
    for (key, value) in [
        ("VendorId", "0x1234"),
        ("DeviceId", "0x5678"),
        ("ErrorSource", "4"),
        ("ApicId", "24"),
        ("MCABank", "25"),
    ] {
        assert_eq!(fields[key], value);
    }
}

#[test]
fn corrupt_metadata_does_not_synthesize_an_event() {
    let xml = event("Display", 4101, 3, "");
    for invalid in [
        "<Event>".into(),
        xml.replace("2026-", "invalid-"),
        xml.replace("4101", "x"),
    ] {
        assert!(matches!(
            parse_event_xml(&invalid, false),
            Err(EventXmlError::InvalidXml(_))
        ));
    }
}
