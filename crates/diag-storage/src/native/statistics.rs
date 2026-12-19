//! Device Statistics log 04h. Only use this optional path on direct ATA
//! drives with a valid SMART page. SMART attribute F2 has no universal unit.
use super::{device::AtaPage, query_error};
use diag_model::{AtaDeviceStatistics, AtaSmartData, DriveMediaKind, DriveStorageReport};
use std::{
    collections::BTreeMap,
    io,
    time::{Duration, Instant},
};

const RETRY: Duration = Duration::from_secs(60);
const SOURCE: &str = "StorageDeviceProtocolSpecificProperty:ATA:04:01";

/// Cache capabilities, never successful numeric readings. A replacement at
/// the same index must pass discovery again, even within the retry period.
struct Probe {
    model: String,
    serial: String,
    firmware: String,
    sector_size: u32,
    capacity_bytes: u64,
    until: Instant,
    failure: Option<AtaDeviceStatistics>,
}

#[derive(Default)]
pub(crate) struct StatisticsCache(BTreeMap<u32, Probe>);

impl StatisticsCache {
    pub(crate) fn retain(&mut self, indices: &[u32]) {
        self.0.retain(|index, _| indices.contains(index));
    }
}

fn sector_size_valid(bytes: u32) -> bool {
    bytes.is_power_of_two() && (512..=65536).contains(&bytes)
}

pub(super) fn has_verified_writes(smart: &AtaSmartData, bytes: u32) -> bool {
    sector_size_valid(bytes)
        && smart
            .device_statistics
            .as_ref()
            .is_some_and(|s| s.logical_sectors_written.is_some())
}

pub(super) fn attach(
    drive: &DriveStorageReport,
    smart: &mut AtaSmartData,
    cache: Option<&mut StatisticsCache>,
    mut query: impl FnMut(AtaPage) -> io::Result<Vec<u8>>,
) {
    if !matches!(
        drive.media_kind,
        DriveMediaKind::Hdd | DriveMediaKind::SataSsd
    ) {
        return;
    }
    let now = Instant::now();
    let recent = cache
        .as_ref()
        .and_then(|c| c.0.get(&drive.device_index))
        .filter(|probe| {
            now < probe.until
                && probe.model == drive.model
                && probe.serial == drive.serial
                && probe.firmware == drive.firmware
                && probe.sector_size == drive.sector_size
                && probe.capacity_bytes == drive.capacity_bytes
        });
    if let Some(error) = recent.and_then(|probe| probe.failure.as_ref()) {
        smart.device_statistics = Some(error.clone());
        return;
    }
    // With no serial, do not skip support checks on the next successful
    // sample. Throttle failures even if the device hides its serial.
    let discover = recent.is_none() || drive.serial.trim().is_empty();
    let mut stats =
        read_statistics(discover, &mut query).unwrap_or_else(|error| AtaDeviceStatistics {
            error: Some(error),
            ..Default::default()
        });
    let available = stats.logical_sectors_read.is_some() || stats.logical_sectors_written.is_some();
    if let Some(cache) = cache
        && (discover || !available)
    {
        cache.0.insert(
            drive.device_index,
            Probe {
                model: drive.model.clone(),
                serial: drive.serial.clone(),
                firmware: drive.firmware.clone(),
                sector_size: drive.sector_size,
                capacity_bytes: drive.capacity_bytes,
                until: now + RETRY,
                failure: (!available).then(|| stats.clone()),
            },
        );
    }
    if sector_size_valid(drive.sector_size) {
        let tb = |sectors: u64| sectors as f64 * f64::from(drive.sector_size) / 1e12;
        smart.total_host_reads_tb = stats.logical_sectors_read.map(tb);
        if let Some(sectors) = stats.logical_sectors_written {
            smart.total_host_writes_tb = Some(tb(sectors));
        }
    } else if available {
        stats.error = Some("LogicalSectorSizeUnknown".into());
    }
    smart.device_statistics = Some(stats);
}

fn read_statistics(
    discover: bool,
    query: &mut impl FnMut(AtaPage) -> io::Result<Vec<u8>>,
) -> Result<AtaDeviceStatistics, String> {
    let mut sector = |page| -> Result<[u8; 512], String> {
        query(page)
            .map_err(|e| format!("{page:?}:{}", query_error(&e)))?
            .try_into()
            .map_err(|_| format!("{page:?}:InvalidLength"))
    };
    if discover {
        let identify = sector(AtaPage::Identify)?;
        let features = u16::from_le_bytes([identify[168], identify[169]]);
        // ACS IDENTIFY DEVICE word 84 bits 15:14 establish validity. Bit 5
        // advertises General Purpose Logging (READ LOG EXT).
        if features >> 14 != 1 {
            return Err("GeneralPurposeLoggingUnknown".into());
        }
        if features & 0x20 == 0 {
            return Err("GeneralPurposeLoggingUnsupported".into());
        }
        let directory = sector(AtaPage::LogDirectory)?;
        let count = u16::from_le_bytes([directory[8], directory[9]]);
        if directory[..2] != [1, 0] || count == u16::MAX {
            return Err("LogDirectory:InvalidData".into());
        }
        if count < 2 {
            return Err("DeviceStatisticsUnavailable".into());
        }
        let pages = sector(AtaPage::SupportedStatistics)?;
        if !page_header(&pages, 0) || pages[8] == 0 {
            return Err("SupportedStatistics:InvalidData".into());
        }
        if !pages[9..9 + usize::from(pages[8])].contains(&1) {
            return Err("GeneralStatisticsUnsupported".into());
        }
    }
    let page = sector(AtaPage::GeneralStatistics)?;
    if !page_header(&page, 1) {
        return Err("GeneralStatistics:InvalidData".into());
    }
    // Flags in bits 63:61 must indicate supported, valid, non-normalized.
    // Only the low 48 bits of these two statistics count logical sectors.
    let count = |offset: usize| {
        let entry = &page[offset..offset + 8];
        (entry[7] & 0xe0 == 0xc0 && entry[6] == 0).then(|| {
            let mut raw = [0; 8];
            raw[..6].copy_from_slice(&entry[..6]);
            u64::from_le_bytes(raw)
        })
    };
    let logical_sectors_written = count(0x18);
    let logical_sectors_read = count(0x28);
    Ok(AtaDeviceStatistics {
        logical_sectors_read,
        logical_sectors_written,
        source: Some(SOURCE.into()),
        error: (logical_sectors_read.is_none() && logical_sectors_written.is_none())
            .then(|| "NoValidSectorCounters".into()),
    })
}

fn page_header(page: &[u8; 512], number: u8) -> bool {
    !matches!(u16::from_le_bytes([page[0], page[1]]), 0 | u16::MAX) && page[2] == number
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive() -> DriveStorageReport {
        DriveStorageReport {
            sector_size: 512,
            serial: "drive-1".into(),
            media_kind: DriveMediaKind::Hdd,
            ..Default::default()
        }
    }

    fn data(page: AtaPage) -> Vec<u8> {
        let mut bytes = vec![0; 512];
        bytes[0] = 1;
        match page {
            AtaPage::Identify => bytes[168..170].copy_from_slice(&0x4020u16.to_le_bytes()),
            AtaPage::LogDirectory => bytes[8] = 8,
            AtaPage::SupportedStatistics => bytes[8..11].copy_from_slice(&[2, 1, 3]),
            AtaPage::GeneralStatistics => {
                bytes[2] = 1;
                bytes[0x18..0x20].copy_from_slice(&(1_953_125_000u64 | 0xc0 << 56).to_le_bytes());
                bytes[0x28..0x30].copy_from_slice(&(3_906_250_000u64 | 0xd0 << 56).to_le_bytes());
            }
        }
        bytes
    }

    #[test]
    fn standard_counts_use_logical_sector_size_and_override_only_verified_writes() {
        for (sector_size, expected) in [(512, 1.), (4096, 8.)] {
            let mut smart = AtaSmartData {
                total_host_writes_tb: Some(0.5),
                ..Default::default()
            };
            let drive = DriveStorageReport {
                sector_size,
                ..drive()
            };
            attach(&drive, &mut smart, None, |page| Ok(data(page)));
            assert_eq!(smart.total_host_writes_tb, Some(expected));
            assert_eq!(smart.total_host_reads_tb, Some(2. * expected));
            assert!(has_verified_writes(&smart, sector_size));
            let stats = smart.device_statistics.unwrap();
            assert_eq!(stats.logical_sectors_read, Some(3_906_250_000));
            assert_eq!(stats.logical_sectors_written, Some(1_953_125_000));
            assert_eq!(stats.error, None);
        }
        for sector_size in [0, 511, 1536, 131072] {
            let drive = DriveStorageReport {
                sector_size,
                ..drive()
            };
            let mut smart = AtaSmartData::default();
            attach(&drive, &mut smart, None, |page| Ok(data(page)));
            assert!(!has_verified_writes(&smart, sector_size));
            assert_eq!(smart.total_host_writes_tb, None);
            assert_eq!(smart.total_host_reads_tb, None);
            assert_eq!(
                smart.device_statistics.unwrap().error.as_deref(),
                Some("LogicalSectorSizeUnknown")
            );
        }
    }

    #[test]
    fn missing_invalid_or_normalized_statistics_never_fake_an_lba_count() {
        for flag in [0, 0x40, 0x80, 0xe0, 0xff] {
            let mut smart = AtaSmartData {
                total_host_writes_tb: Some(0.5),
                ..Default::default()
            };
            attach(&drive(), &mut smart, None, |page| {
                let mut bytes = data(page);
                if page == AtaPage::GeneralStatistics {
                    bytes[0x1f] = flag;
                    bytes[0x28..0x2e].fill(0);
                }
                Ok(bytes)
            });
            assert_eq!(smart.total_host_writes_tb, Some(0.5));
            assert!(!has_verified_writes(&smart, 512));
            assert_eq!(smart.total_host_reads_tb, Some(0.0));
            assert_eq!(
                smart.device_statistics.unwrap().logical_sectors_written,
                None
            );
        }
    }

    #[test]
    fn fresh_page_counters_keep_high_bits_and_do_not_cross_drive_changes() {
        let mut cache = StatisticsCache::default();
        let mut disk = drive();
        attach(
            &disk,
            &mut AtaSmartData::default(),
            Some(&mut cache),
            |page| Ok(data(page)),
        );
        let mut smart = AtaSmartData::default();
        attach(&disk, &mut smart, Some(&mut cache), |page| {
            assert_eq!(page, AtaPage::GeneralStatistics);
            let mut bytes = data(page);
            bytes[0x28..0x2e].copy_from_slice(&5_000_000_123u64.to_le_bytes()[..6]);
            bytes[0x18..0x1e].copy_from_slice(&6_000_000_456u64.to_le_bytes()[..6]);
            Ok(bytes)
        });
        let stats = smart.device_statistics.unwrap();
        assert_eq!(stats.logical_sectors_read, Some(5_000_000_123));
        assert_eq!(stats.logical_sectors_written, Some(6_000_000_456));
        disk.capacity_bytes = 2_000_000_000;
        attach(
            &disk,
            &mut AtaSmartData::default(),
            Some(&mut cache),
            |page| {
                assert_eq!(page, AtaPage::Identify);
                Err(io::Error::from_raw_os_error(5))
            },
        );
    }

    #[test]
    fn capability_checks_stop_on_denial_bad_sectors_and_unadvertised_pages() {
        for (last, offset, value) in [
            (AtaPage::Identify, 169, 0),
            (AtaPage::Identify, 168, 0),
            (AtaPage::LogDirectory, 0, 0),
            (AtaPage::LogDirectory, 8, 1),
            (AtaPage::SupportedStatistics, 9, 5),
            (AtaPage::GeneralStatistics, 2, 0),
        ] {
            let mut stopped = false;
            let result = read_statistics(true, &mut |page| {
                assert!(!stopped);
                let mut data = data(page);
                if page == last {
                    data[offset] = value;
                    stopped = true;
                }
                Ok(data)
            });
            assert!(stopped && result.is_err());
        }
        for len in [0, 1, 511, 513] {
            assert!(read_statistics(true, &mut |_| Ok(vec![1; len])).is_err());
        }
        let mut wrong_bus = drive();
        wrong_bus.media_kind = DriveMediaKind::Unknown;
        attach(&wrong_bus, &mut AtaSmartData::default(), None, |_| {
            panic!("unexpected query")
        });
    }

    #[test]
    fn cache_retries_failures_on_expiry_or_replacement_and_never_replays_values() {
        let mut cache = StatisticsCache::default();
        let mut drive = drive();
        let mut smart = AtaSmartData::default();
        attach(&drive, &mut smart, Some(&mut cache), |_| {
            Err(io::Error::from_raw_os_error(5))
        });
        assert!(
            smart
                .device_statistics
                .unwrap()
                .error
                .unwrap()
                .contains("AccessDenied")
        );
        let mut fresh = AtaSmartData::default();
        attach(&drive, &mut fresh, Some(&mut cache), |_| {
            panic!("repeated denied query")
        });
        assert_eq!(fresh.total_host_reads_tb, None);
        cache.0.get_mut(&0).unwrap().until = Instant::now();
        attach(&drive, &mut fresh, Some(&mut cache), |page| Ok(data(page)));
        assert_eq!(fresh.total_host_reads_tb, Some(2.));
        let mut lost = AtaSmartData::default();
        attach(&drive, &mut lost, Some(&mut cache), |page| {
            assert_eq!(page, AtaPage::GeneralStatistics);
            Err(io::Error::from_raw_os_error(5))
        });
        assert_eq!(lost.total_host_reads_tb, None);
        drive.serial = "drive-2".into();
        attach(&drive, &mut lost, Some(&mut cache), |page| Ok(data(page)));
        assert_eq!(lost.total_host_reads_tb, Some(2.));
        cache.retain(&[]);
        assert!(cache.0.is_empty());
    }
}
