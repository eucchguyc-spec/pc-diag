//! Compute and monitoring refer to the same DXGI LUID. Neither the DXGI
//! position, the selection order nor a model name identifies a sensor.
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use diag_gpu::SensorGpu;
use diag_model::{
    AiGpuDevice, AiGpuEvent, AiGpuReading, GpuAdapterReport, PcieLinkInfo, RawEventRecord, Severity,
};

/// The GPU number is a display/CLI identifier for this enumeration only.
/// Validate the selected LUID again on the worker opening the D3D device.
pub fn list() -> Result<Vec<AiGpuDevice>, String> {
    let mut sensors = SensorGpu::for_compute();
    let mut devices = Vec::new();
    let mut errors = Vec::new();
    for gpu in sensors.sample() {
        if gpu.is_software || gpu.luid.is_empty() {
            continue;
        }
        let label = match diag_platform::ai_gpu::probe_precision(&gpu.luid) {
            Ok(value) => value,
            Err(e) => {
                errors.push(format!("{} · {e}", gpu.luid));
                continue;
            }
        };
        let gpu_index = gpu.adapter_index;
        let capacity = if gpu.is_discrete {
            gpu.vram_dedicated_bytes
        } else {
            gpu.vram_shared_bytes.max(gpu.vram_dedicated_bytes)
        };
        let bdf = sensors.bdf(&gpu.luid);
        if devices.iter().any(|d: &AiGpuDevice| {
            d.luid == gpu.luid || d.gpu_index == gpu_index || (bdf.is_some() && d.bdf == bdf)
        }) {
            return Err(format!("GPU #{gpu_index} · ambiguous DXGI / PCI identity"));
        }
        devices.push(AiGpuDevice {
            gpu_index,
            luid: gpu.luid.clone(),
            bdf,
            name: gpu.name.clone(),
            discrete: gpu.is_discrete,
            vram_mib: capacity >> 20,
            fp16: label != "FP32",
            precision: label.into(),
            initial: reading(gpu_index, gpu),
        });
    }
    if devices.is_empty() && !errors.is_empty() {
        return Err(errors.join(" · "));
    }
    Ok(devices)
}

fn reading(gpu_index: u32, gpu: GpuAdapterReport) -> AiGpuReading {
    let mut telemetry = gpu.telemetry.unwrap_or_default();
    for temp in [
        &mut telemetry.core_temp_c,
        &mut telemetry.hotspot_temp_c,
        &mut telemetry.memory_junction_temp_c,
    ] {
        *temp = temp.filter(|&c| (1..=150).contains(&c) && c != 127);
    }
    telemetry.power_watts = telemetry.power_watts.filter(|w| w.is_finite() && *w >= 0.);
    telemetry.fan_percent = telemetry.fan_percent.filter(|&n| n <= 100).or_else(|| {
        telemetry
            .fan_percents
            .iter()
            .flatten()
            .copied()
            .filter(|&n| n <= 100)
            .max()
    });
    let os = gpu.pcie_link.unwrap_or_default();
    // NVML reports live Gen/width under load. The devnode may instead
    // retain a negotiated speed from boot, even during desktop idling.
    let live = telemetry.nvml_pcie_link.as_ref();
    let mut link = PcieLinkInfo {
        current_gen: live.and_then(|p| p.current_gen).or(os.current_gen),
        current_width: live.and_then(|p| p.current_width).or(os.current_width),
        max_gen: live.and_then(|p| p.max_gen).or(os.max_gen),
        max_width: live.and_then(|p| p.max_width).or(os.max_width),
        ..Default::default()
    };
    link.is_downgraded = link
        .current_gen
        .zip(link.max_gen)
        .is_some_and(|(a, b)| a < b)
        || link
            .current_width
            .zip(link.max_width)
            .is_some_and(|(a, b)| a < b);
    AiGpuReading {
        gpu_index,
        telemetry,
        link,
    }
}

pub struct Monitor {
    sensors: SensorGpu,
    devices: Vec<AiGpuDevice>,
}

impl Monitor {
    pub fn new(devices: &[AiGpuDevice]) -> Self {
        Self {
            sensors: SensorGpu::for_compute(),
            devices: devices.to_vec(),
        }
    }

    pub fn sample(&mut self) -> Vec<AiGpuReading> {
        let reports = self.sensors.sample();
        align(&self.devices, reports, |luid| self.sensors.bdf(luid))
    }
}

fn align(
    devices: &[AiGpuDevice],
    mut reports: Vec<GpuAdapterReport>,
    bdf: impl Fn(&str) -> Option<String>,
) -> Vec<AiGpuReading> {
    devices
        .iter()
        .map(|d| {
            let mut matches = reports
                .iter()
                .enumerate()
                .filter(|(_, r)| r.luid == d.luid && !r.luid.is_empty());
            if let Some((slot, _)) = matches.next()
                && matches.next().is_none()
                && d.bdf == bdf(&d.luid)
            {
                return reading(d.gpu_index, reports.swap_remove(slot));
            }
            // Never substitute a stale previous sample or an identically named card.
            AiGpuReading {
                gpu_index: d.gpu_index,
                ..Default::default()
            }
        })
        .collect()
}

fn whea(r: &RawEventRecord) -> bool {
    r.event_id == 17
        && ["Microsoft-Windows-WHEA-Logger", "WHEA-Logger"]
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&r.provider))
}

fn endpoint(r: &RawEventRecord) -> Option<String> {
    let field = |name: &str| {
        let raw = r.fields.get(name)?.trim();
        if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            raw.parse::<u32>().ok()
        }
    };
    if r.fields.contains_key("Segment") && field("Segment") != Some(0) {
        return None;
    }
    let (bus, device, function) = (field("Bus")?, field("Device")?, field("Function")?);
    if bus > 255 || device > 31 || function > 7 || (bus | device | function) == 0 {
        return None;
    }
    Some(format!("{bus:02X}:{device:02X}.{function:X}"))
}

fn correlate(r: RawEventRecord, devices: &[AiGpuDevice], include_tdr: bool) -> Option<AiGpuEvent> {
    let is_whea = whea(&r);
    let tdr = include_tdr
        && ((r.provider.eq_ignore_ascii_case("Display") && r.event_id == 4101)
            || ["nvlddmkm", "amdkmdag", "amdwddmg"]
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&r.provider)));
    if (!is_whea && !tdr) || !r.channel.as_deref()?.eq_ignore_ascii_case("System") {
        return None;
    }
    // An upstream bridge, an adapter model or an instance number from
    // nvlddmkm alone cannot identify the affected compute device.
    let bdf = is_whea.then(|| endpoint(&r)).flatten();
    let gpu_index = bdf.as_ref().and_then(|address| {
        let mut candidates = devices.iter().filter(|d| {
            d.bdf
                .as_ref()
                .is_some_and(|id| id.eq_ignore_ascii_case(address))
        });
        let index = candidates.next()?.gpu_index;
        candidates.next().is_none().then_some(index)
    });
    let mut message = format!("{} {}", r.provider, r.event_id);
    if let Some(id) = r.event_record_id {
        message.push_str(&format!(" · System #{id}"));
    }
    if let Some(addr) = bdf {
        message.push_str(&format!(" · PCI {addr}"));
    }
    if gpu_index.is_none() {
        message.push_str(" · 時間相關，未確認裝置");
    }
    Some(AiGpuEvent {
        timestamp: r.timestamp_utc,
        gpu_index,
        severity: if is_whea {
            Severity::Fail
        } else {
            Severity::Warn
        },
        message,
        // Driver-specific event 17 is not a corrected PCIe event.
        event_id: (is_whea || r.event_id != 17).then_some(r.event_id),
        record_id: r.event_record_id,
        ..Default::default()
    })
}

pub fn events(
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    devices: &[AiGpuDevice],
    include_tdr: bool,
) -> Result<Vec<AiGpuEvent>, String> {
    const LIMIT: usize = 4096;
    if start > end {
        return Err("System · invalid event interval".into());
    }
    let mut events = Vec::new();
    let from = start.to_rfc3339_opts(SecondsFormat::Millis, true);
    let through = end
        .checked_add_signed(TimeDelta::milliseconds(1))
        .unwrap_or(end)
        .to_rfc3339_opts(SecondsFormat::Millis, true);
    // Keep driver floods from crowding WHEA records out of the result.
    let filters = [
        "((Provider[@Name='Microsoft-Windows-WHEA-Logger'] or Provider[@Name='WHEA-Logger']) and EventID=17)",
        "((Provider[@Name='Display'] and EventID=4101) or Provider[@Name='nvlddmkm'] or Provider[@Name='amdkmdag'] or Provider[@Name='amdwddmg'])",
    ];
    for filter in filters.into_iter().take(if include_tdr { 2 } else { 1 }) {
        let xpath = format!(
            "*[System[{filter} and TimeCreated[@SystemTime >= '{from}' and @SystemTime <= '{through}']]]"
        );
        let mut invalid = 0usize;
        let mut count = 0;
        let result = diag_events::visit_recent_channel_xml("System", &xpath, LIMIT, |raw| {
            count += 1;
            let Some(record) = raw
                .ok()
                .and_then(|xml| diag_events::decode_channel_xml(&xml).ok())
            else {
                invalid += 1;
                return;
            };
            if (start..=end).contains(&record.timestamp_utc)
                && let Some(event) = correlate(record, devices, include_tdr)
            {
                events.push(event);
            }
        });
        let warning = match &result {
            Err((op, e)) => Some(format!("System · {op} 0x{:08X}", e.code().0)),
            Ok(()) if invalid > 0 || count == LIMIT => Some(format!(
                "System · 部分紀錄 · {count}/{LIMIT} · 無法解析 {invalid}"
            )),
            _ => None,
        };
        if let Some(message) = warning {
            if events.is_empty() && result.is_err() {
                return Err(message);
            }
            events.push(AiGpuEvent {
                timestamp: end,
                severity: Severity::Warn,
                message,
                ..Default::default()
            });
        }
    }
    events.sort_by_key(|e| (e.timestamp, e.record_id));
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::GpuTelemetry;

    fn device(gpu_index: u32, luid: &str, bdf: &str) -> AiGpuDevice {
        AiGpuDevice {
            gpu_index,
            name: "Identical board".into(),
            luid: luid.into(),
            bdf: Some(bdf.into()),
            ..Default::default()
        }
    }

    fn reported(luid: &str, temp: i32) -> GpuAdapterReport {
        GpuAdapterReport {
            name: "Identical board".into(),
            luid: luid.into(),
            telemetry: Some(GpuTelemetry {
                core_temp_c: Some(temp),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn selection_order_survives_dxgi_reordering_but_not_an_identity_change() {
        let devices = [device(4, "A", "01:00.0"), device(1, "B", "02:00.0")];
        let addresses = |l: &str| {
            devices
                .iter()
                .find(|d| d.luid == l)
                .and_then(|d| d.bdf.clone())
        };
        let ok = align(
            &devices,
            vec![reported("B", 38), reported("A", 80)],
            addresses,
        );
        assert_eq!(
            (ok[0].gpu_index, ok[0].telemetry.core_temp_c),
            (4, Some(80))
        );
        assert_eq!(
            (ok[1].gpu_index, ok[1].telemetry.core_temp_c),
            (1, Some(38))
        );
        let missing = align(&devices, vec![reported("C", 55)], addresses);
        let conflict = align(
            &devices,
            vec![reported("A", 55), reported("A", 80)],
            addresses,
        );
        let changed = align(&devices, vec![reported("B", 55)], |_| {
            Some("03:00.0".into())
        });
        for readings in [missing, conflict, changed] {
            assert_eq!(readings.len(), 2);
            assert!(readings.iter().all(|s| s.telemetry.core_temp_c.is_none()));
        }
    }

    #[test]
    fn live_link_overrides_boot_speed_without_losing_unreported_fields() {
        let mut board = reported("A", 45);
        board.pcie_link = Some(PcieLinkInfo {
            current_gen: Some(4),
            current_width: Some(16),
            max_gen: Some(4),
            max_width: Some(16),
            ..Default::default()
        });
        board.telemetry.as_mut().unwrap().nvml_pcie_link = Some(PcieLinkInfo {
            current_gen: Some(2),
            ..Default::default()
        });
        let link = reading(3, board).link;
        assert_eq!((link.current_gen, link.current_width), (Some(2), Some(16)));
        assert_eq!((link.max_gen, link.max_width), (Some(4), Some(16)));
        assert!(link.is_downgraded);
    }

    fn event(provider: &str, event_id: u32) -> RawEventRecord {
        diag_events::decode_channel_xml(&format!(
            r#"<Event><System><Provider Name="{provider}"/><EventID>{event_id}</EventID>
            <EventRecordID>241</EventRecordID><Channel>System</Channel>
            <TimeCreated SystemTime="2026-01-01T00:00:00Z"/></System>
            <EventData><Data Name="Bus">0x1a</Data><Data Name="Device">0</Data>
            <Data Name="Function">0x0</Data></EventData></Event>"#
        ))
        .unwrap()
    }

    #[test]
    fn only_an_exact_unique_endpoint_can_implicate_a_card() {
        let first = device(3, "A", "1A:00.0");
        let other = device(0, "B", "01:00.0");
        let mut r = event("Microsoft-Windows-WHEA-Logger", 17);
        let matched = correlate(r.clone(), &[other.clone(), first.clone()], false).unwrap();
        assert_eq!(matched.gpu_index, Some(3));
        assert_eq!(matched.record_id, Some(241));
        assert_eq!(matched.severity, Severity::Fail);
        for nodes in [vec![other], vec![first.clone(), first.clone()]] {
            assert_eq!(correlate(r.clone(), &nodes, false).unwrap().gpu_index, None);
        }
        r.fields.insert("Segment".into(), "0x1".into());
        assert_eq!(correlate(r, &[first], false).unwrap().gpu_index, None);
    }

    #[test]
    fn vendor_event_ids_do_not_count_as_corrected_pcie_errors() {
        assert!(correlate(event("Display", 4101), &[], false).is_none());
        assert!(correlate(event("Display", 4101), &[], true).is_some());
        assert!(correlate(event("Display", 17), &[], true).is_none());
        for provider in ["nvlddmkm", "amdkmdag", "amdwddmg"] {
            let r = correlate(event(provider, 17), &[], true).unwrap();
            assert_ne!(r.event_id, Some(17));
            assert!(r.message.contains(provider));
            assert_eq!(r.gpu_index, None);
        }
    }
}
