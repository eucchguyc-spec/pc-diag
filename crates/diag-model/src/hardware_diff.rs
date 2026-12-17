//! Compare configuration, diagnostic state and selected measured quantities.
mod activity;
mod cpu;
mod devices;
pub(crate) use cpu::cpu_degradation;
pub(crate) use devices::devices;
mod extended;
mod sensors;
pub(crate) use activity::{installations, readiness};
pub(crate) use extended::{correlations, events, session, storage};
pub(crate) use sensors::{kernel_sensors, sensor_tree};

use crate::{
    DiagnosticTag, DisplayOutputReport, GpuAdapterReport, GpuAndDisplayReport, PlatformReport,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareChange {
    pub target: String,
    pub field: String,
    pub old: Value,
    pub new: Value,
}

#[derive(Default)]
struct Changes(Vec<HardwareChange>);

impl Changes {
    fn compare<T: Serialize + PartialEq>(&mut self, target: &str, field: &str, old: T, new: T) {
        if old != new {
            self.0.push(HardwareChange {
                target: target.into(),
                field: field.into(),
                old: json!(old),
                new: json!(new),
            });
        }
    }

    fn tags(&mut self, target: &str, old: &[DiagnosticTag], new: &[DiagnosticTag]) {
        let a: BTreeSet<_> = old.iter().collect();
        let b: BTreeSet<_> = new.iter().collect();
        for tag in a.symmetric_difference(&b) {
            self.compare(target, "tag", a.get(tag), b.get(tag));
        }
    }
}

fn key(s: &str) -> String {
    s.trim().to_ascii_uppercase()
}

// Match unique keys, strongest first. Ambiguous names never collapse two
// identical cards or two monitors into one. LUID is local to a Windows boot.
fn pair<T>(old: &[T], new: &[T], keys: &[fn(&T) -> String]) -> Vec<(Option<usize>, Option<usize>)> {
    fn unique<T>(
        items: &[T],
        free: impl Fn(usize) -> bool,
        key: fn(&T) -> String,
    ) -> BTreeMap<String, Option<usize>> {
        let mut map = BTreeMap::new();
        for (i, item) in items.iter().enumerate().filter(|(i, _)| free(*i)) {
            let id = key(item);
            if !id.is_empty() {
                map.entry(id).and_modify(|v| *v = None).or_insert(Some(i));
            }
        }
        map
    }
    let mut matched = vec![None; old.len()];
    let mut used = vec![false; new.len()];
    for &key in keys {
        let a = unique(old, |i| matched[i].is_none(), key);
        let b = unique(new, |j| !used[j], key);
        for (k, i) in a {
            if let (Some(i), Some(&Some(j))) = (i, b.get(&k)) {
                matched[i] = Some(j);
                used[j] = true;
            }
        }
    }
    matched
        .into_iter()
        .enumerate()
        .map(|(i, j)| (Some(i), j))
        .chain(
            used.into_iter()
                .enumerate()
                .filter(|(_, v)| !*v)
                .map(|(j, _)| (None, Some(j))),
        )
        .collect()
}

fn pci(g: &GpuAdapterReport) -> String {
    if g.vendor_id == 0 && g.device_id == 0 {
        return key(&g.name);
    }
    format!(
        "{:04X}:{:04X}:{:08X}",
        g.vendor_id, g.device_id, g.subsystem_id
    )
}
fn gpu_id(g: &GpuAdapterReport) -> String {
    g.instance_id
        .clone()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("{}@{}", pci(g), g.luid))
}
fn monitor(d: &DisplayOutputReport) -> String {
    d.monitor_device_path
        .clone()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| d.display_name.clone())
}

fn primary(report: &GpuAndDisplayReport) -> Option<&DisplayOutputReport> {
    report.displays.iter().find(|d| d.is_primary)
}
fn attached_to(d: &DisplayOutputReport, g: &GpuAdapterReport) -> bool {
    !d.adapter_luid.is_empty()
        && std::iter::once(&g.luid)
            .chain(&g.alias_luids)
            .any(|luid| luid.eq_ignore_ascii_case(&d.adapter_luid))
}

fn primary_adapter(report: &GpuAndDisplayReport) -> Option<Value> {
    let d = primary(report)?;
    let mut data = json!({"luid":d.adapter_luid,"name":d.adapter_name});
    if let Some(id) = report
        .adapters
        .iter()
        .find(|g| attached_to(d, g))
        .and_then(|g| g.instance_id.as_deref())
        .filter(|id| !id.is_empty())
    {
        data["instance_id"] = json!(id);
    }
    Some(data)
}

pub(crate) fn graphics(
    old: &GpuAndDisplayReport,
    new: &GpuAndDisplayReport,
) -> (Vec<HardwareChange>, Vec<HardwareChange>) {
    let mut gpu = Changes::default();
    let mut displays = Changes::default();
    let pairs = pair(
        &old.adapters,
        &new.adapters,
        &[
            |g| key(g.instance_id.as_deref().unwrap_or_default()),
            pci,
            |g| format!("{}@{}", pci(g), key(&g.luid)),
        ],
    );
    let adapters_complete =
        old.adapters_complete != Some(false) && new.adapters_complete != Some(false);
    let displays_complete =
        old.displays_complete != Some(false) && new.displays_complete != Some(false);
    gpu.compare(
        "gpu",
        "adapters_complete",
        old.adapters_complete,
        new.adapters_complete,
    );
    displays.compare(
        "display",
        "displays_complete",
        old.displays_complete,
        new.displays_complete,
    );
    let mut same_card = false;
    for (i, j) in pairs {
        match (i.map(|i| &old.adapters[i]), j.map(|j| &new.adapters[j])) {
            (Some(a), Some(b)) => {
                let id = gpu_id(b);
                // A unique PCI model is a fallback for missing identities.
                // It cannot override two distinct, known device instances.
                if let (Some(x), Some(y)) = (&a.instance_id, &b.instance_id)
                    && !x.is_empty()
                    && !y.is_empty()
                    && !x.eq_ignore_ascii_case(y)
                {
                    if adapters_complete {
                        gpu.compare("gpu", "adapter", gpu_id(a), id);
                    }
                    continue;
                }
                same_card |= primary(old).is_some_and(|d| attached_to(d, a))
                    && primary(new).is_some_and(|d| attached_to(d, b));
                gpu.compare(&id, "driver_version", &a.driver_version, &b.driver_version);
                gpu.compare(&id, "pcie_link", &a.pcie_link, &b.pcie_link);
                gpu.tags(&id, &a.tags, &b.tags);
            }
            (a, b) if adapters_complete => {
                gpu.compare("gpu", "adapter", a.map(gpu_id), b.map(gpu_id))
            }
            _ => {}
        }
    }
    if adapters_complete && displays_complete {
        gpu.tags("gpu", &old.tags, &new.tags);
    }
    displays.compare(
        "display",
        "mpo_registry_disabled",
        old.mpo_registry_disabled,
        new.mpo_registry_disabled,
    );
    if !displays_complete {
        return (gpu.0, displays.0);
    }
    if adapters_complete && !same_card {
        displays.compare(
            "primary",
            "adapter",
            primary_adapter(old),
            primary_adapter(new),
        );
    }
    for (i, j) in pair(
        &old.displays,
        &new.displays,
        &[
            |d| key(d.monitor_device_path.as_deref().unwrap_or_default()),
            |d| key(d.monitor_name.as_deref().unwrap_or_default()),
            |d| key(&d.display_name),
        ],
    ) {
        match (i.map(|i| &old.displays[i]), j.map(|j| &new.displays[j])) {
            (Some(a), Some(b)) => {
                let id = monitor(b);
                displays.compare(&id, "is_primary", a.is_primary, b.is_primary);
                displays.compare(&id, "resolution", [a.width, a.height], [b.width, b.height]);
                if (a.current_refresh_hz - b.current_refresh_hz).abs() >= 0.001 {
                    displays.compare(
                        &id,
                        "current_refresh_hz",
                        a.current_refresh_hz,
                        b.current_refresh_hz,
                    );
                }
                displays.compare(
                    &id,
                    "max_refresh_hz_at_current_res",
                    a.max_refresh_hz_at_current_res,
                    b.max_refresh_hz_at_current_res,
                );
                displays.compare(&id, "vrr_supported", a.vrr_supported, b.vrr_supported);
                displays.compare(&id, "hdr_supported", a.hdr_supported, b.hdr_supported);
                displays.compare(&id, "mpo_supported", a.mpo_supported, b.mpo_supported);
                displays.compare(&id, "hdr_enabled", a.hdr_enabled, b.hdr_enabled);
                let comparable = |d: &DisplayOutputReport| {
                    d.tags
                        .iter()
                        .copied()
                        .filter(|tag| adapters_complete || *tag != DiagnosticTag::OutputOnIgpu)
                        .collect::<Vec<_>>()
                };
                displays.tags(&id, &comparable(a), &comparable(b));
            }
            (a, b) => displays.compare("display", "monitor", a.map(monitor), b.map(monitor)),
        }
    }
    (gpu.0, displays.0)
}

fn slots(m: &crate::MemoryTopologyReport) -> BTreeMap<String, &crate::MemoryDimmInfo> {
    let mut index = BTreeMap::new();
    let mut occurrences = BTreeMap::new();
    for d in &m.dimms {
        let location = format!("{}|{}", key(&d.slot_locator), key(&d.bank_locator));
        let count = occurrences.entry(location.clone()).or_insert(0);
        *count += 1;
        index.insert(format!("{location}#{count}"), d);
    }
    index
}

fn firmware(changes: &mut Changes, old: &PlatformReport, new: &PlatformReport) {
    changes.compare(
        "bios",
        "version",
        old.bios.as_ref().map(|b| &b.version),
        new.bios.as_ref().map(|b| &b.version),
    );
    let (a, b) = (&old.memory, &new.memory);
    changes.compare(
        "memory",
        "total_capacity_bytes",
        a.total_capacity_bytes,
        b.total_capacity_bytes,
    );
    changes.compare(
        "memory",
        "populated_slots",
        a.populated_slots,
        b.populated_slots,
    );
    let (a, b) = (slots(a), slots(b));
    for id in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
        let (x, y) = (a.get(id), b.get(id));
        changes.compare(
            id,
            "populated",
            x.map(|d| d.populated),
            y.map(|d| d.populated),
        );
        changes.compare(
            id,
            "capacity_bytes",
            x.map(|d| d.capacity_bytes),
            y.map(|d| d.capacity_bytes),
        );
        changes.compare(
            id,
            "configured_speed_mts",
            x.and_then(|d| d.configured_speed_mts),
            y.and_then(|d| d.configured_speed_mts),
        );
        changes.compare(
            id,
            "rated_speed_mts",
            x.and_then(|d| d.rated_speed_mts),
            y.and_then(|d| d.rated_speed_mts),
        );
    }
}

pub(crate) fn platform(old: &PlatformReport, new: &PlatformReport) -> Vec<HardwareChange> {
    let mut changes = Changes::default();
    let memory_complete =
        old.smbios_available != Some(false) && new.smbios_available != Some(false);
    let pnp_complete =
        old.device_scan_complete != Some(false) && new.device_scan_complete != Some(false);
    changes.compare(
        "platform",
        "smbios_available",
        old.smbios_available,
        new.smbios_available,
    );
    changes.compare(
        "platform",
        "device_scan_complete",
        old.device_scan_complete,
        new.device_scan_complete,
    );
    changes.compare(
        "platform",
        "include_disabled",
        old.include_disabled,
        new.include_disabled,
    );
    if memory_complete {
        firmware(&mut changes, old, new);
    }
    let (a, b) = (&old.flags, &new.flags);
    changes.compare("flags", "resizable_bar", a.resizable_bar, b.resizable_bar);
    changes.compare(
        "flags",
        "gpu_large_bar_bytes",
        a.gpu_large_bar_bytes,
        b.gpu_large_bar_bytes,
    );
    changes.compare("flags", "vbs_status", &a.vbs_status, &b.vbs_status);
    // Legacy snapshots could store a configured value in the runtime flag.
    let config_only = |p: &PlatformReport| {
        p.flags.hvci_sources.is_none() && p.warnings.iter().any(|s| s == "HVCI:ConfigurationOnly")
    };
    if !config_only(old) && !config_only(new) {
        changes.compare(
            "flags",
            "hvci_memory_integrity",
            a.hvci_memory_integrity,
            b.hvci_memory_integrity,
        );
    }
    changes.compare(
        "flags",
        "fast_startup_enabled",
        a.fast_startup_enabled,
        b.fast_startup_enabled,
    );
    changes.compare(
        "flags",
        "active_power_plan_guid",
        a.active_power_plan_guid.as_deref().map(key),
        b.active_power_plan_guid.as_deref().map(key),
    );
    changes.compare(
        "flags",
        "active_power_plan_name",
        &a.active_power_plan_name,
        &b.active_power_plan_name,
    );
    if pnp_complete {
        let devices = |p: &PlatformReport| {
            p.device_problems
                .iter()
                .map(|d| (key(&d.instance_id), d.problem_code))
                .collect::<BTreeMap<_, _>>()
        };
        let (a, b) = (devices(old), devices(new));
        for id in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
            // A Code 22 omitted by a filter is not proof of resolution.
            if old.include_disabled != new.include_disabled
                && matches!((a.get(id), b.get(id)), (Some(22), None) | (None, Some(22)))
            {
                continue;
            }
            changes.compare(id, "problem_code", a.get(id), b.get(id));
        }
    }
    let comparable_tags = |r: &PlatformReport| {
        r.tags
            .iter()
            .copied()
            .filter(|tag| match tag {
                DiagnosticTag::SingleChannel
                | DiagnosticTag::DimmMismatch
                | DiagnosticTag::RamBaseClock => memory_complete,
                DiagnosticTag::DeviceProblemCode => pnp_complete,
                DiagnosticTag::UsbPnpChurn => {
                    old.usb_pnp_churn.log_accessible && new.usb_pnp_churn.log_accessible
                }
                _ => true,
            })
            .collect::<Vec<_>>()
    };
    changes.tags("platform", &comparable_tags(old), &comparable_tags(new));
    changes.0
}
