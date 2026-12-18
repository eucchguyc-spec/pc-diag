use super::*;

const END: [u8; 6] = [127, 4, 0xff, 0xff, 0, 0];

fn raw(table: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0, 3, 6, 0];
    bytes.extend((table.len() as u32).to_le_bytes());
    bytes.extend(table);
    bytes
}

fn structure(kind: u8, len: u8) -> Vec<u8> {
    let mut fields = vec![kind, len, 0, 0];
    fields.resize(usize::from(len), 0);
    fields
}

fn memory(size: u16, rated: u16, configured: u16, part: &str) -> Vec<u8> {
    let mut dimm = structure(17, 0x5c);
    dimm[0x0c..0x0e].copy_from_slice(&size.to_le_bytes());
    dimm[0x10..0x13].copy_from_slice(&[1, 2, 0x1a]);
    dimm[0x15..0x17].copy_from_slice(&rated.to_le_bytes());
    dimm[0x17] = 3;
    dimm[0x1a] = 4;
    dimm[0x20..0x22].copy_from_slice(&configured.to_le_bytes());
    dimm.extend(b"DIMM_A1\0BANK 0\0Vendor\0");
    dimm.extend(part.as_bytes());
    dimm.extend(b"\0\0");
    dimm
}

fn topology(dimms: &[Vec<u8>]) -> MemoryTopologyReport {
    let mut table = dimms.concat();
    table.extend(END);
    parse_raw_smbios(&raw(&table)).unwrap().memory
}

#[test]
fn ram_snapshot_uses_configured_fields_and_keeps_empty_slots() {
    let mut ram = memory(16384, 7200, 6000, "  Part-X1  ");
    ram[0x26..0x28].copy_from_slice(&1350u16.to_le_bytes());
    let mut empty = memory(0, 3200, 2400, "Stale");
    empty[0x26..0x28].copy_from_slice(&1200u16.to_le_bytes());
    let raw = raw(&[ram, empty, END.to_vec()].concat());
    let info = parse_memory_snapshot(&raw).unwrap();
    assert_eq!(info.total_capacity_mib, Some(16384));
    assert_eq!(info.slot_count, 2);
    let a = &info.sticks[0];
    assert_eq!(a.configured_speed_mts, Some(6000));
    assert_eq!(a.configured_voltage_mv, Some(1350));
    assert_eq!(a.device_locator.as_deref(), Some("DIMM_A1"));
    assert_eq!(a.manufacturer.as_deref(), Some("Vendor"));
    assert_eq!(a.part_number.as_deref(), Some("Part-X1"));
    let b = &info.sticks[1];
    assert!(!b.populated);
    assert_eq!(b.configured_voltage_mv, None);
    assert_eq!(b.capacity_mib, None);
    assert_eq!(b.part_number, None);
    for n in 0..raw.len() {
        assert!(parse_memory_snapshot(&raw[..n]).is_err());
    }
}

#[test]
fn ram_snapshot_short_type17_unknown_totals_and_missing_strings() {
    let mut short = structure(17, 0x15);
    short[0x0c..0x0e].copy_from_slice(&u16::MAX.to_le_bytes());
    short[0x10] = 2;
    short.extend(b"Only one string\0\0");
    let info =
        parse_memory_snapshot(&raw(&[memory(8192, 5200, 0, "Known"), short].concat())).unwrap();
    assert_eq!(info.total_capacity_mib, None);
    assert_eq!(info.sticks[0].configured_speed_mts, None);
    let unknown = &info.sticks[1];
    assert!(unknown.populated);
    assert_eq!(unknown.device_locator, None);
    assert_eq!(unknown.configured_speed_mts, None);
    assert_eq!(unknown.configured_voltage_mv, None);
    assert_eq!(unknown.manufacturer, None);
    for malformed in [
        &END[..],
        &[17, 0, 0, 0, 0, 0],
        &[17, 5, 0, 0, 0, 0, 0],
        &[17, 0xff, 0, 0],
    ] {
        assert!(parse_memory_snapshot(&raw(malformed)).is_err());
    }
}

#[test]
fn bios_motherboard_extended_memory_and_vacant_slot() {
    let mut table = structure(0, 0x18);
    table[4] = 1;
    table[5] = 2;
    table[8] = 3;
    table.extend(b"BIOS vendor\0v2.0\x0012/31/2025\0\0");
    table.extend([99, 4, 1, 0, 0, 0]); // Unsupported, no strings.
    table.extend([2, 8, 2, 0, 1, 0, 0, 0]);
    table.extend(b"Auxiliary board\0\0");
    let mut board = structure(2, 0x0f);
    board[4..7].copy_from_slice(&[1, 2, 3]);
    board[0x0d] = 0x0a;
    table.extend(board);
    table.extend(b"Maker\0Board\0Revision\0\0");
    let mut dimm = memory(0x7fff, 0xffff, 0xffff, "  A  ");
    dimm[0x12] = 0x22;
    dimm[0x1c..0x20].copy_from_slice(&65536u32.to_le_bytes());
    dimm[0x54..0x58].copy_from_slice(&72000u32.to_le_bytes());
    dimm[0x58..0x5c].copy_from_slice(&68000u32.to_le_bytes());
    table.extend(dimm);
    table.extend(memory(0, 3200, 2133, "Stale"));
    table.extend(END);
    table.extend([0xff; 8]); // Firmware padding after Type 127.
    let report = parse_raw_smbios(&raw(&table)).unwrap();
    let bios = report.bios.unwrap();
    assert_eq!(bios.vendor, "BIOS vendor");
    assert_eq!(bios.version, "v2.0");
    assert_eq!(bios.release_date, "12/31/2025");
    let board = report.baseboard.unwrap();
    assert_eq!(board.manufacturer, "Maker");
    assert_eq!(board.product, "Board");
    assert_eq!(board.version, "Revision");
    let ram = report.memory;
    assert_eq!((ram.total_slots, ram.populated_slots), (2, 1));
    assert_eq!(ram.total_capacity_bytes, 64 << 30);
    assert_eq!(ram.tags, [DiagnosticTag::SingleChannel]);
    let first = &ram.dimms[0];
    assert_eq!(first.memory_type, "DDR5");
    assert_eq!(first.slot_locator, "DIMM_A1");
    assert_eq!(first.bank_locator, "BANK 0");
    assert_eq!(first.manufacturer.as_deref(), Some("Vendor"));
    assert_eq!(first.part_number.as_deref(), Some("A"));
    assert_eq!(first.rated_speed_mts, Some(72000));
    assert_eq!(first.configured_speed_mts, Some(68000));
    let empty = &ram.dimms[1];
    assert!(!empty.populated);
    assert_eq!(empty.rated_speed_mts, None);
    assert_eq!(empty.configured_speed_mts, None);
    assert_eq!(empty.capacity_bytes, 0);
}

#[test]
fn smbios_2x_short_device_uses_kib_and_never_reads_into_strings() {
    let mut table = structure(17, 0x15);
    table[0x0c..0x0e].copy_from_slice(&0x8100u16.to_le_bytes());
    table[0x10..0x13].copy_from_slice(&[1, 9, 0x18]);
    table.extend(b"Memory\0\0");
    let mut bytes = raw(&table);
    bytes[1..3].copy_from_slice(&[2, 1]);
    let ram = parse_raw_smbios(&bytes).unwrap().memory;
    let dimm = &ram.dimms[0];
    assert_eq!(dimm.memory_type, "DDR3");
    assert_eq!(dimm.capacity_bytes, 256 * 1024);
    assert_eq!(dimm.slot_locator, "Memory");
    assert!(dimm.bank_locator.is_empty());
    assert_eq!(dimm.manufacturer, None);
    assert_eq!(dimm.rated_speed_mts, None);
    assert_eq!(dimm.configured_speed_mts, None);
    assert!(ram.tags.is_empty());
}

#[test]
fn mismatch_requires_conflicting_observed_values() {
    let a = memory(8192, 3200, 3200, "A");
    let unknown = memory(0xffff, 0, 0, "  ");
    for b in [
        memory(4096, 3200, 3200, "A"),
        memory(8192, 3200, 3200, "B"),
        memory(8192, 2933, 2933, "A"),
    ] {
        let ram = topology(&[unknown.clone(), a.clone(), b]);
        assert_eq!(ram.tags, [DiagnosticTag::DimmMismatch]);
    }
    let ram = topology(&[a, unknown, memory(8192, 3200, 2933, "  A ")]);
    assert_eq!(ram.populated_slots, 3);
    assert_eq!(ram.total_capacity_bytes, 16 << 30);
    assert!(ram.tags.is_empty());
}

#[test]
fn clock_tag_checks_each_populated_dimm_and_needs_both_readings() {
    for (kind, rated, configured, tagged) in [
        (0x1a, 3200, 2133, true),
        (0x1a, 3200, 2400, true),
        (0x1a, 2400, 2400, false),
        (0x1a, 3200, 2933, false),
        (0x22, 5600, 4800, true),
        (0x22, 5600, 5200, false),
        (0x22, 0, 4800, false),
        (0x22, 5600, 0, false),
        (0x22, 0xffff, 4800, false),
        (0x22, 5600, 0xffff, false),
    ] {
        let mut test = memory(4096, rated, configured, "A");
        test[0x12] = kind;
        let ram = topology(&[memory(4096, rated, rated, "A"), test]);
        assert_eq!(ram.tags.contains(&DiagnosticTag::RamBaseClock), tagged);
    }
}

#[test]
fn extended_and_non_extended_fields_are_independent() {
    let mut a = memory(2048, 0xffff, 4800, "A");
    a[0x12] = 0x1e;
    a[0x1c..0x20].copy_from_slice(&65536u32.to_le_bytes());
    a[0x54..0x58].copy_from_slice(&6400u32.to_le_bytes());
    a[0x58..0x5c].copy_from_slice(&70000u32.to_le_bytes());
    let mut b = memory(2048, 6400, 0xffff, "A");
    b[0x12] = 0x23;
    b[0x58..0x5c].copy_from_slice(&6000u32.to_le_bytes());
    let ram = topology(&[a, b]);
    assert_eq!(ram.total_capacity_bytes, 4 << 30);
    assert_eq!(ram.dimms[0].memory_type, "LPDDR4");
    assert_eq!(ram.dimms[1].memory_type, "LPDDR5");
    assert_eq!(ram.dimms[0].rated_speed_mts, Some(6400));
    assert_eq!(ram.dimms[0].configured_speed_mts, Some(4800));
    assert_eq!(ram.dimms[1].configured_speed_mts, Some(6000));
    assert!(ram.tags.is_empty());
}

#[test]
fn rejects_truncation_at_every_boundary_and_out_of_envelope_terminator() {
    let dev = memory(8192, 3200, 2133, "A");
    let bytes = raw(&dev);
    for n in 0..bytes.len() {
        assert!(parse_raw_smbios(&bytes[..n]).is_err());
    }
    for n in 0..dev.len() {
        let mut bytes = raw(&dev[..n]);
        bytes.extend(&dev[n..]); // Bytes after Length cannot complete the record.
        assert!(parse_raw_smbios(&bytes).is_err());
    }
    for len in 0..=u8::MAX {
        let bytes = raw(&[17, len, 1, 0, 0, 0]);
        assert!(parse_raw_smbios(&bytes).is_err());
    }
    assert!(parse_raw_smbios(&[0xff; 8]).is_err());
}

#[test]
fn truncated_extended_fields_cannot_borrow_strings_or_the_next_structure() {
    let mut dimm = memory(0x7fff, 0xffff, 0xffff, "A");
    dimm.truncate(0x1f);
    dimm[1] = 0x1f;
    dimm.extend(b"A\0B\0C\0D\0\0");
    dimm.extend(END);
    let report = parse_raw_smbios(&raw(&dimm)).unwrap();
    assert_eq!(report.warnings, ["SMBIOS:UnknownCapacity"]);
    let dimm = &report.memory.dimms[0];
    assert!(dimm.populated);
    assert_eq!(dimm.capacity_bytes, 0);
    assert_eq!(dimm.rated_speed_mts, None);
    assert_eq!(dimm.configured_speed_mts, None);
}

#[test]
fn rejects_capacity_overflow() {
    let mut dimm = memory(0x7fff, 0, 0, "A");
    dimm[0x1c..0x20].copy_from_slice(&0x7fff_ffffu32.to_le_bytes());
    let err = parse_raw_smbios(&raw(&dimm.repeat(8193))).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn firmware_read_retries_growth_truncates_shrink_and_propagates_denial() {
    let data = raw(&END);
    let result = fetch(|buffer| match buffer {
        None => Ok(8),
        Some(b) if b.len() == 8 => Ok(32),
        Some(b) => {
            b[..data.len()].copy_from_slice(&data);
            Ok(data.len())
        }
    })
    .unwrap();
    assert_eq!(result, data);
    assert!(fetch(|_| Ok(usize::MAX)).is_err());
    assert!(fetch(|b| Ok(b.map_or(8, |b| b.len() + 1))).is_err());
    let err = fetch(|_| Err(io::ErrorKind::PermissionDenied.into())).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
}
