use super::*;

fn page_bytes(first: i64, size: i64, bits: &[u8]) -> Vec<u8> {
    let mut out = first.to_le_bytes().to_vec();
    out.extend(size.to_le_bytes());
    out.extend(bits);
    out
}

#[test]
fn rounded_down_lcn_and_padding_bits_do_not_shift_runs() {
    let mut page = Page::default();
    let data = page_bytes(8, 12, &[0b11110000, 0b11111011]);
    assert_eq!(page.load(&data, 4096, 10, 20).unwrap(), 20);
    assert_eq!(page.run(10).unwrap(), (12, false));
    assert_eq!(page.run(12).unwrap(), (18, true));
    assert_eq!(page.run(18).unwrap(), (19, false));
    assert_eq!(page.run(19).unwrap(), (20, true));
    assert!(page.run(20).is_err());
}

#[test]
fn page_rejects_out_of_extent_or_non_advancing_data() {
    let mut page = Page::default();
    for data in [
        vec![0; 15],
        page_bytes(-1, 1, &[1]),
        page_bytes(0, -1, &[1]),
        page_bytes(0, 11, &[1]),
        page_bytes(9, 1, &[1]),
        page_bytes(0, 12, &[1, 1]),
    ] {
        assert!(page.load(&data, 0, 8, 11).is_err());
    }
}

#[test]
fn allocation_intervals_are_shifted_to_physical_bytes_and_holes_are_skipped() {
    // The synthetic page already covers the requested LCNs. An event stands
    // in for the handle, so this fixture never opens a physical disk.
    let volume = super::super::Operation::new(512).unwrap().event;
    let mut page = Page::default();
    page.load(&page_bytes(0, 4, &[0b0110]), 8192, 0, 4).unwrap();
    let bitmap = Bitmap {
        volume,
        base: 8192,
        cluster: 4096,
        total_clusters: Some(4),
    };
    let mut map = AllocationMap {
        parts: vec![
            Partition {
                bytes: 4096..24576,
                bitmap: Some(bitmap),
            },
            Partition {
                bytes: 28672..32768,
                bitmap: None,
            },
        ],
        page,
        cached_run: None,
    };
    let mut warnings = Vec::new();
    assert_eq!(map.span(0, 32768, &mut warnings), (4096, false)); // unpartitioned
    assert_eq!(map.span(4096, 32768, &mut warnings), (8192, true)); // reserved prefix
    assert_eq!(map.span(8192, 32768, &mut warnings), (12288, false));
    assert_eq!(map.span(12288, 16384, &mut warnings), (16384, true));
    assert_eq!(map.span(16384, 32768, &mut warnings), (20480, true));
    assert_eq!(map.span(20480, 32768, &mut warnings), (24576, false));
    assert_eq!(map.span(24576, 32768, &mut warnings), (28672, false));
    assert_eq!(map.span(28672, 32768, &mut warnings), (32768, true)); // unmounted
    assert!(warnings.is_empty());
    assert!(map.cached_run.is_some());
    map.begin_verification();
    assert!(map.cached_run.is_none());
    assert!(map.page.bits.is_empty() && map.page.lcns.is_empty());
}

#[test]
fn extent_rejects_spans_wrong_disk_and_truncated_output() {
    let mut reply = [0u8; 32];
    reply[..4].copy_from_slice(&1u32.to_le_bytes());
    reply[8..12].copy_from_slice(&7u32.to_le_bytes());
    reply[16..24].copy_from_slice(&4096u64.to_le_bytes());
    reply[24..32].copy_from_slice(&8192u64.to_le_bytes());
    assert_eq!(extent(&reply, 7).unwrap(), 4096..12288);
    assert!(extent(&reply, 3).is_err());
    assert!(extent(&reply[..31], 7).is_err());
    reply[0] = 2;
    assert!(extent(&reply, 7).is_err());
}

#[test]
fn malformed_partition_layout_rejects_overlapping_or_misaligned_partitions() {
    let base = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    let stride = size_of::<PARTITION_INFORMATION_EX>();
    let mut layout = vec![0u8; base + 2 * stride];
    layout[4] = 2;
    for n in 0..2 {
        let i = base + n * stride;
        layout[i + 8..i + 16].copy_from_slice(&(4096u64 * (n as u64 + 1)).to_le_bytes());
        layout[i + 16..i + 24].copy_from_slice(&4096u64.to_le_bytes());
        layout[i + 24] = n as u8 + 1;
    }
    assert_eq!(
        partition_ranges(&layout, 12288, 512).unwrap(),
        [4096..8192, 8192..12288]
    );
    assert!(partition_ranges(&layout[..layout.len() - 1], 12288, 512).is_err());
    layout[base + 8] = 1;
    assert!(partition_ranges(&layout, 12288, 512).is_err());
    layout[base + 8] = 0;
    layout[base + stride + 8..base + stride + 16].copy_from_slice(&4096u64.to_le_bytes());
    assert!(partition_ranges(&layout, 12288, 512).is_err());
}
