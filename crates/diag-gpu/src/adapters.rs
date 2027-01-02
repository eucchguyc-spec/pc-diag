//! DXGI is the inventory. KMT, Configuration Manager and vendor counters
//! enrich a specific adapter and can each be unavailable independently.
mod adl;
mod driver;
pub(crate) mod library;
mod nvml;
mod pci;
mod sensors;
mod session;
pub use sensors::SensorGpu;
pub use session::SessionGpu;

use diag_model::{DiagnosticTag, GpuAdapterReport, GpuTelemetry, PcieLinkInfo};
use windows::{Win32::Graphics::Dxgi::*, core::Interface};

const NVIDIA: u32 = 0x10de;
const AMD: u32 = 0x1002;
const INTEL: u32 = 0x8086;

fn enumerate(warnings: &mut Vec<String>) -> Vec<Physical> {
    // SAFETY: DXGI returns a refcounted COM interface tracked by windows-rs.
    let factory = match unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        Ok(factory) => factory,
        Err(e) => {
            warnings.push(format!("CreateDXGIFactory1=0x{:08X}", e.code().0));
            return Vec::new();
        }
    };
    enumerate_on(&factory, warnings)
}

fn enumerate_on(factory: &IDXGIFactory1, warnings: &mut Vec<String>) -> Vec<Physical> {
    let factory6 = factory.cast::<IDXGIFactory6>().ok();
    let nodes = pci::display_nodes();
    let mut physical = Vec::new();
    for index in 0.. {
        // SAFETY: UNSPECIFIED preserves EnumAdapters1 ordering. Both APIs
        // return owned IDXGIAdapter1 references, released even on continue.
        let adapter = unsafe {
            match &factory6 {
                Some(f) => f.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                    index,
                    DXGI_GPU_PREFERENCE_UNSPECIFIED,
                ),
                None => factory.EnumAdapters1(index),
            }
        };
        let adapter = match adapter {
            Ok(adapter) => adapter,
            Err(e) => {
                if e.code() != DXGI_ERROR_NOT_FOUND {
                    warnings.push(format!("EnumAdapters1[{index}]=0x{:08X}", e.code().0));
                }
                break;
            }
        };
        // SAFETY: the retained adapter owns the interface, and the value
        // returned by GetDesc1 owns its description buffer.
        let desc = match unsafe { adapter.GetDesc1() } {
            Ok(desc) => desc,
            Err(e) => {
                warnings.push(format!("GetDesc1[{index}]=0x{:08X}", e.code().0));
                continue;
            }
        };
        let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
        if software {
            continue;
        }
        let driver = driver::query(desc.AdapterLuid);
        let node = pci::for_adapter(&nodes, &desc, &driver);
        let address = node.and_then(|node| node.address).or(driver.address);
        let verified = driver.instance_id.is_some()
            || driver
                .address
                .zip(node.and_then(|n| n.address))
                .is_some_and(|(a, b)| a == b);
        let name_len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let mut report = GpuAdapterReport {
            adapter_index: index,
            luid: crate::luid(desc.AdapterLuid),
            instance_id: driver.instance_id,
            name: String::from_utf16_lossy(&desc.Description[..name_len])
                .trim()
                .to_owned(),
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            subsystem_id: desc.SubSysId,
            is_software: software,
            vram_dedicated_bytes: desc.DedicatedVideoMemory as u64,
            vram_shared_bytes: desc.SharedSystemMemory as u64,
            wddm_version: driver.wddm,
            ..Default::default()
        };
        if let Some(node) = node {
            node.enrich(&mut report);
        }
        report.is_discrete = is_discrete(&report, driver.integrated);
        if let Some(info) = memory_info(&adapter) {
            report.vram_current_usage_bytes = Some(info.CurrentUsage);
            report.vram_budget_bytes = Some(info.Budget);
        }
        add_physical(
            &mut physical,
            Physical {
                report,
                address,
                endpoint: pci::unique_endpoint(&nodes, node, verified),
                verified,
                indirect: driver.indirect,
            },
        );
    }
    physical
}

pub(crate) fn collect(warnings: &mut Vec<String>, with_telemetry: bool) -> Vec<GpuAdapterReport> {
    enumerate(warnings)
        .into_iter()
        .map(|adapter| {
            let mut report = adapter.report;
            report.telemetry = with_telemetry.then(|| match (report.vendor_id, adapter.address) {
                (NVIDIA, Some(address)) => nvml::read(address).unwrap_or_default(),
                (AMD, Some(address)) => adl::read(address).unwrap_or_default(),
                _ => GpuTelemetry::default(),
            });
            if let Some(t) = &mut report.telemetry
                && let Some(perf) = driver::Performance::open(&report.luid)
            {
                perf.fill(t);
            }
            report
        })
        .collect()
}

struct Physical {
    report: GpuAdapterReport,
    address: Option<pci::Address>,
    endpoint: Option<pci::Endpoint>,
    verified: bool,
    indirect: bool,
}

// An indirect display driver can expose a second DXGI LUID backed by
// the same physical GPU. Never deduplicate by name, memory, or PCI ID
// alone. Preserve every logical LUID for matching active display paths.
fn add_physical(adapters: &mut Vec<Physical>, mut next: Physical) {
    let existing = adapters.iter_mut().find(|old| {
        old.verified
            && next.verified
            && old
                .report
                .instance_id
                .as_ref()
                .zip(next.report.instance_id.as_ref())
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    });
    if let Some(old) = existing {
        if old.indirect && !next.indirect {
            std::mem::swap(old, &mut next);
        }
        old.report.alias_luids.push(next.report.luid);
        old.report.alias_luids.extend(next.report.alias_luids);
    } else {
        adapters.push(next);
    }
}

fn memory_info(adapter: &IDXGIAdapter1) -> Option<DXGI_QUERY_VIDEO_MEMORY_INFO> {
    let adapter = adapter.cast::<IDXGIAdapter3>().ok()?;
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: node zero exists on a single-node GPU and selects the first
    // node of a linked adapter. Both values describe the calling process.
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.ok()?;
    Some(info)
}

fn is_discrete(report: &GpuAdapterReport, integrated: Option<bool>) -> bool {
    if report.is_software {
        return false;
    }
    if let Some(integrated) = integrated {
        return !integrated;
    }
    // A large firmware-reserved UMA framebuffer alone is weak evidence on
    // an AMD APU. Only count a link reported for the endpoint itself.
    let has_lanes = report
        .pcie_link
        .as_ref()
        .is_some_and(|p| p.current_width.is_some() || p.max_width.is_some());
    match report.vendor_id {
        NVIDIA => has_lanes || report.vram_dedicated_bytes >= 1 << 30,
        AMD | INTEL => has_lanes && report.vram_dedicated_bytes >= 1 << 30,
        _ => false,
    }
}

fn lower(now: Option<u8>, max: Option<u8>) -> bool {
    now.zip(max).is_some_and(|(a, b)| a < b)
}

fn link([current_gen, current_width, max_gen, max_width]: [Option<u8>; 4]) -> Option<PcieLinkInfo> {
    [current_gen, current_width, max_gen, max_width]
        .iter()
        .any(Option::is_some)
        .then_some(PcieLinkInfo {
            current_gen,
            current_width,
            max_gen,
            max_width,
            is_downgraded: lower(current_gen, max_gen) || lower(current_width, max_width),
        })
}

pub(crate) fn classify(report: &mut GpuAdapterReport) {
    report.vram_usage_ratio = report
        .vram_current_usage_bytes
        .zip(report.vram_budget_bytes.filter(|&budget| budget > 0))
        .map(|(used, budget)| used as f64 / budget as f64);
    if report.vram_usage_ratio.is_some_and(|ratio| ratio >= 0.95) {
        report.tags.push(DiagnosticTag::VramSpillover);
    }
    if let Some(link) = &report.pcie_link {
        report.speed_downgraded = lower(link.current_gen, link.max_gen);
        if lower(link.current_width, link.max_width) {
            report.tags.push(DiagnosticTag::InterfaceLink);
        }
    }
    let Some(t) = &mut report.telemetry else {
        return;
    };
    if t.hotspot_temp_c.is_some() && t.provider == diag_model::GpuTelemetryProvider::Adl {
        t.hotspot_source = Some("Adl".into());
    }
    // The earlier NVML sensor can predate a sudden load change. Use a
    // single pair for both temperatures. Preserve integer snapshot fields,
    // but compare unrounded measurements at the diagnostic thresholds.
    let paired = t.hotspot_probe.as_ref().and_then(|p| p.paired_celsius());
    if let Some((core, hot)) = paired {
        t.core_temp_c = Some(core.round() as i32);
        t.hotspot_temp_c = Some(hot.round() as i32);
    }
    t.thermal_delta_c = t
        .hotspot_temp_c
        .zip(t.core_temp_c)
        .and_then(|(hotspot, core)| hotspot.checked_sub(core));
    let delta = paired
        .map(|(core, hot)| hot - core)
        .or_else(|| t.thermal_delta_c.map(f64::from));
    let core = paired
        .map(|(core, _)| core)
        .or_else(|| t.core_temp_c.map(f64::from));
    if delta.is_some_and(|d| d >= 20.0) {
        report.tags.push(DiagnosticTag::ThermalDeltaHigh);
    }
    if core.is_some_and(|core| core >= 75.0) && (t.fan_rpm == Some(0) || t.fan_percent == Some(0)) {
        report.tags.push(DiagnosticTag::FanStall);
    }
    if let Some(raw) = t.throttle_reasons_raw {
        let (flags, active) = nvml::clock_reasons(raw);
        t.throttle_reasons_flags = flags;
        if active {
            report.tags.push(DiagnosticTag::ThrottleActive);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DiagnosticTag::*;

    #[test]
    fn indirect_display_aliases_require_the_same_verified_device() {
        let make = |luid: &str, instance: &str, indirect, verified| Physical {
            report: GpuAdapterReport {
                luid: luid.into(),
                instance_id: Some(format!(r"PCI\VEN_1234&DEV_5678\{instance}")),
                ..Default::default()
            },
            address: None,
            endpoint: None,
            indirect,
            verified,
        };
        let mut adapters = Vec::new();
        add_physical(&mut adapters, make("1", "x", true, true));
        add_physical(&mut adapters, make("2", "X", false, true));
        add_physical(&mut adapters, make("3", "x", true, true));
        add_physical(&mut adapters, make("4", "y", false, true));
        add_physical(&mut adapters, make("5", "x", false, false));
        assert_eq!(adapters.len(), 3);
        assert_eq!(adapters[0].report.luid, "2");
        assert_eq!(adapters[0].report.alias_luids, ["1", "3"]);
    }

    #[test]
    fn nvml_sample_does_not_replace_os_link_or_create_a_lane_loss_tag() {
        let mut report = GpuAdapterReport {
            pcie_link: link([Some(4), Some(16), Some(4), Some(16)]),
            telemetry: Some(GpuTelemetry {
                nvml_pcie_link: link([Some(1), Some(8), Some(4), Some(16)]),
                ..Default::default()
            }),
            ..Default::default()
        };
        classify(&mut report);
        assert_eq!(report.pcie_link.unwrap().current_gen, Some(4));
        assert!(!report.tags.contains(&InterfaceLink));
        assert!(!report.speed_downgraded);
    }

    #[test]
    fn paired_sensors_replace_earlier_core_and_use_exact_delta() {
        for (delta, high) in [(10 * 256, false), (20 * 256 - 1, false), (20 * 256, true)] {
            let mut report = GpuAdapterReport {
                telemetry: Some(GpuTelemetry {
                    core_temp_c: Some(40),
                    hotspot_probe: Some(diag_model::HotspotProbe {
                        nvapi_info_status: Some(0),
                        nvapi_sample_status: Some(0),
                        core_q8: Some(65 * 256),
                        hotspot_q8: Some(65 * 256 + delta),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            };
            classify(&mut report);
            assert_eq!(report.telemetry.unwrap().core_temp_c, Some(65));
            assert_eq!(report.tags.contains(&ThermalDeltaHigh), high);
        }
    }

    #[test]
    fn lane_loss_and_speed_changes_are_independent() {
        for (speed, width, slow, tag) in [
            (Some(1), Some(16), true, false),
            (Some(4), Some(8), false, true),
            (Some(1), Some(8), true, true),
            (None, None, false, false),
        ] {
            let mut r = GpuAdapterReport {
                pcie_link: link([speed, width, Some(4), Some(16)]),
                ..Default::default()
            };
            classify(&mut r);
            assert_eq!(r.speed_downgraded, slow);
            assert_eq!(r.tags.contains(&InterfaceLink), tag);
        }
        assert_eq!(link([None; 4]), None);
    }

    #[test]
    fn vram_threshold_is_inclusive_and_requires_a_nonzero_budget() {
        for (used, budget, spill) in [
            (94, 100, false),
            (95, 100, true),
            (110, 100, true),
            (10, 0, false),
        ] {
            let mut r = GpuAdapterReport {
                vram_current_usage_bytes: Some(used),
                vram_budget_bytes: Some(budget),
                ..Default::default()
            };
            classify(&mut r);
            assert_eq!(r.tags.contains(&VramSpillover), spill);
            assert_eq!(r.vram_usage_ratio.is_some(), budget != 0);
        }
    }

    #[test]
    fn thermal_rules_distinguish_missing_and_zero_readings() {
        for (core, hot, rpm, percent, delta, stall) in [
            (Some(75), Some(95), Some(0), None, Some(20), true),
            (Some(75), None, None, Some(0), None, true),
            (Some(74), Some(93), Some(0), Some(0), Some(19), false),
            (Some(76), None, None, None, None, false),
            (None, Some(95), Some(0), None, None, false),
        ] {
            let mut r = GpuAdapterReport {
                telemetry: Some(GpuTelemetry {
                    core_temp_c: core,
                    hotspot_temp_c: hot,
                    fan_rpm: rpm,
                    fan_percent: percent,
                    ..Default::default()
                }),
                ..Default::default()
            };
            classify(&mut r);
            assert_eq!(r.telemetry.unwrap().thermal_delta_c, delta);
            assert_eq!(r.tags.contains(&ThermalDeltaHigh), delta == Some(20));
            assert_eq!(r.tags.contains(&FanStall), stall);
        }
    }

    #[test]
    fn explicit_uma_and_software_override_large_framebuffers() {
        let mut r = GpuAdapterReport {
            vendor_id: AMD,
            vram_dedicated_bytes: 4 << 30,
            ..Default::default()
        };
        assert!(!is_discrete(&r, None));
        r.pcie_link = link([None, Some(8), None, None]);
        assert!(is_discrete(&r, None));
        assert!(!is_discrete(&r, Some(true)));
        r.vendor_id = INTEL;
        assert!(is_discrete(&r, Some(false)));
        r.is_software = true;
        assert!(!is_discrete(&r, Some(false)));
    }
}
