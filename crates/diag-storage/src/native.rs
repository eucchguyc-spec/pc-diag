//! Windows storage inventory and read-only telemetry. Entry points return
//! partial reports on denied/unsupported operations and never start a device
//! self-test unless the caller sets start on the explicit self-test path.
mod decode;
mod device;
mod enumerate;
mod statistics;
pub(crate) use statistics::StatisticsCache;
#[cfg(test)]
mod tests;

use decode::{dword, field, invalid};
use device::{Ata, Device, Nvme, Request};
use diag_model::{DriveMediaKind, DriveStorageReport, SelfTestRecord};
use std::io;
use windows::Win32::Storage::FileSystem::{BusTypeAta, BusTypeNvme, BusTypeSata};

fn empty(index: u32) -> DriveStorageReport {
    DriveStorageReport {
        device_index: index,
        device_path: format!(r"\\.\PhysicalDrive{index}"),
        ..Default::default()
    }
}

fn optional<T>(report: &mut DriveStorageReport, source: &str, value: io::Result<T>) -> Option<T> {
    value
        .inspect_err(|err| {
            report
                .warnings
                .push(format!("{source}:{}", query_error(err)))
        })
        .ok()
}

fn test_record(code: &str) -> SelfTestRecord {
    SelfTestRecord {
        last_status: code.into(),
        ..Default::default()
    }
}

fn classify(bus: u32, seek: Option<bool>) -> DriveMediaKind {
    if bus == BusTypeNvme.0 as u32 {
        DriveMediaKind::Nvme
    } else if seek == Some(true) {
        DriveMediaKind::Hdd
    } else if ata_bus(bus) && seek == Some(false) {
        DriveMediaKind::SataSsd
    } else {
        DriveMediaKind::Unknown
    }
}

fn ata_bus(bus: u32) -> bool {
    bus == BusTypeSata.0 as u32 || bus == BusTypeAta.0 as u32
}

fn descriptor(device: &Device) -> io::Result<Vec<u8>> {
    let mut desc = device.query(Request::Identity)?;
    let size = dword(&desc, 4)? as usize;
    if !(36..=desc.len()).contains(&size) {
        return Err(invalid());
    }
    desc.truncate(size);
    Ok(desc)
}

fn descriptor_identity(report: &mut DriveStorageReport, desc: &[u8]) -> u32 {
    report.model = decode::descriptor_string(desc, 16);
    report.firmware = decode::descriptor_string(desc, 20);
    report.serial = decode::descriptor_string(desc, 24);
    dword(desc, 28).unwrap_or_default()
}

fn read_descriptor(report: &mut DriveStorageReport, device: &Device) -> u32 {
    let mut bus = 0;
    if let Some(desc) = optional(report, "StorageDeviceProperty", descriptor(device)) {
        bus = descriptor_identity(report, &desc);
    }
    let adapter = device
        .query(Request::Adapter)
        .and_then(|d| d.get(24).copied().ok_or_else(invalid));
    if let Some(adapter) = optional(report, "StorageAdapterProperty", adapter)
        && bus == 0
    {
        bus = u32::from(adapter);
    }
    bus
}

fn read_geometry(report: &mut DriveStorageReport, device: &Device, bus: u32) {
    let seek = device
        .query(Request::SeekPenalty)
        .and_then(|d| match d.get(8) {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(invalid()),
        });
    report.media_kind = classify(
        bus,
        optional(report, "StorageDeviceSeekPenaltyProperty", seek),
    );
    let geometry = device.query(Request::Geometry).and_then(|d| {
        let sector = dword(&d, 20)?;
        let bytes = i64::from_le_bytes(field(&d, 24)?);
        if bytes <= 0 {
            return Err(invalid());
        }
        Ok((sector, bytes as u64))
    });
    if let Some((sector, bytes)) = optional(report, "DiskGeometry", geometry) {
        report.capacity_bytes = bytes;
        report.sector_size = sector;
    }
    if let Ok(logical) = device.query(Request::Alignment).and_then(|d| dword(&d, 16))
        && logical.is_power_of_two()
        && (512..=65536).contains(&logical)
    {
        report.sector_size = logical;
    }
    if !report.sector_size.is_power_of_two() || !(512..=65536).contains(&report.sector_size) {
        report.warnings.push("SectorSize:InvalidData".into());
        report.sector_size = 0;
    }
}

fn query_error(err: &io::Error) -> String {
    match err.raw_os_error() {
        Some(5) => "AccessDenied:Win32:5".into(),
        Some(code) => format!("Win32:{code}"),
        None if err.kind() == io::ErrorKind::Other && err.get_ref().is_some() => err.to_string(),
        None => format!("{:?}", err.kind()),
    }
}

fn store_test(report: &mut DriveStorageReport, record: SelfTestRecord) {
    if let Some(error) = &record.error {
        report.warnings.push(error.clone());
    }
    report.self_test = Some(record);
}

fn nvme_status(
    oacs: io::Result<u16>,
    mut log: impl FnMut(bool) -> io::Result<Vec<u8>>,
) -> SelfTestRecord {
    let oacs = match oacs {
        Ok(value) => value,
        Err(err) => {
            return SelfTestRecord {
                error: Some(format!("NVMe:Identify:{}", query_error(&err))),
                ..test_record("CapabilityUnknown")
            };
        }
    };
    if oacs & 0x10 == 0 {
        return SelfTestRecord {
            nvme_oacs: Some(oacs),
            source: Some("NVMe:Identify".into()),
            ..test_record("Unsupported")
        };
    }

    // A failed Get Log Page does not revoke a capability in Identify Controller.
    let mut errors = Vec::new();
    for (adapter, scope) in [(false, "Device"), (true, "Adapter")] {
        match log(adapter).and_then(|page| decode::nvme_test(&page)) {
            Ok(mut test) => {
                test.nvme_oacs = Some(oacs);
                test.source = Some(format!("NVMe:06:{scope}"));
                return test;
            }
            Err(e) => errors.push(format!("NVMe:06:{scope}:{}", query_error(&e))),
        }
    }
    SelfTestRecord {
        supported: true,
        nvme_oacs: Some(oacs),
        log_readable: Some(false),
        error: Some(errors.join(",")),
        ..test_record("LogUnavailable")
    }
}

fn nvme_identity(report: &mut DriveStorageReport, device: &Device) -> io::Result<u16> {
    let id = device.nvme(Nvme::Identify)?;
    let oacs = decode::nvme_oacs(&id)?;
    let serial = decode::ascii(&id[4..24]);
    let model = decode::ascii(&id[24..64]);
    let firmware = decode::ascii(&id[64..72]);
    if !serial.is_empty() {
        report.serial = serial;
    }
    if !model.is_empty() {
        report.model = model;
    }
    if !firmware.is_empty() {
        report.firmware = firmware;
    }
    Ok(oacs)
}

fn read_nvme(device: &Device, node: Option<u32>, report: &mut DriveStorageReport) {
    if let Some(controller) = node.and_then(enumerate::pcie) {
        report.pcie_link = controller.link;
        if let Some((vendor, device)) = controller.ids {
            report.controller_vendor_id = Some(vendor);
            report.controller_device_id = Some(device);
        }
    }
    if report.pcie_link.is_none() {
        report.warnings.push("PcieLink:Unavailable".into());
    }
    let oacs = nvme_identity(report, device);
    report.nvme_smart = optional(
        report,
        "NVMe:02",
        device
            .nvme(Nvme::Smart)
            .and_then(|p| decode::nvme_smart(&p)),
    );
    report.nvme_error_log = optional(
        report,
        "NVMe:01",
        device
            .nvme(Nvme::Errors)
            .and_then(|p| decode::nvme_errors(&p)),
    )
    .unwrap_or_default();
    let record = nvme_status(oacs, |adapter| {
        device.query(Request::Nvme(Nvme::TestLog, adapter))
    });
    store_test(report, record);
}

// Try the metadata handle first. Only open a separate control handle if the
// stack cannot return a valid sector through SMART_RCV_DRIVE_DATA_EX.
struct AtaReader<'a> {
    meta: &'a Device,
    index: u32,
    control: std::cell::OnceCell<io::Result<Device>>,
}

impl<'a> AtaReader<'a> {
    fn new(meta: &'a Device, index: u32) -> Self {
        Self {
            meta,
            index,
            control: Default::default(),
        }
    }

    fn read<T>(
        &self,
        op: Ata,
        parse: impl FnMut(&[u8]) -> io::Result<T>,
    ) -> Result<(T, &'static str), String> {
        read_ata_page(
            op,
            |request| {
                if matches!(request, Request::Ata(_)) {
                    let control = self
                        .control
                        .get_or_init(|| Device::smart_control(self.index));
                    match control {
                        Ok(device) => device.query(request),
                        Err(err) => Err(io::Error::other(format!("Control:{}", query_error(err)))),
                    }
                } else {
                    self.meta.query(request)
                }
            },
            parse,
        )
    }
}

fn read_ata_page<T>(
    op: Ata,
    mut query: impl FnMut(Request) -> io::Result<Vec<u8>>,
    mut parse: impl FnMut(&[u8]) -> io::Result<T>,
) -> Result<(T, &'static str), String> {
    let mut failures = Vec::new();
    let name = match op {
        Ata::Attributes => "D0",
        Ata::Thresholds => "D1",
        Ata::TestLog => "D5",
    };
    for (request, source) in [
        (Request::Receive(op), "SMART_RCV_DRIVE_DATA_EX"),
        (Request::Ata(op), "IOCTL_ATA_PASS_THROUGH"),
        (Request::PredictFailure, "IOCTL_STORAGE_PREDICT_FAILURE"),
    ] {
        let predict = matches!(request, Request::PredictFailure);
        if predict && !matches!(op, Ata::Attributes) {
            break;
        }
        let result = query(request).and_then(|data| {
            if predict {
                parse(data.get(4..516).ok_or_else(invalid)?)
            } else {
                parse(&data)
            }
        });
        match result {
            Ok(value) => return Ok((value, source)),
            Err(e) => failures.push(format!("ATA:{name}:{source}:{}", query_error(&e))),
        }
    }
    Err(failures.join(","))
}

fn read_ata(meta: &Device, report: &mut DriveStorageReport) {
    let reader = AtaReader::new(meta, report.device_index);
    let ssd = report.media_kind == DriveMediaKind::SataSsd;
    let ((mut smart, data), source) = match reader.read(Ata::Attributes, |page| {
        Ok((decode::ata_smart(page, ssd)?, page.to_vec()))
    }) {
        Ok(data) => data,
        Err(error) => {
            store_test(
                report,
                SelfTestRecord {
                    error: Some(error),
                    ..test_record("CapabilityUnknown")
                },
            );
            return;
        }
    };
    smart.source = Some(source.into());
    match reader.read(Ata::Thresholds, |page| {
        decode::distinct_page(page, &data)?;
        decode::thresholds(page, &mut smart)
    }) {
        Ok(((), source)) => smart.threshold_source = Some(source.into()),
        Err(error) => report.warnings.push(error),
    }
    statistics::attach(report, &mut smart, None, |page| {
        meta.query(Request::AtaProperty(page))
    });
    if smart.total_host_writes_tb.is_some()
        && !statistics::has_verified_writes(&smart, report.sector_size)
    {
        report.warnings.push("ATA:F1:Assumed512ByteLba".into());
    }
    if smart.wear_level_used_pct.is_some() {
        report
            .warnings
            .push("ATA:E7/E9:AssumedNormalizedLife".into());
    }
    report.ata_smart = Some(smart);

    let test = ata_status(&data, source, || {
        reader.read(Ata::TestLog, |page| {
            decode::distinct_page(page, &data)?;
            decode::ata_test(&data, Some(page))
        })
    });
    store_test(report, test);
}

fn ata_status(
    attributes: &[u8],
    source: &str,
    log: impl FnOnce() -> Result<(SelfTestRecord, &'static str), String>,
) -> SelfTestRecord {
    let Ok(mut status) = decode::ata_test(attributes, None) else {
        return SelfTestRecord {
            error: Some("ATA:D0:InvalidData".into()),
            ..test_record("CapabilityUnknown")
        };
    };
    status.source = Some(source.into());
    if !status.supported {
        status.last_status = "Unsupported".into();
        return status;
    }
    match log() {
        Ok((mut test, source)) => {
            test.source = Some(source.into());
            test
        }
        Err(error) => {
            // D0 code zero also means "never tested". D5 is required to
            // distinguish an empty log from a recorded successful test.
            status.log_readable = Some(false);
            status.error = Some(error);
            if !matches!(attributes[363] >> 4, 1..=8) {
                status.last_status = "LogUnavailable".into();
            }
            status
        }
    }
}

fn read_disk(index: u32, node: Option<u32>) -> io::Result<DriveStorageReport> {
    let device = Device::metadata(index)?;
    let mut report = empty(index);
    let bus = read_descriptor(&mut report, &device);
    read_geometry(&mut report, &device, bus);
    if report.media_kind == DriveMediaKind::Nvme {
        read_nvme(&device, node, &mut report);
    } else if ata_bus(bus) {
        read_ata(&device, &mut report);
    } else {
        report.warnings.push("SMART:UnsupportedBus".into());
    }
    Ok(report)
}

pub(crate) fn list() -> io::Result<Vec<DriveStorageReport>> {
    let disks = enumerate::disks()?;
    Ok(disks
        .into_iter()
        .map(|(index, node)| {
            read_disk(index, node).unwrap_or_else(|err| {
                let mut report = empty(index);
                report.warnings.push(format!("Open:{}", query_error(&err)));
                report
            })
        })
        .collect())
}

pub(crate) fn inspect(index: u32) -> io::Result<DriveStorageReport> {
    let node = enumerate::disks()
        .ok()
        .and_then(|d| d.get(&index).copied().flatten());
    read_disk(index, node)
}

/// Controller serials can be shared by two NVMe namespaces. Check present
/// peers using only identity queries, without opening their SMART controls.
pub(crate) fn duplicate_serial(drive: &DriveStorageReport) -> io::Result<bool> {
    let disks = enumerate::disks()?;
    for index in disks.keys().copied().filter(|&i| i != drive.device_index) {
        let Ok(device) = Device::metadata(index) else {
            continue;
        };
        let mut other = empty(index);
        let bus = read_descriptor(&mut other, &device);
        if other.serial.eq_ignore_ascii_case(&drive.serial) {
            return Ok(true);
        }
        if bus == BusTypeNvme.0 as u32
            && let Ok(id) = device.nvme(Nvme::Identify)
            && let Some(raw) = id.get(4..24)
            && decode::ascii(raw).eq_ignore_ascii_case(&drive.serial)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Read identity, health and ATA counters without PCI traversal, error logs,
/// self-test history or any request to start a test. Never reuse the previous
/// sample if access fails or a different drive is now present at this index.
pub(crate) fn sensor_read(
    index: u32,
    cache: &mut StatisticsCache,
) -> io::Result<DriveStorageReport> {
    let meta = Device::metadata(index)?;
    let mut report = empty(index);
    let bus = read_descriptor(&mut report, &meta);
    read_geometry(&mut report, &meta, bus);
    if report.media_kind == DriveMediaKind::Nvme {
        report.nvme_smart = meta
            .nvme(Nvme::Smart)
            .and_then(|p| decode::nvme_smart(&p))
            .ok();
    } else if ata_bus(bus) {
        let ssd = report.media_kind == DriveMediaKind::SataSsd;
        report.ata_smart = AtaReader::new(&meta, index)
            .read(Ata::Attributes, |p| decode::ata_smart(p, ssd))
            .ok()
            .map(|(mut smart, source)| {
                smart.source = Some(source.into());
                statistics::attach(&report, &mut smart, Some(cache), |page| {
                    meta.query(Request::AtaProperty(page))
                });
                smart
            });
    }
    Ok(report)
}

pub(crate) fn sensor_indices() -> io::Result<Vec<u32>> {
    Ok(enumerate::disks()?.into_keys().collect())
}

pub(crate) fn temperature(index: u32, kind: DriveMediaKind) -> Option<i32> {
    let meta = Device::metadata(index).ok()?;
    let smart = match kind {
        DriveMediaKind::Nvme => meta
            .nvme(Nvme::Smart)
            .ok()
            .and_then(|p| decode::nvme_smart(&p).ok())
            .and_then(|s| s.temperature_c),
        DriveMediaKind::SataSsd | DriveMediaKind::Hdd
            if descriptor(&meta)
                .and_then(|d| dword(&d, 28))
                .is_ok_and(ata_bus) =>
        {
            AtaReader::new(&meta, index)
                .read(Ata::Attributes, |p| decode::ata_smart(p, false))
                .ok()
                .and_then(|(s, _)| s.temperature_c)
        }
        _ => None,
    };
    smart.or_else(|| {
        let bytes = meta.query(Request::Temperature).ok()?;
        let count = u16::from_le_bytes(field(&bytes, 12).ok()?);
        let temp = i16::from_le_bytes(field(&bytes, 26).ok()?);
        (count > 0 && temp != i16::MIN).then_some(i32::from(temp))
    })
}

fn maybe_start(
    mut status: SelfTestRecord,
    start: bool,
    issue_short: impl FnOnce() -> io::Result<Vec<u8>>,
) -> io::Result<SelfTestRecord> {
    if start && status.supported && !status.in_progress {
        if let Some(error) = &status.error {
            return Err(io::Error::other(error.clone()));
        }
        issue_short()?;
        status.in_progress = true;
        status.progress_pct = None;
        status.last_status = "Started".into();
        status.last_lba = None;
        status.last_power_on_hours = None;
    }
    Ok(status)
}

pub(crate) fn self_test(
    index: u32,
    kind: DriveMediaKind,
    start: bool,
) -> io::Result<SelfTestRecord> {
    if !start {
        return Ok(read_disk(index, None)?
            .self_test
            .unwrap_or_else(|| test_record("UnsupportedBus")));
    }

    start_short(index, kind, None)
}

pub(crate) fn self_test_for(drive: &DriveStorageReport) -> io::Result<SelfTestRecord> {
    start_short(drive.device_index, drive.media_kind, Some(drive))
}

fn guard_start(
    expected: Option<&DriveStorageReport>,
    current: &DriveStorageReport,
    dispatch: impl FnOnce() -> io::Result<SelfTestRecord>,
) -> io::Result<SelfTestRecord> {
    if let Some(drive) = expected {
        if drive.serial.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MissingDriveSerial",
            ));
        }
        if current.device_index != drive.device_index
            || current.serial != drive.serial
            || current.model != drive.model
            || current.media_kind != drive.media_kind
            || current.capacity_bytes != drive.capacity_bytes
            || current.sector_size != drive.sector_size
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "DriveChanged"));
        }
    }
    dispatch()
}

fn start_short(
    index: u32,
    kind: DriveMediaKind,
    expected: Option<&DriveStorageReport>,
) -> io::Result<SelfTestRecord> {
    // A drive number can be reassigned between inspection and start. Keep
    // identity, capability, idle-state checks and command on one open handle.
    let disk = Device::smart_control(index)?;
    let mut current = empty(index);
    let bus = descriptor_identity(&mut current, &descriptor(&disk)?);
    if expected.is_some() {
        read_geometry(&mut current, &disk, bus);
    }
    let oacs = if kind == DriveMediaKind::Nvme && bus == BusTypeNvme.0 as u32 {
        Some(nvme_identity(&mut current, &disk)?)
    } else {
        None
    };
    guard_start(expected, &current, || {
        if let Some(oacs) = oacs {
            let record = nvme_status(Ok(oacs), |adapter| {
                disk.query(Request::Nvme(Nvme::TestLog, adapter))
            });
            maybe_start(record, true, || disk.query(Request::NvmeShortTest))
        } else if ata_bus(bus) && kind != DriveMediaKind::Nvme {
            let data = disk.query(Request::Ata(Ata::Attributes))?;
            let mut record = decode::ata_test(&data, None)?;
            record.source = Some("IOCTL_ATA_PASS_THROUGH".into());
            if !record.supported {
                record.last_status = "Unsupported".into();
            }
            maybe_start(record, true, || disk.query(Request::AtaShortTest))
        } else {
            Ok(test_record("UnsupportedBus"))
        }
    })
}
