use super::*;

const DEVICE: &str = r"USB\VID_046D&PID_C52B\ABC";
fn stamp(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(seconds, 0).unwrap()
}

fn row(id: u32, record: u64, seconds: i64, instance: &str) -> RawEventRecord {
    let hub = matches!(id, 70 | 111 | 120 | 122);
    let channel = if hub || id == 219 { SYSTEM } else { CONFIG };
    let provider = if hub { HUB } else { PNP };
    let field = if id == 219 {
        "DriverName"
    } else {
        "DeviceInstanceId"
    };
    let xml = format!(
        r#"<Event><System><Provider Name="{provider}"/><EventID>{id}</EventID>
        <EventRecordID>{record}</EventRecordID><Level>2</Level><Channel>{channel}</Channel>
        <TimeCreated SystemTime="{}"/></System><EventData>
        <Data Name="{field}">{}</Data>
        <Data Name="FailureName">\Driver\WUDFRd</Data>
        <Data Name="Problem">0x2b</Data></EventData></Event>"#,
        stamp(seconds).to_rfc3339(),
        instance.replace('&', "&amp;")
    );
    crate::eventlog::decode_channel_xml(&xml).unwrap()
}
fn run(records: Vec<RawEventRecord>) -> UsbPnpEvidence {
    analyze_records(records, stamp(1000))
}

mod umdf;

#[test]
fn repeated_hid_starts_without_transport_proof_do_not_count_as_usb() {
    let hid = r"HID\VID_046D&PID_C52B\ABC";
    let rows = run((0..4)
        .map(|i| row(410, i + 1, 10 + i as i64, hid))
        .collect());
    assert!(rows.events.is_empty() && rows.disconnect_counts.is_empty());
}

#[test]
fn composite_functions_do_not_multiply_parent_storms_but_keep_incident_evidence() {
    let function = r"USB\VID_046D&PID_C52B&MI_00\XYZ";
    let mut records = Vec::new();
    for i in 0..4 {
        let ms = 10 * i as i64;
        records.push(row(410, i * 5 + 1, ms, DEVICE));
        records.push(row(420, i * 5 + 2, ms, function));
        records.push(row(400, i * 5 + 3, ms + 1, function));
        records.push(row(410, i * 5 + 4, ms + 2, function));
        records.push(row(410, i * 5 + 5, ms + 3, r"USB\ROOT_HUB30\0"));
    }
    records.push(row(411, 21, 100, function));
    let evidence = run(records);
    assert_eq!(evidence.disconnect_counts.len(), 1);
    assert_eq!(evidence.disconnect_counts[DEVICE], 4);
    assert_eq!(
        evidence
            .events
            .iter()
            .filter(|e| e.kind == "UsbDisconnectStorm")
            .count(),
        1
    );
    assert_eq!(
        evidence
            .events
            .iter()
            .filter(|e| e.kind == "UsbRemoved")
            .count(),
        4
    );
    assert_eq!(evidence.events[0].event_record_id, Some(21));
    assert_eq!(evidence.events[0].kind, "DeviceStartFailed411");
}

#[test]
fn real_driver_and_problem_fields_preserve_both_native_anchors() {
    let mut named = row(219, 81, 15, r"\Driver\Video");
    named.fields.remove("FailureName");
    named
        .fields
        .insert("DeviceInstance".into(), r"PCI\VEN_1234&DEV_5678\A".into());
    let rows = run(vec![
        named,
        row(219, 82, 20, DEVICE),
        row(411, 82, 24, DEVICE),
        row(411, 83, 30, r"USB\VID_0000&PID_0002\4"),
    ]);
    let e = &rows.events;
    assert_eq!(e.len(), 4);
    assert_eq!(e[0].kind, "UsbDescriptorFailed");
    assert_eq!(e[1].kind, "DeviceStartFailed411");
    assert_eq!(
        (e[1].channel.as_str(), e[1].event_record_id),
        (CONFIG, Some(82))
    );
    assert!(e[1].summary.contains("Problem=0x2b"));
    assert_eq!(e[2].kind, "DriverLoadFailed219");
    assert_eq!(
        (e[2].channel.as_str(), e[2].event_record_id),
        (SYSTEM, Some(82))
    );
    assert_eq!(
        (e[2].vid.as_deref(), e[2].pid.as_deref()),
        (Some("046D"), Some("C52B"))
    );
    assert!(e[2].summary.contains(r"\Driver\WUDFRd"));
    assert!(e[3].summary.contains(r"\Driver\Video"));
    assert_eq!(
        e[3].device_instance_id.as_deref(),
        Some(r"PCI\VEN_1234&DEV_5678\A")
    );
    assert!(rows.disconnect_counts.is_empty());
}

#[test]
fn four_exact_cycles_at_ten_minute_boundary_do_not_count_startup_twice() {
    let mut records = vec![];
    for n in 0..4 {
        for (offset, code) in [420, 400, 410].into_iter().enumerate() {
            records.push(row(
                code,
                n * 3 + offset as u64,
                200 * n as i64 + offset as i64,
                DEVICE,
            ));
        }
    }
    records.push(records[0].clone());
    records.reverse();
    let evidence = run(records);
    assert_eq!(evidence.disconnect_counts[DEVICE], 4);
    assert_eq!(
        evidence.disconnect_times[DEVICE],
        [stamp(0), stamp(200), stamp(400), stamp(600)]
    );
    let storm = &evidence.events[0];
    assert_eq!(
        (storm.kind.as_str(), storm.occurrences),
        ("UsbDisconnectStorm", 4)
    );
    assert_eq!(storm.event_record_id, Some(9));
    assert_eq!(storm.channel, CONFIG);
}

#[test]
fn successful_pair_alone_is_normal_but_four_reenumerations_are_a_burst() {
    let mut rows = vec![];
    for n in 0..4 {
        rows.push(row(400, 1 + 2 * n, 20 * n as i64, DEVICE));
        rows.push(row(
            410,
            2 + 2 * n,
            20 * n as i64 + 1,
            &DEVICE.to_ascii_lowercase(),
        ));
    }
    let one = run(rows[..2].to_vec());
    assert!(one.events.is_empty() && one.disconnect_counts.is_empty());
    let repeated = run(rows);
    assert_eq!(repeated.disconnect_counts[DEVICE], 4);
    assert_eq!(repeated.events.len(), 1);
    assert_eq!(repeated.events[0].kind, "UsbDisconnectStorm");
}

#[test]
fn hub_errors_have_distinct_meanings_and_unidentified_devices_never_merge() {
    let e = run(vec![
        row(70, 1, 1, DEVICE),
        row(111, 2, 2, DEVICE),
        row(120, 3, 3, DEVICE),
        row(122, 4, 4, DEVICE),
        row(122, 5, 4, r"USB\VID_046D&PID_C52B\OTHER"),
        row(122, 6, 5, DEVICE),
        row(122, 7, 6, ""),
        row(122, 8, 7, r"\Driver\USBHUB3"),
    ]);
    assert_eq!(e.disconnect_counts[DEVICE], 2);
    assert_eq!(e.disconnect_counts.len(), 2);
    assert!(e.events.iter().any(|v| v.kind == "UsbDescriptorFailed"));
    assert!(e.events.iter().any(|v| v.kind == "UsbHubError"));
    assert!(!e.events.iter().any(|v| v.kind == "UsbDisconnectStorm"));
}

#[test]
fn time_window_channels_and_both_row_caps_are_enforced() {
    let mut rogue = row(219, 1, 4, DEVICE);
    rogue.provider = "Kernel-Power".into();
    let mut wrong = row(411, 3, 4, DEVICE);
    wrong.channel = Some(SYSTEM.into());
    let e = run(vec![
        rogue,
        wrong,
        row(420, 2, 1001, DEVICE),
        row(420, 7, -604_000, DEVICE),
        row(420, 8, 0, DEVICE),
        row(420, 9, 300, DEVICE),
        row(420, 10, 601, DEVICE),
    ]);
    assert_eq!(e.events.len(), 3);
    assert_eq!(e.disconnect_counts[DEVICE], 3);
    assert!(e.events.iter().all(|v| v.kind != "UsbDisconnectStorm"));
    let capped = run((1..=600).map(|n| row(420, n, n as i64, DEVICE)).collect());
    assert_eq!(capped.disconnect_counts[DEVICE], 500);
    assert_eq!(capped.events.len(), 200);
    assert_eq!(capped.events[0].event_record_id, Some(600));
}
