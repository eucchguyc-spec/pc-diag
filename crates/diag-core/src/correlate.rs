//! Deterministic bindings over one captured inventory. Never infer a disk from
//! a RaidPort number or choose the first of multiple matching PCI endpoints.
use diag_model::{
    CrossCorrelationSummary, DiagnosticTag, DriveEventBinding, DriveMediaKind, DriveStorageReport,
    EventLocation, GpuAdapterReport, GpuEventBinding, RawEventRecord, SystemSnapshot,
};
use std::collections::BTreeMap;

type Fields = BTreeMap<String, String>;
type PciId = (u32, u32);

/// Case-insensitive, single-disk aliases for volume drive letters, GUIDs and
/// NT device names. Conflicting mappings stay ambiguous.
#[derive(Default, Debug)]
pub struct VolumeMap(BTreeMap<String, Option<u32>>);

fn device_key(name: &str) -> String {
    let name = name.trim().trim_end_matches('\\');
    [r"\\?\", r"\??\", r"\\.\", r"\DosDevices\"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name)
        .to_ascii_lowercase()
}

impl VolumeMap {
    pub fn insert(&mut self, alias: &str, disk: u32) {
        self.0
            .entry(device_key(alias))
            .and_modify(|existing| {
                if *existing != Some(disk) {
                    *existing = None;
                }
            })
            .or_insert(Some(disk));
    }

    fn disk(&self, value: &str) -> Option<u32> {
        let path = device_key(value);
        if let Some(rest) = path.strip_prefix(r"\device\harddisk") {
            let number = rest.split('\\').next()?;
            if let Ok(index) = number.parse() {
                return Some(index);
            }
        }
        if let Some(number) = path.strip_prefix("physicaldrive") {
            return number.parse().ok();
        }
        self.0.get(&path).copied().flatten()
    }
}

fn field<'a>(fields: &'a Fields, key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
}

fn unique<T: Eq>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.all(|item| item == first).then_some(first)
}

fn disk_index(fields: &Fields, volumes: &VolumeMap) -> Option<u32> {
    let number = field(fields, "DiskNumber").and_then(|s| {
        if let Some(digits) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            u32::from_str_radix(digits, 16).ok()
        } else {
            s.parse().ok()
        }
    });
    let paths = [
        "DeviceName",
        "DriveName",
        "VolumeId",
        "VolumeName",
        "PdoName",
    ]
    .into_iter()
    .filter_map(|name| field(fields, name))
    .filter_map(|name| volumes.disk(name));
    unique(paths.chain(number))
}

fn hardware_id(value: &str) -> Option<PciId> {
    let value = value.to_ascii_uppercase();
    let rest = value.split_once("VEN_")?.1;
    let (ven, dev) = rest.split_once("&DEV_")?;
    if ven.len() != 4 || dev.as_bytes().get(4).is_some_and(u8::is_ascii_hexdigit) {
        return None;
    }
    Some((
        u32::from_str_radix(ven, 16).ok()?,
        u32::from_str_radix(dev.get(..4)?, 16).ok()?,
    ))
}

fn pci_matches(fields: &Fields, target: PciId, require_pair: bool) -> bool {
    let vendor = field(fields, "VendorId");
    let device = field(fields, "DeviceId");
    if vendor.is_none() || device.is_none() {
        let mut ids = fields.values().filter_map(|s| hardware_id(s)).peekable();
        if ids.peek().is_some() {
            return unique(ids) == Some(target);
        }
        if require_pair {
            return false;
        }
    }
    // Both fields use the same base. Numeric-only IDs may be bare hex or
    // decimal; the caller requires a unique match across the inventory.
    [16, 10].into_iter().any(|radix| {
        let parse = |s: &str| {
            let digits = if radix == 16 {
                s.strip_prefix("0x")
                    .or_else(|| s.strip_prefix("0X"))
                    .unwrap_or(s)
            } else {
                s
            };
            u32::from_str_radix(digits, radix).ok()
        };
        vendor.is_none_or(|id| parse(id) == Some(target.0))
            && device.is_none_or(|id| parse(id) == Some(target.1))
    })
}

fn gpu_target(gpus: &[GpuAdapterReport], source: &str, fields: &Fields) -> Option<usize> {
    let driver_vendor = |s: &str| {
        let text = s.to_ascii_lowercase();
        if text.contains("nvlddmkm") || text.contains("nvidia") || text.contains("ven_10de") {
            Some(0x10de)
        } else if ["amdwddmg", "amdkmdag", "atikmpag", "ven_1002"]
            .iter()
            .any(|s| text.contains(s))
        {
            Some(0x1002)
        } else if ["igfx", "igdkmd", "ven_8086"]
            .iter()
            .any(|s| text.contains(s))
        {
            Some(0x8086)
        } else {
            None
        }
    };
    let mut hints = std::iter::once(source)
        .chain(fields.values().map(String::as_str))
        .filter_map(driver_vendor);
    let vendor = hints.next();
    if hints.any(|v| Some(v) != vendor) {
        return None;
    }
    unique(
        gpus.iter()
            .enumerate()
            .filter(|(_, gpu)| gpu.is_discrete && !gpu.is_software)
            .filter(|(_, gpu)| vendor.is_none_or(|id| gpu.vendor_id == id))
            .filter(|(_, gpu)| pci_matches(fields, (gpu.vendor_id, gpu.device_id), false))
            .map(|(i, _)| i),
    )
}

fn interface_link(tags: &mut Vec<DiagnosticTag>) {
    if !tags.contains(&DiagnosticTag::InterfaceLink) {
        tags.push(DiagnosticTag::InterfaceLink);
        tags.sort_unstable();
    }
}

// Capture the exact evidence while resolving each unambiguous match. A
// timestamp/provider lookup in the UI could select a different record.
fn location(event: &RawEventRecord) -> Option<EventLocation> {
    Some(EventLocation {
        channel: event.channel.as_ref()?.clone(),
        event_record_id: event.event_record_id?,
        timestamp_utc: event.timestamp_utc,
        event_id: event.event_id,
        provider: event.provider.clone(),
        code: None,
    })
}

fn record_drive(binding: &mut DriveEventBinding, event: &RawEventRecord) {
    binding.event_locations.extend(location(event));
    binding.latest_event_utc = binding.latest_event_utc.max(Some(event.timestamp_utc));
}

fn record_whea(
    event: &RawEventRecord,
    drives: &mut [DriveStorageReport],
    gpus: &mut [GpuAdapterReport],
    summary: &mut CrossCorrelationSummary,
) {
    let matches =
        |pci: PciId| !matches!(pci.0, 0 | 0xffff) && pci_matches(&event.fields, pci, true);
    let disk_targets = drives
        .iter()
        .enumerate()
        .filter(|(_, d)| d.media_kind == DriveMediaKind::Nvme)
        .filter(|(_, d)| {
            d.controller_vendor_id
                .zip(d.controller_device_id)
                .is_some_and(matches)
        })
        .map(|(index, _)| (false, index));
    let gpu_targets = gpus
        .iter()
        .enumerate()
        .filter(|(_, g)| !g.is_software && matches((g.vendor_id, g.device_id)))
        .map(|(index, _)| (true, index));
    match unique(disk_targets.chain(gpu_targets)) {
        Some((true, index)) => {
            summary.gpus[index].whea_17_matched += 1;
            summary.gpus[index].event_locations.extend(location(event));
            interface_link(&mut gpus[index].tags);
        }
        Some((false, index)) => {
            let drive = &mut summary.drives[index];
            drive.whea_17 += 1;
            record_drive(drive, event);
            interface_link(&mut drives[index].tags);
        }
        None => (),
    }
}

fn record_disk(event: &RawEventRecord, volumes: &VolumeMap, drives: &mut [DriveEventBinding]) {
    let Some(index) = disk_index(&event.fields, volumes) else {
        return;
    };
    let Some(binding) = drives.iter_mut().find(|d| d.device_index == index) else {
        return;
    };
    match event.event_id {
        129 => binding.stornvme_129 += 1,
        153 => binding.disk_153 += 1,
        7 => binding.disk_7 += 1,
        11 => binding.disk_11 += 1,
        51 => binding.disk_51 += 1,
        55 => binding.ntfs_55 += 1,
        137 => binding.ntfs_137 += 1,
        _ => return,
    }
    record_drive(binding, event);
}

// An unexpected restart applies to the whole machine. Count it towards
// stability only on disks with an I/O fault in the very same incident.
fn related_power(
    incident: &diag_model::Incident,
    volumes: &VolumeMap,
    bindings: &mut [DriveEventBinding],
) {
    let count = incident
        .related_events
        .iter()
        .filter(|event| {
            event.event_id == 41
                && (event.provider.eq_ignore_ascii_case("Kernel-Power")
                    || event
                        .provider
                        .eq_ignore_ascii_case("Microsoft-Windows-Kernel-Power"))
        })
        .count() as u32;
    if count == 0 {
        return;
    }
    let mut affected = std::collections::BTreeSet::new();
    for e in &incident.related_events {
        if ((e.event_id == 129 && e.provider.eq_ignore_ascii_case("stornvme"))
            || (matches!(e.event_id, 7 | 11 | 51 | 153) && e.provider.eq_ignore_ascii_case("disk")))
            && let Some(index) = disk_index(&e.fields, volumes)
        {
            affected.insert(index);
        }
    }
    for binding in bindings {
        if affected.contains(&binding.device_index) {
            binding.correlated_kp41 = binding.correlated_kp41.saturating_add(count);
        }
    }
}

fn refresh_ssd(drive: &mut DriveStorageReport) {
    if matches!(
        drive.media_kind,
        DriveMediaKind::SataSsd | DriveMediaKind::Nvme
    ) {
        diag_storage::health::evaluate(drive);
    }
}

/// Rebuild the bindings using both grouped and ungrouped evidence. Each
/// event collected by diag-events belongs to exactly one of these groups.
pub fn correlate(snapshot: &mut SystemSnapshot, volumes: &VolumeMap) {
    let Some(events) = snapshot.events.as_ref() else {
        for drive in snapshot.storage.iter_mut().flatten() {
            if drive.linked_event_counts.take().is_some() {
                refresh_ssd(drive);
            }
        }
        snapshot.correlations = None;
        return;
    };
    let drives = snapshot.storage.as_deref_mut().unwrap_or_default();
    let gpus = snapshot
        .gpu
        .as_mut()
        .map(|r| r.adapters.as_mut_slice())
        .unwrap_or_default();
    let mut summary = CrossCorrelationSummary {
        drives: drives
            .iter()
            .map(|d| {
                let count = d
                    .nvme_smart
                    .as_ref()
                    .and_then(|smart| smart.unsafe_shutdowns);
                DriveEventBinding {
                    device_index: d.device_index,
                    device_path: d.device_path.clone(),
                    model: d.model.clone(),
                    serial: d.serial.clone(),
                    smart_unsafe_shutdowns: count,
                    unsafe_shutdowns: count,
                    ..Default::default()
                }
            })
            .collect(),
        gpus: gpus
            .iter()
            .map(|g| GpuEventBinding {
                adapter_index: g.adapter_index,
                name: g.name.clone(),
                vendor_id: g.vendor_id,
                device_id: g.device_id,
                ..Default::default()
            })
            .collect(),
    };
    let mut kp41 = 0;
    let mut power_events = Vec::new();
    for incident in &events.incidents {
        related_power(incident, volumes, &mut summary.drives);
    }
    for event in events
        .ungrouped_events
        .iter()
        .chain(events.incidents.iter().flat_map(|i| &i.related_events))
    {
        let source = event.provider.to_ascii_lowercase();
        match (source.as_str(), event.event_id) {
            ("microsoft-windows-kernel-power" | "kernel-power", 41) => {
                kp41 += 1;
                power_events.extend(location(event));
            }
            ("microsoft-windows-whea-logger" | "whea-logger", 17) => {
                record_whea(event, drives, gpus, &mut summary)
            }
            ("disk", 7 | 11 | 51 | 153)
            | ("stornvme", 129)
            | ("ntfs" | "microsoft-windows-ntfs", 55 | 137) => {
                record_disk(event, volumes, &mut summary.drives)
            }
            ("display", 4101)
            | ("nvlddmkm" | "amdwddmg", _)
            | ("livekernelevent", 141 | 117 | 193) => {
                if let Some(index) = gpu_target(gpus, &event.provider, &event.fields) {
                    let gpu = &mut summary.gpus[index];
                    gpu.event_locations.extend(location(event));
                    match source.as_str() {
                        "display" => gpu.display_4101 += 1,
                        "livekernelevent" => gpu.tdr_141_117_193 += 1,
                        _ => gpu.driver_errors += 1,
                    }
                }
            }
            _ => (),
        }
    }
    for wer in events
        .ungrouped_wer
        .iter()
        .chain(events.incidents.iter().flat_map(|i| &i.related_wer))
    {
        if !wer.event_type.eq_ignore_ascii_case("LiveKernelEvent") {
            continue;
        }
        let code = wer.code.as_deref().unwrap_or_default().trim();
        let digits = code
            .strip_prefix("0x")
            .or_else(|| code.strip_prefix("0X"))
            .unwrap_or(code);
        if matches!(u32::from_str_radix(digits, 16), Ok(0x141 | 0x117 | 0x193))
            && let Some(index) = gpu_target(gpus, &wer.archive_name, &wer.params)
        {
            let binding = &mut summary.gpus[index];
            binding.tdr_141_117_193 += 1;
            if let (Some(channel), Some(event_record_id)) = (&wer.channel, wer.event_record_id) {
                binding.event_locations.push(EventLocation {
                    channel: channel.clone(),
                    event_record_id,
                    timestamp_utc: wer.timestamp_utc,
                    provider: "Windows Error Reporting".into(),
                    event_id: 1001,
                    code: wer.code.clone(),
                });
            }
            binding.wer_paths.extend(wer.file_path.iter().cloned());
        }
    }
    for gpu in &mut summary.gpus {
        gpu.event_locations
            .sort_by_key(|e| std::cmp::Reverse(e.timestamp_utc));
    }
    for (drive, binding) in drives.iter_mut().zip(&mut summary.drives) {
        binding.system_kp41_count = kp41;
        binding.kernel_power_41 = kp41;
        // Power loss is system-wide. Keep these navigable alongside their
        // counter without changing the last disk-specific error timestamp.
        binding.event_locations.extend_from_slice(&power_events);
        binding
            .event_locations
            .sort_by_key(|e| std::cmp::Reverse(e.timestamp_utc));
        binding.disk_7_11_51 = binding.disk_7 + binding.disk_11 + binding.disk_51;
        binding.ntfs_55_137 = binding.ntfs_55 + binding.ntfs_137;
        drive.linked_event_counts = Some(binding.clone());
        refresh_ssd(drive);
    }
    if summary.gpus.iter().any(|g| g.whea_17_matched > 0)
        && let Some(report) = &mut snapshot.gpu
    {
        interface_link(&mut report.tags);
    }
    snapshot.correlations = Some(summary);
}
