use super::*;

#[test]
fn nvme_auxiliary_temperatures_use_their_own_fields() {
    let mut page = [0u8; 512];
    page[1..3].copy_from_slice(&309u16.to_le_bytes());
    page[200..202].copy_from_slice(&312u16.to_le_bytes());
    page[202..204].copy_from_slice(&324u16.to_le_bytes());
    let s = decode::nvme_smart(&page).unwrap();
    assert_eq!(s.temperature_sensors_kelvin, Some([312, 324]));
    assert_eq!(
        (
            s.temperature_c,
            s.temperature_sensor_1_c,
            s.temperature_sensor_2_c
        ),
        (Some(36), Some(39), Some(51))
    );
    for raw in [0, 273, 400, 528, u16::MAX] {
        page[200..202].copy_from_slice(&raw.to_le_bytes());
        let smart = decode::nvme_smart(&page).unwrap();
        assert_eq!(smart.temperature_sensor_1_c, None);
        assert_eq!(smart.temperature_sensors_kelvin, Some([raw, 324]));
    }
}

#[test]
fn identity_offsets_are_checked_and_strings_are_nul_bounded() {
    let mut descriptor = [0; 64];
    descriptor[48..54].copy_from_slice(b" NV  \0");
    descriptor[54] = b'X';
    for offset in [0u32, 8, 64, 65535, u32::MAX] {
        descriptor[16..20].copy_from_slice(&offset.to_le_bytes());
        assert_eq!(decode::descriptor_string(&descriptor, 16), "");
    }
    descriptor[16] = 48;
    descriptor[17..20].fill(0);
    assert_eq!(decode::descriptor_string(&descriptor, 16), "NV");
}

#[test]
fn seek_penalty_does_not_turn_an_unknown_ssd_into_sata() {
    use DriveMediaKind::*;
    assert_eq!(classify(17, Some(true)), Nvme);
    assert_eq!(classify(11, Some(true)), Hdd);
    assert_eq!(classify(11, Some(false)), SataSsd);
    assert_eq!(classify(3, None), Unknown);
    assert_eq!(classify(7, Some(false)), Unknown);
}

#[test]
fn nvme_smart_preserves_128_bit_units_and_distinguishes_error_counts() {
    let mut page = [0; 512];
    page[0..6].copy_from_slice(&[4, 0x3a, 1, 90, 10, 119]);
    for (at, n) in [
        (32, 1u128 << 100),
        (48, 1_953_125),
        (128, 12000),
        (144, 8),
        (160, 0),
        (176, 150),
    ] {
        page[at..at + 16].copy_from_slice(&n.to_le_bytes());
    }
    let smart = decode::nvme_smart(&page).unwrap();
    assert_eq!(smart.critical_warning, 4);
    assert_eq!(smart.temperature_c, Some(41));
    assert_eq!(smart.percentage_used, Some(119));
    assert_eq!(smart.data_units_read, 1u128 << 100);
    assert_eq!(smart.host_writes_tb, Some(1.0));
    assert_eq!(smart.unsafe_shutdowns, Some(8));
    assert_eq!(smart.media_errors, 0);
    assert_eq!(smart.error_info_log_entries, 150);
    assert_eq!(smart.power_on_hours, Some(12000));
}

#[test]
fn nvme_error_log_skips_empty_entries_and_preserves_lba() {
    let mut page = [0; 512];
    page[64] = 5;
    page[76] = 9;
    page[80..88].copy_from_slice(&0xfedc_ba98_7654_3210u64.to_le_bytes());
    page[88] = 2;
    let errors = decode::nvme_errors(&page).unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].error_count, 5);
    assert_eq!(errors[0].lba, 0xfedc_ba98_7654_3210);
    assert_eq!(errors[0].status, 9);
    assert_eq!(errors[0].namespace_id, 2);
}

#[test]
fn nvme_self_test_respects_validity_flags_and_current_operation() {
    let mut page = [0; 564];
    page[0] = 1;
    page[4] = 0x17;
    page[8] = 12;
    page[20] = 23;
    let status = decode::nvme_test(&page).unwrap();
    assert!(status.in_progress && status.supported);
    assert_eq!(status.last_power_on_hours, Some(12));
    assert_eq!(status.last_status, "NVMe:0x7");
    assert_eq!(status.last_lba, None);
    page[6] = 2;
    assert_eq!(decode::nvme_test(&page).unwrap().last_lba, Some(23));
    page[4] = 0xf;
    assert_eq!(decode::nvme_test(&page).unwrap().last_power_on_hours, None);
}

fn checksum(data: &mut [u8; 512]) {
    data[511] = data[..511].iter().copied().fold(0u8, u8::wrapping_sub);
}

#[test]
fn nvme_progress_is_valid_only_for_the_current_operation() {
    let mut page = no_nvme_result();
    for pct in [0, 37, 100] {
        page[1] = pct;
        for operation in [1, 2, 0xe] {
            page[0] = operation;
            let test = decode::nvme_test(&page).unwrap();
            assert_eq!(test.progress_pct, Some(pct));
            assert_eq!(test.last_status, "NoResult");
        }
        page[0] = 0;
        assert_eq!(decode::nvme_test(&page).unwrap().progress_pct, None);
    }
}

#[test]
fn ata_progress_uses_only_unambiguous_active_tenths_remaining() {
    let mut data = [0; 512];
    data[0] = 1;
    data[367] = 0x10;
    for (status, expected) in [
        (0xf9, Some(10)),
        (0xf4, Some(60)),
        (0xf1, Some(90)),
        (0xf0, None),
        (0xfa, None),
        (0xff, None),
        (0x74, None),
        (0x00, None),
    ] {
        data[363] = status;
        checksum(&mut data);
        assert_eq!(
            decode::ata_test(&data, None).unwrap().progress_pct,
            expected
        );
    }
}

#[test]
fn malformed_nvme_test_log_cannot_hold_polling_open() {
    assert!(decode::nvme_test(&[0xff; 564]).is_err());
    assert!(decode::nvme_test(&[0; 564]).is_err());
    assert!(decode::nvme_test(&[1; 512]).is_err());
    for operation in [3, 0xd, 0xf, 0x11] {
        let mut page = [0; 564];
        page[0] = operation;
        assert!(decode::nvme_test(&page).is_err());
    }
    let mut page = [0; 564];
    page[0] = 1;
    page[1] = 101;
    assert!(decode::nvme_test(&page).is_err());
    page[0] = 0; // Progress value is undefined when idle.
    assert!(!decode::nvme_test(&page).unwrap().in_progress);
}

#[test]
fn ata_rows_keep_six_raw_bytes_and_match_thresholds_by_id() {
    let mut data = [0u8; 512];
    data[0] = 1;
    for (index, (id, n)) in [
        (0x05, 1u64),
        (0xc5, 2),
        (0xc6, 3),
        (0xc7, 1 << 40),
        (0x0a, 7),
        (0x09, 340),
        (0xc2, 0x0123),
        (0xf1, 1_953_125_000),
        (0xe7, 1),
    ]
    .into_iter()
    .enumerate()
    {
        let offset = 2 + index * 12;
        data[offset] = id;
        data[offset + 3] = 68;
        data[offset + 4] = 62;
        data[offset + 5..offset + 11].copy_from_slice(&n.to_le_bytes()[..6]);
    }
    checksum(&mut data);
    let mut smart = decode::ata_smart(&data, true).unwrap();
    assert_eq!(smart.reallocated_sectors, Some(1));
    assert_eq!(smart.pending_sectors, Some(2));
    assert_eq!(smart.uncorrectable_sectors, Some(3));
    assert_eq!(smart.udma_crc_errors, Some(1 << 40));
    assert_eq!(smart.spin_retry_count, Some(7));
    assert_eq!(smart.temperature_c, Some(35));
    assert_eq!(smart.power_on_hours, Some(340));
    assert_eq!(smart.total_host_writes_tb, Some(1.0));
    assert_eq!(smart.wear_level_used_pct, Some(32));
    assert_eq!(
        decode::ata_smart(&data, false).unwrap().wear_level_used_pct,
        None
    );
    let mut thresholds = [0; 512];
    thresholds[..4].copy_from_slice(&[1, 0, 0xc6, 60]);
    checksum(&mut thresholds);
    decode::thresholds(&thresholds, &mut smart).unwrap();
    assert_eq!(smart.thresholds.get(&0xc6), Some(&60));
    assert_eq!(smart.normalized.get(&0xc6), Some(&68));
    assert_eq!(smart.worst.get(&0xc6), Some(&62));
    data[24] ^= 1;
    assert!(decode::ata_smart(&data, false).is_err());
}

#[test]
fn ata_self_test_uses_one_based_log_index_and_rejects_invalid_indices() {
    let mut data = [0; 512];
    data[0] = 1;
    data[363] = 0xf1;
    data[367] = 0x10;
    checksum(&mut data);
    let mut log = [0; 512];
    log[0] = 1;
    log[508] = 21;
    log[483] = 0x70;
    log[484] = 50;
    log[487] = 55;
    checksum(&mut log);
    let result = decode::ata_test(&data, Some(&log)).unwrap();
    assert!(result.in_progress && result.supported);
    assert_eq!(result.last_lba, Some(55));
    assert_eq!(result.last_power_on_hours, Some(50));
    log[508] = 22;
    checksum(&mut log);
    assert!(decode::ata_test(&data, Some(&log)).is_err());
}

#[test]
fn truncated_and_blank_pages_do_not_become_healthy_reports() {
    for len in 0..512 {
        let bytes = &[0u8; 512][..len];
        assert!(decode::nvme_smart(bytes).is_err());
        assert!(decode::ata_smart(bytes, false).is_err());
    }
    for fill in [0, 0xff] {
        assert!(decode::nvme_smart(&[fill; 512]).is_err());
        assert!(decode::ata_smart(&[fill; 512], false).is_err());
    }
}

fn no_nvme_result() -> Vec<u8> {
    let mut log = vec![0; 564];
    log[4] = 0x0f;
    log
}

#[test]
fn correct_oacs_bit_and_empty_nvme_log_preserve_device_capability() {
    for mask in [0x0016u16, 0x0017, 0x0117] {
        let mut id = [0; 4096];
        id[0] = 1;
        id[516] = 1;
        id[256..258].copy_from_slice(&mask.to_le_bytes());
        let record = nvme_status(decode::nvme_oacs(&id), |adapter| {
            assert!(!adapter);
            Ok(no_nvme_result())
        });
        assert_eq!(record.nvme_oacs, Some(mask));
        assert!(record.supported && !record.in_progress);
        assert_eq!(record.last_status, "NoResult");
        assert_eq!(record.log_readable, Some(true));
        assert_eq!(record.last_power_on_hours, None);
        assert_eq!(record.last_lba, None);
    }
}

#[test]
fn unsupported_and_unknown_nvme_controllers_never_query_a_test_log() {
    let record = nvme_status(Ok(0x0107), |_| panic!("unsupported log"));
    assert!(!record.supported);
    assert_eq!(record.last_status, "Unsupported");
    assert_eq!(record.log_readable, None);
    for data in [&[0; 4096][..], &[0xff; 4096], &[0; 512]] {
        let unknown = nvme_status(decode::nvme_oacs(data), |_| panic!("invalid identify"));
        assert_eq!(unknown.last_status, "CapabilityUnknown");
        assert_eq!(unknown.error.as_deref(), Some("NVMe:Identify:InvalidData"));
    }
}

#[test]
fn nvme_log_denial_preserves_oacs_and_both_errors_and_blocks_start() {
    for code in [1, 5, 50] {
        let record = nvme_status(Ok(0x17), |adapter| {
            Err(io::Error::from_raw_os_error(if adapter { code } else { 1 }))
        });
        assert!(record.supported);
        assert_eq!(record.last_status, "LogUnavailable");
        assert_eq!(record.log_readable, Some(false));
        let error = record.error.as_ref().unwrap();
        assert!(error.starts_with("NVMe:06:Device:Win32:1,NVMe:06:Adapter:"));
        assert!(error.ends_with(&format!("Win32:{code}")));
        assert!(maybe_start(record, true, || panic!("unknown idle state")).is_err());
    }
}

#[test]
fn nvme_bad_device_page_retries_adapter() {
    let record = nvme_status(Ok(0x16), |adapter| {
        Ok(if adapter {
            no_nvme_result()
        } else {
            vec![0; 512]
        })
    });
    assert_eq!(record.source.as_deref(), Some("NVMe:06:Adapter"));
    assert_eq!(record.log_readable, Some(true));
    assert_eq!(record.error, None);
}

#[test]
fn successful_receive_never_opens_control_or_uses_prediction() {
    for op in [Ata::Attributes, Ata::Thresholds, Ata::TestLog] {
        let (_, source) = read_ata_page(
            op,
            |request| {
                assert!(matches!(request, Request::Receive(_)));
                Ok(vec![1; 512])
            },
            |page| Ok(page.len()),
        )
        .unwrap();
        assert_eq!(source, "SMART_RCV_DRIVE_DATA_EX");
    }
}

#[test]
fn only_smart_attributes_can_fall_back_to_predict_failure() {
    let query = |request| match request {
        Request::Receive(_) => Err(io::Error::from_raw_os_error(1)),
        Request::Ata(_) => Err(io::Error::from_raw_os_error(5)),
        Request::PredictFailure => Ok(vec![0; 516]),
        _ => panic!("unexpected command"),
    };
    let (len, source) = read_ata_page(Ata::Attributes, query, |p| Ok(p.len())).unwrap();
    assert_eq!((len, source), (512, "IOCTL_STORAGE_PREDICT_FAILURE"));
    for op in [Ata::Thresholds, Ata::TestLog] {
        let error = read_ata_page(op, query, |_| Ok(())).unwrap_err();
        assert!(error.contains("Win32:1"));
        assert!(error.contains("AccessDenied:Win32:5"));
    }
}

#[test]
fn missing_ata_log_cannot_imply_success_or_erase_a_known_failure() {
    for (code, expected) in [(0, "LogUnavailable"), (0x70, "ATA:0x7")] {
        let mut data = [0; 512];
        data[0] = 1;
        data[363] = code;
        data[367] = 0x5b;
        checksum(&mut data);
        let result = ata_status(&data, "D0", || Err("ATA:D5:AccessDenied".into()));
        assert_eq!(result.last_status, expected);
        assert!(result.supported);
        assert_eq!(result.log_readable, Some(false));
        assert_eq!(result.error.as_deref(), Some("ATA:D5:AccessDenied"));
        let mut log = [0; 512];
        log[0] = 1;
        checksum(&mut log);
        let empty = decode::ata_test(&data, Some(&log)).unwrap();
        assert_eq!(empty.log_readable, Some(true));
        assert_eq!(empty.last_status, "NoResult");
        assert!(decode::distinct_page(&data, &data).is_err());
        assert!(decode::distinct_page(&log, &data).is_ok());
        assert!(decode::thresholds(&log, &mut Default::default()).is_err());
    }
}

#[test]
fn explicit_start_rejects_a_reused_drive_number_before_dispatch() {
    let inspected = DriveStorageReport {
        device_index: 2,
        media_kind: DriveMediaKind::Nvme,
        model: "Device".into(),
        serial: "A".into(),
        capacity_bytes: 256 << 30,
        sector_size: 512,
        ..Default::default()
    };
    let mut sent = 0;
    let mut send = || {
        sent += 1;
        Ok(SelfTestRecord::default())
    };
    for change in 0..6 {
        let mut current = inspected.clone();
        match change {
            0 => current.serial = "B".into(),
            1 => current.capacity_bytes /= 2,
            2 => current.model.push('2'),
            3 => current.sector_size = 4096,
            4 => current.media_kind = DriveMediaKind::SataSsd,
            _ => current.device_index += 1,
        }
        let err = guard_start(Some(&inspected), &current, &mut send).unwrap_err();
        assert_eq!(err.to_string(), "DriveChanged");
    }
    guard_start(Some(&inspected), &inspected, &mut send).unwrap();
    assert_eq!(sent, 1);
}

#[test]
fn an_unidentified_drive_cannot_authorize_a_later_start() {
    let drive = DriveStorageReport {
        serial: "   ".into(),
        ..Default::default()
    };
    let err = guard_start(Some(&drive), &drive, || panic!("no stable identity")).unwrap_err();
    assert_eq!(err.to_string(), "MissingDriveSerial");
}

#[test]
fn short_test_only_runs_once_after_explicit_start_on_supported_idle_drive() {
    for (start, supported, in_progress, expected) in [
        (false, true, false, 0),
        (true, false, false, 0),
        (true, true, true, 0),
        (true, true, false, 1),
    ] {
        let mut requests = 0;
        let previous = SelfTestRecord {
            supported,
            in_progress,
            progress_pct: Some(70),
            last_lba: Some(23),
            ..Default::default()
        };
        let after = maybe_start(previous.clone(), start, || {
            requests += 1;
            Ok(Vec::new())
        })
        .unwrap();
        assert_eq!(requests, expected);
        if expected == 0 {
            assert_eq!(after, previous);
        } else {
            assert!(after.in_progress);
            assert_eq!(after.progress_pct, None);
            assert_eq!(after.last_lba, None);
        }
    }
}
