//! Byte-oriented decoding keeps untrusted driver offsets away from typed pointers.
use diag_model::{AtaSmartData, NvmeErrorEntry, NvmeSmartData, SelfTestRecord};
use std::io;

pub(super) fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub(super) fn field<const N: usize>(bytes: &[u8], offset: usize) -> io::Result<[u8; N]> {
    bytes
        .get(offset..)
        .and_then(|s| s.first_chunk())
        .copied()
        .ok_or_else(invalid)
}

pub(super) fn dword(bytes: &[u8], offset: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(field(bytes, offset)?))
}

pub(super) fn ascii(bytes: &[u8]) -> String {
    let len = bytes.iter().position(|x| *x == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..len]).trim().to_owned()
}

pub(super) fn descriptor_string(bytes: &[u8], offset_field: usize) -> String {
    // Offsets are relative to STORAGE_DEVICE_DESCRIPTOR. Zero means absent.
    dword(bytes, offset_field)
        .ok()
        .filter(|&offset| offset >= 36)
        .and_then(|offset| bytes.get(offset as usize..))
        .map(ascii)
        .unwrap_or_default()
}

// Windows SDK shared/nvme.h NVME_HEALTH_INFO_LOG uses LE 128-bit counters.
// Preserve full precision on data units; saturate rather than wrap u64 fields.
pub(super) fn nvme_smart(bytes: &[u8]) -> io::Result<NvmeSmartData> {
    let page = bytes.first_chunk::<512>().ok_or_else(invalid)?;
    if page.iter().all(|b| *b == 0) || page.iter().all(|b| *b == 0xff) {
        return Err(invalid());
    }
    let counter = |at| -> io::Result<u64> {
        Ok(u64::try_from(u128::from_le_bytes(field(page, at)?)).unwrap_or(u64::MAX))
    };
    let kelvin = u16::from_le_bytes(field(page, 1)?);
    // NVME_HEALTH_INFO_LOG puts the auxiliary sensors after the two
    // 32-bit composite temperature time counters, in little-endian Kelvin.
    let sensors = [
        u16::from_le_bytes(field(page, 200)?),
        u16::from_le_bytes(field(page, 202)?),
    ];
    let auxiliary = |raw| {
        let c = i32::from(raw) - 273;
        ((1..=135).contains(&c) && c != 127).then_some(c)
    };
    let written = u128::from_le_bytes(field(page, 48)?);
    Ok(NvmeSmartData {
        critical_warning: page[0],
        temperature_c: (!matches!(kelvin, 0 | u16::MAX)).then_some(i32::from(kelvin) - 273),
        temperature_sensor_1_c: auxiliary(sensors[0]),
        temperature_sensor_2_c: auxiliary(sensors[1]),
        temperature_sensors_kelvin: Some(sensors),
        available_spare_pct: (page[3] <= 100).then_some(page[3]),
        available_spare_threshold_pct: (page[4] <= 100).then_some(page[4]),
        // Unlike spare, percentage used may legitimately exceed 100.
        percentage_used: Some(page[5]),
        data_units_read: u128::from_le_bytes(field(page, 32)?),
        data_units_written: written,
        host_writes_tb: Some(written as f64 * 512_000.0 / 1e12),
        power_on_hours: Some(counter(128)?),
        unsafe_shutdowns: Some(counter(144)?),
        media_errors: counter(160)?,
        error_info_log_entries: counter(176)?,
    })
}

pub(super) fn nvme_errors(bytes: &[u8]) -> io::Result<Vec<NvmeErrorEntry>> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(64) {
        return Err(invalid());
    }
    let mut entries = Vec::new();
    for entry in bytes.as_chunks::<64>().0 {
        let error_count = u64::from_le_bytes(field(entry, 0)?);
        if error_count == 0 {
            continue;
        }
        entries.push(NvmeErrorEntry {
            error_count,
            submission_queue_id: u16::from_le_bytes(field(entry, 8)?),
            command_id: u16::from_le_bytes(field(entry, 10)?),
            status: u16::from_le_bytes(field(entry, 12)?),
            parameter_error_location: u16::from_le_bytes(field(entry, 14)?),
            lba: u64::from_le_bytes(field(entry, 16)?),
            namespace_id: dword(entry, 24)?,
        });
    }
    Ok(entries)
}

pub(super) fn nvme_oacs(bytes: &[u8]) -> io::Result<u16> {
    // Identify Controller. A blank or truncated page cannot establish non-support.
    if bytes.len() != 4096
        || matches!(u16::from_le_bytes(field(bytes, 0)?), 0 | u16::MAX)
        || dword(bytes, 516)? == 0
    {
        return Err(invalid());
    }
    Ok(u16::from_le_bytes(field(bytes, 256)?))
}

// NVME_DEVICE_SELF_TEST_LOG: 4 status bytes and 20 newest-first 28-byte results.
pub(super) const TEST_LOG_BYTES: usize = 4 + 20 * 28;

pub(super) fn nvme_test(bytes: &[u8]) -> io::Result<SelfTestRecord> {
    let page = bytes.first_chunk::<TEST_LOG_BYTES>().ok_or_else(invalid)?;
    if page.iter().all(|&b| b == 0) {
        return Err(invalid());
    }
    // Reject reserved current-operation codes (including a filled FFh page).
    // Treating these as running would make a polling caller wait indefinitely.
    let operation = page[0];
    if !matches!(operation, 0 | 1 | 2 | 0xe) || (operation != 0 && page[1] > 100) {
        return Err(invalid());
    }
    let code = page[4] & 0xf;
    let exists = page[4] >> 4 != 0 && code != 0xf;
    Ok(SelfTestRecord {
        supported: true,
        log_readable: Some(true),
        in_progress: operation != 0,
        progress_pct: (operation != 0).then_some(page[1]),
        last_status: if exists {
            format!("NVMe:0x{code:X}")
        } else {
            "NoResult".into()
        },
        last_lba: (exists && page[6] & 2 != 0).then_some(u64::from_le_bytes(field(page, 20)?)),
        last_power_on_hours: exists.then_some(u64::from_le_bytes(field(page, 8)?)),
        ..Default::default()
    })
}

fn ata_page(bytes: &[u8]) -> io::Result<&[u8; 512]> {
    let page = bytes.first_chunk::<512>().ok_or_else(invalid)?;
    if matches!(u16::from_le_bytes([page[0], page[1]]), 0 | u16::MAX)
        || page.iter().copied().fold(0u8, u8::wrapping_add) != 0
    {
        return Err(invalid());
    }
    Ok(page)
}

pub(super) fn ata_smart(bytes: &[u8], ssd: bool) -> io::Result<AtaSmartData> {
    let data = ata_page(bytes)?;
    let mut smart = AtaSmartData::default();
    for row in data[2..362].as_chunks::<12>().0 {
        let id = row[0];
        if id == 0 || id == 0xff {
            continue;
        }
        let mut raw = [0u8; 8];
        raw[..6].copy_from_slice(&row[5..11]);
        smart.raw_attributes.insert(id, u64::from_le_bytes(raw));
        smart.normalized.insert(id, row[3]);
        smart.worst.insert(id, row[4]);
        // E7/E9 can be normalized remaining-life attributes on SATA SSDs.
        if ssd
            && matches!(id, 0xe7 | 0xe9)
            && (1..=100).contains(&row[3])
            && (id == 0xe7 || smart.wear_level_used_pct.is_none())
        {
            smart.wear_level_used_pct = Some(100 - row[3]);
        }
    }
    if smart.raw_attributes.is_empty() {
        return Err(invalid());
    }
    let raw = |id| smart.raw_attributes.get(&id).copied();
    smart.reallocated_sectors = raw(0x05);
    smart.pending_sectors = raw(0xc5);
    smart.uncorrectable_sectors = raw(0xc6);
    smart.udma_crc_errors = raw(0xc7);
    smart.spin_retry_count = raw(0x0a);
    smart.temperature_c = [0xc2, 0xbe]
        .into_iter()
        .filter_map(raw)
        .map(|value| (value & 0xff) as i32)
        .find(|c| (1..=125).contains(c));
    smart.power_on_hours = raw(9);
    // Conventional F1 = total LBAs written, in 512-byte units. All raw
    // vendor values remain available even when their interpretation differs.
    smart.total_host_writes_tb = raw(0xf1).map(|v| v as f64 * 512.0 / 1e12);
    Ok(smart)
}

pub(super) fn distinct_page(page: &[u8], attributes: &[u8]) -> io::Result<()> {
    // A repeated SMART READ DATA page has a valid checksum but cannot serve
    // as the threshold table or the self-test log.
    if page == attributes {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn thresholds(bytes: &[u8], smart: &mut AtaSmartData) -> io::Result<()> {
    let page = ata_page(bytes)?;
    let mut matches = false;
    for row in page[2..362].as_chunks::<12>().0 {
        if smart.raw_attributes.contains_key(&row[0]) {
            smart.thresholds.insert(row[0], row[1]);
            matches = true;
        }
    }
    if !matches {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn ata_test(smart: &[u8], log: Option<&[u8]>) -> io::Result<SelfTestRecord> {
    let data = ata_page(smart)?;
    let supported = data[367] & 0x10 != 0;
    let mut result = SelfTestRecord {
        supported,
        in_progress: supported && data[363] >> 4 == 0xf,
        // The low nibble of SMART byte 363 is approximate tenths remaining.
        // F0h can still be running. Never infer completion from it.
        progress_pct: match data[363] {
            code @ 0xf1..=0xf9 if supported => Some(100 - (code & 0xf) * 10),
            _ => None,
        },
        last_status: format!("ATA:0x{:X}", data[363] >> 4),
        ..Default::default()
    };
    let Some(log) = log else {
        return Ok(result);
    };
    let page = ata_page(log)?;
    result.log_readable = Some(true);
    // SMART self-test log 06h, circular array of 21 descriptors.
    match page[508] {
        0 => result.last_status = "NoResult".into(),
        index @ 1..=21 => {
            let at = 2 + usize::from(index - 1) * 24;
            let status = page[at + 1] >> 4;
            result.last_status = format!("ATA:0x{status:X}");
            result.last_power_on_hours = Some(u16::from_le_bytes(field(page, at + 2)?).into());
            let lba = dword(page, at + 5)?;
            if matches!(status, 3..=8) && lba != u32::MAX {
                result.last_lba = Some(lba.into());
            }
            result.supported = true;
        }
        _ => return Err(invalid()),
    }
    Ok(result)
}
