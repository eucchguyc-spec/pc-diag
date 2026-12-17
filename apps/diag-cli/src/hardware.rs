//! Hardware capture uses the same snapshot envelope and portable output
//! policy as the event commands.
use crate::{Error, output, paths};
use clap::{Args, ValueEnum};
use diag_model::{DiagnosticTag, GpuAndDisplayReport, PlatformReport, SystemSnapshot};
use std::{
    fmt::Display,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Table,
    Json,
}

#[derive(Args)]
pub(super) struct Output {
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
    /// File under the executable directory. Defaults to stdout.
    #[arg(long, value_name = "PATH")]
    out: Option<PathBuf>,
}

impl Output {
    pub(super) fn emit(
        &self,
        base: &Path,
        stdout: &mut dyn Write,
        snapshot: &SystemSnapshot,
    ) -> Result<(), Error> {
        let render = |out: &mut dyn Write| -> Result<(), Error> {
            match self.format {
                Format::Json => output::write(out, snapshot, crate::Format::Json)?,
                Format::Table => {
                    if let Some(gpu) = &snapshot.gpu {
                        graphics(out, gpu)?;
                    }
                    if let Some(platform) = &snapshot.platform {
                        system(out, platform)?;
                    }
                }
            }
            Ok(())
        };
        match &self.out {
            Some(path) => paths::save(base, path, render),
            None => render(stdout),
        }
    }
}

/// A platform-only capture needs the PCI identities and VRAM sizes for BAR
/// detection, but does not load vendor telemetry or query the desktop.
pub(super) fn capture(platform: Option<bool>, with_gpu: bool) -> SystemSnapshot {
    let mut snapshot = SystemSnapshot::new(
        SystemTime::now().into(),
        u32::from(platform.is_some()),
        None,
    );
    snapshot.gpu = with_gpu.then(diag_gpu::collect);
    if let Some(include_disabled) = platform {
        let mut warnings = Vec::new();
        let inventory;
        let adapters = match &snapshot.gpu {
            Some(gpu) => &gpu.adapters,
            None => {
                inventory = diag_gpu::inventory(&mut warnings);
                &inventory
            }
        };
        let mut report = diag_platform::collect(adapters, include_disabled);
        report.warnings.extend(warnings);
        snapshot.platform = Some(report);
    }
    snapshot
}

fn cell(s: &str) -> String {
    if s.is_empty() {
        "-".to_owned()
    } else {
        output::cell(s, false)
    }
}
fn value(v: Option<impl Display>) -> String {
    v.map_or_else(|| "-".into(), |v| cell(&v.to_string()))
}
fn tags(v: &[DiagnosticTag]) -> String {
    cell(
        &v.iter()
            .map(|tag| format!("{tag:?}"))
            .collect::<Vec<_>>()
            .join(","),
    )
}
fn mib(v: Option<u64>) -> String {
    value(v.map(|b| format!("{:.1}", b as f64 / 1048576.0)))
}
fn pcie(speed: Option<u8>, width: Option<u8>) -> String {
    if speed.is_none() && width.is_none() {
        return "-".into();
    }
    format!("Gen{} x{}", value(speed), value(width))
}
fn warnings(out: &mut dyn Write, kind: &str, list: &[String]) -> std::io::Result<()> {
    for s in list {
        writeln!(out, "{kind} | {}", cell(s))?;
    }
    Ok(())
}

pub(super) fn graphics(out: &mut dyn Write, r: &GpuAndDisplayReport) -> std::io::Result<()> {
    writeln!(
        out,
        "[GPU] Count={} Complete={} Tags={}",
        r.adapters.len(),
        value(r.adapters_complete),
        tags(&r.tags)
    )?;
    for g in &r.adapters {
        let link = g.pcie_link.as_ref();
        let current = pcie(
            link.and_then(|l| l.current_gen),
            link.and_then(|l| l.current_width),
        );
        let max = pcie(link.and_then(|l| l.max_gen), link.and_then(|l| l.max_width));
        writeln!(
            out,
            "#{} | {} | {:04X}:{:04X} | LUID={} | Discrete={} | Software={}",
            g.adapter_index,
            cell(&g.name),
            g.vendor_id,
            g.device_id,
            cell(&g.luid),
            g.is_discrete,
            g.is_software
        )?;
        if !g.alias_luids.is_empty() {
            writeln!(out, "  AliasLUIDs={}", cell(&g.alias_luids.join(",")))?;
        }
        writeln!(
            out,
            "  Driver={} | Date={} | WDDM={}",
            value(g.driver_version.as_deref()),
            value(g.driver_date.as_deref()),
            value(g.wddm_version.as_deref())
        )?;
        writeln!(
            out,
            "  VRAM MiB | Dedicated={} | Shared={} | ProcessUsage/Budget={}/{} | Ratio={}",
            mib(Some(g.vram_dedicated_bytes)),
            mib(Some(g.vram_shared_bytes)),
            mib(g.vram_current_usage_bytes),
            mib(g.vram_budget_bytes),
            value(g.vram_usage_ratio.map(|r| format!("{:.2}%", 100.0 * r)))
        )?;
        writeln!(
            out,
            "  PCIe Current/Max={} / {} | SpeedDowngraded={}",
            current,
            max,
            value(
                link.filter(|p| p.current_gen.is_some() && p.max_gen.is_some())
                    .map(|_| g.speed_downgraded)
            )
        )?;
        if let Some(t) = &g.telemetry {
            if let Some(p) = &t.nvml_pcie_link {
                writeln!(
                    out,
                    "  NVML PCIe Current/Max={} / {}",
                    pcie(p.current_gen, p.current_width),
                    pcie(p.max_gen, p.max_width)
                )?;
            }
            let temperatures = match t.hotspot_probe.as_ref().and_then(|p| p.paired_celsius()) {
                Some((core, hot)) => format!("{core:.2}/{hot:.2}/{:.2}", hot - core),
                None => format!(
                    "{}/{}/{}",
                    value(t.core_temp_c),
                    value(t.hotspot_temp_c),
                    value(t.thermal_delta_c)
                ),
            };
            writeln!(
                out,
                "  {:?} | Core/Hotspot/Delta C={} | Fan RPM={} | Fan %={} | Power/Limit W={}/{}",
                t.provider,
                temperatures,
                value(t.fan_rpm),
                value(t.fan_percent),
                value(t.power_watts),
                value(t.power_limit_watts)
            )?;
            if let Some(p) = &t.hotspot_probe {
                writeln!(
                    out,
                    "  HotspotSource={} | NVML V/Legacy={}/{} | NVAPI Info/Sample={}/{} | Result={}",
                    value(t.hotspot_source.as_deref()),
                    value(p.nvml_v_status),
                    value(p.nvml_legacy_status),
                    value(p.nvapi_info_status),
                    value(p.nvapi_sample_status),
                    value(p.nvapi_result.as_deref())
                )?;
            }
            writeln!(
                out,
                "  Throttle={} | Flags={}",
                value(t.throttle_reasons_raw.map(|r| format!("0x{r:X}"))),
                cell(&t.throttle_reasons_flags.join(","))
            )?;
        }
        writeln!(out, "  Tags={}", tags(&g.tags))?;
    }
    writeln!(
        out,
        "[Display] Count={} Complete={} MPORegistryDisabled={}",
        r.displays.len(),
        value(r.displays_complete),
        value(r.mpo_registry_disabled)
    )?;
    writeln!(
        out,
        "Source | Monitor | Primary | Adapter | Resolution | Hz Current/Max | HDR Supported/Enabled | VRR Supported/AtMode | VRR Source | MPO | Tags"
    )?;
    for d in &r.displays {
        writeln!(
            out,
            "{} | {} | {} | {} | {} | {}/{} | {}/{} | {}/{} | {} | {} | {}",
            cell(&d.display_name),
            value(d.monitor_name.as_deref()),
            d.is_primary,
            cell(&d.adapter_name),
            value((d.width > 0 && d.height > 0).then(|| format!("{}x{}", d.width, d.height))),
            value(
                (d.current_refresh_hz > 0.0 && d.current_refresh_hz.is_finite())
                    .then(|| format!("{:.3}", d.current_refresh_hz))
            ),
            value(
                d.max_refresh_hz_at_current_res
                    .filter(|hz| *hz > 0. && hz.is_finite())
                    .map(|hz| format!("{hz:.3}"))
            ),
            value(d.hdr_supported),
            value(d.hdr_enabled),
            value(d.vrr_supported),
            value(d.vrr.currently_capable),
            value(d.vrr.source.as_deref()),
            value(d.mpo_supported),
            tags(&d.tags)
        )?;
    }
    warnings(out, "Warning", &r.warnings)
}

pub(super) fn system(out: &mut dyn Write, r: &PlatformReport) -> std::io::Result<()> {
    writeln!(out, "[Platform] Tags={}", tags(&r.tags))?;
    let b = r.bios.as_ref();
    writeln!(
        out,
        "BIOS | Vendor={} | Version={} | Date={}",
        value(b.map(|b| &b.vendor)),
        value(b.map(|b| &b.version)),
        value(b.map(|b| &b.release_date))
    )?;
    let b = r.baseboard.as_ref();
    writeln!(
        out,
        "Baseboard | Manufacturer={} | Product={} | Version={}",
        value(b.map(|b| &b.manufacturer)),
        value(b.map(|b| &b.product)),
        value(b.map(|b| &b.version))
    )?;
    let m = &r.memory;
    writeln!(
        out,
        "[RAM] Populated/Total={}/{} CapacityMiB={} Tags={}",
        value((r.smbios_available != Some(false)).then_some(m.populated_slots)),
        value((r.smbios_available != Some(false)).then_some(m.total_slots)),
        mib((r.smbios_available != Some(false)).then_some(m.total_capacity_bytes)),
        tags(&m.tags)
    )?;
    writeln!(
        out,
        "Slot | Bank | Populated | MiB | Type | Rated MT/s | Configured MT/s | Manufacturer | Part"
    )?;
    for d in &m.dimms {
        writeln!(
            out,
            "{} | {} | {} | {} | {} | {} | {} | {} | {}",
            cell(&d.slot_locator),
            cell(&d.bank_locator),
            d.populated,
            mib((d.capacity_bytes > 0).then_some(d.capacity_bytes)),
            cell(&d.memory_type),
            value(d.rated_speed_mts),
            value(d.configured_speed_mts),
            value(d.manufacturer.as_deref()),
            value(d.part_number.as_deref())
        )?;
    }
    let f = &r.flags;
    writeln!(
        out,
        "[Flags] ReBAR={} | LargestBARMiB={} | VBS={} | HVCI={} | FastStartup={}",
        value(f.resizable_bar),
        mib(f.gpu_large_bar_bytes),
        cell(&f.vbs_status),
        value(f.hvci_memory_integrity),
        value(f.fast_startup_enabled)
    )?;
    writeln!(
        out,
        "PowerPlan | {} | {}",
        value(f.active_power_plan_name.as_deref()),
        value(f.active_power_plan_guid.as_deref())
    )?;
    writeln!(
        out,
        "[DeviceProblems] Count={} Complete={} IncludeDisabled={}",
        r.device_problems.len(),
        value(r.device_scan_complete),
        r.include_disabled
    )?;
    if !r.device_problems.is_empty() {
        writeln!(out, "Code | Problem | Device | Class | Instance")?;
        for p in &r.device_problems {
            writeln!(
                out,
                "{} | {} | {} | {} | {}",
                p.problem_code,
                cell(&p.problem_name),
                cell(&p.friendly_name),
                cell(&p.class_name),
                cell(&p.instance_id)
            )?;
        }
    }
    let u = &r.usb_pnp_churn;
    writeln!(
        out,
        "[UsbPnpChurn] Hours={} LogAccessible={} Events={}",
        u.lookback_hours,
        u.log_accessible,
        value(
            (u.log_accessible || u.disconnect_reconnect_events > 0)
                .then_some(u.disconnect_reconnect_events)
        )
    )?;
    for d in &u.top_devices {
        writeln!(out, "{} | {}", d.event_count, cell(&d.instance_id))?;
    }
    warnings(out, "Permission", &r.permission_warnings)?;
    warnings(out, "Warning", &r.warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;
    use diag_model::{DisplayOutputReport, GpuAdapterReport, MemoryDimmInfo};

    #[test]
    fn options_are_scoped_by_command() {
        assert!(matches!(
            Cli::try_parse_from([
                "diag-cli",
                "platform",
                "--include-disabled",
                "--with-gpu",
                "--out",
                "a.json",
                "--format",
                "json"
            ])
            .unwrap()
            .command,
            Command::Platform {
                include_disabled: true,
                with_gpu: true,
                ..
            }
        ));
        assert!(Cli::try_parse_from(["diag-cli", "gpu", "--include-disabled"]).is_err());
        assert!(Cli::try_parse_from(["diag-cli", "gpu", "--format", "md"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["diag-cli", "gpu"]).unwrap().command,
            Command::Gpu(_)
        ));
    }
    #[test]
    fn missing_metrics_are_distinct_from_zero_and_cells_are_sanitized() {
        let mut buf = Vec::new();
        graphics(
            &mut buf,
            &GpuAndDisplayReport {
                adapters: vec![GpuAdapterReport {
                    name: "A\r\n|B".into(),
                    vram_current_usage_bytes: Some(0),
                    ..Default::default()
                }],
                displays: vec![DisplayOutputReport {
                    current_refresh_hz: 59.94,
                    max_refresh_hz_at_current_res: Some(60.0),
                    hdr_supported: Some(false),
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .unwrap();
        let mut report = PlatformReport::default();
        report.memory.dimms.push(MemoryDimmInfo {
            slot_locator: "DIMM0".into(),
            ..Default::default()
        });
        system(&mut buf, &report).unwrap();
        let s = String::from_utf8(buf).unwrap();
        for text in [
            "A  ¦B",
            "ProcessUsage/Budget=0.0/-",
            "- | - | false | - | - | 59.940/60.000",
            "59.940/60.000 | false/-",
            "DIMM0 | - | false",
            "ReBAR=-",
            "VBS=Unknown",
            "LogAccessible=false Events=-",
        ] {
            assert!(s.contains(text), "{text} missing in {s}");
        }
    }
    #[test]
    fn measured_thermal_pair_and_vrr_capability_are_visible_with_their_sources() {
        let gpu:GpuAndDisplayReport=serde_json::from_value(serde_json::json!({
            "adapters":[{"telemetry":{
                "provider":"Nvml","core_temp_c":44,"hotspot_temp_c":54,"thermal_delta_c":10,
                "hotspot_source":"NvapiThermalChannels",
                "hotspot_probe":{"nvml_v_status":2,"nvml_legacy_status":2,
                    "nvapi_info_status":0,"nvapi_sample_status":0,"nvapi_result":"Success",
                    "core_q8":11328,"hotspot_q8":13728}
            }}],
            "displays":[{"vrr_supported":false,"vrr":{"currently_capable":false,"source":"NvapiMonitorCaps"}},
                       {"vrr_supported":true,"vrr":{"currently_capable":false,"source":"NvapiMonitorCaps"}},
                       {"display_name":"Unknown"}]
        })).unwrap();
        let mut out = Vec::new();
        graphics(&mut out, &gpu).unwrap();
        let s = String::from_utf8(out).unwrap();
        for expected in [
            "Core/Hotspot/Delta C=44.25/53.62/9.38",
            "HotspotSource=NvapiThermalChannels",
            "NVML V/Legacy=2/2",
            "NVAPI Info/Sample=0/0",
            "false/false | NvapiMonitorCaps",
            "true/false | NvapiMonitorCaps",
            "-/- | - | - | -",
        ] {
            assert!(s.contains(expected), "missing {expected} in {s}");
        }
    }

    #[test]
    fn combined_json_can_be_read_by_diff() {
        let mut snapshot = SystemSnapshot::new(chrono::DateTime::UNIX_EPOCH, 1, None);
        snapshot.gpu = Some(GpuAndDisplayReport::default());
        snapshot.platform = Some(PlatformReport::default());
        let options = Output {
            format: Format::Json,
            out: None,
        };
        let mut buf = Vec::new();
        options.emit(Path::new("."), &mut buf, &snapshot).unwrap();
        assert_eq!(
            serde_json::from_slice::<SystemSnapshot>(&buf).unwrap(),
            snapshot
        );
    }
}
