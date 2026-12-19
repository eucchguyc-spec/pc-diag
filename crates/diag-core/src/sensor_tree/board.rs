use super::{CpuMemorySample, rows::Rows};
use diag_model::{
    HardwareNodeKind as Hardware, HardwareSensorNode, KernelSensorSnapshot as Kernel,
    SensorCategory::*, SensorIssue, SensorSourceTier::PawnIo, TempReading,
};
use std::collections::{BTreeMap, BTreeSet};

fn degrees(t: Option<f32>) -> Option<f64> {
    t.filter(|v| (1.0..=135.0).contains(v) && *v != 127.)
        .map(f64::from)
}

fn indexed(samples: &[TempReading], prefix: &str) -> BTreeMap<usize, f64> {
    samples
        .iter()
        .filter_map(|t| {
            Some((
                t.label.strip_prefix(prefix)?.parse().ok()?,
                degrees(Some(t.celsius))?,
            ))
        })
        .collect()
}

pub(super) fn motherboard(name: &str, kernel: Option<&Kernel>) -> HardwareSensorNode {
    let subtitle = kernel
        .and_then(|s| s.superio_chip.as_ref())
        .map(|chip| format!("Super I/O: {chip}"));
    let mut rows = Rows::new(
        "mb",
        Hardware::Motherboard,
        if name.trim().is_empty() {
            "Motherboard"
        } else {
            name
        },
        subtitle,
        PawnIo,
    );
    for (id, label, low, high) in [
        ("vcore", "CPU Vcore", 0.4, 1.7),
        ("12v", "+12V", 10.5, 13.5),
        ("5v", "+5V", 4.3, 5.7),
        ("3v3", "+3.3V", 2.8, 3.7),
    ] {
        let voltage = kernel.and_then(|s| {
            let direct = if id == "vcore" { s.cpu_vcore_v } else { None };
            direct
                .into_iter()
                .chain(
                    s.voltages
                        .iter()
                        .filter(|v| {
                            v.label.eq_ignore_ascii_case(label)
                                || (id == "vcore" && v.label.eq_ignore_ascii_case("Vcore"))
                        })
                        .map(|v| v.volts),
                )
                .find(|v| (low..=high).contains(v))
        });
        rows.push(
            Voltages,
            &format!("voltage.{id}"),
            label,
            "V",
            voltage.map(f64::from),
        );
    }
    // Preserve physical channel labels. A generic index is not sufficient
    // evidence to call an input VRM MOS or CPU_FAN.
    let mut temps = BTreeMap::new();
    let mut fans = BTreeMap::new();
    if let Some(k) = kernel {
        for t in &k.board_temps {
            temps.insert(t.label.as_str(), f64::from(t.celsius));
        }
        for f in &k.fans {
            fans.insert(f.label.as_str(), f64::from(f.rpm));
        }
    }
    for (key, label) in [
        ("board", "Motherboard"),
        ("vrm", "VRM MOS"),
        ("chipset", "Chipset"),
    ] {
        let t = temps.remove(label).or_else(|| {
            if key == "board" {
                temps.remove("Motherboard (SYSTIN)")
            } else {
                None
            }
        });
        rows.temp(&format!("temp.{key}"), label, t, 95.);
    }
    for (label, t) in temps {
        rows.temp(
            &format!("temp.input.{}", channel(label)),
            label,
            Some(t),
            95.,
        );
    }
    // MS-7D43 has one pump and two system headers. Keep the existing
    // PUMP_FAN and SYS_FAN2 row IDs even if the tach signal disappears.
    let msi_b660 = ["PRO B660M-A WIFI DDR4 (MS-7D43)", "PRO B660M-A WIFI DDR4"]
        .iter()
        .any(|model| name.trim().eq_ignore_ascii_case(model));
    let headers: &[(&str, &str)] = if msi_b660 {
        &[
            ("0", "CPU_FAN"),
            ("input.PUMP_FAN", "PUMP_FAN"),
            ("sys1", "SYS_FAN1"),
            ("input.SYS_FAN2", "SYS_FAN2"),
        ]
    } else {
        &[("0", "CPU_FAN"), ("pump", "AIO_PUMP"), ("sys1", "SYS_FAN1")]
    };
    for &(key, label) in headers {
        let rpm = fans.remove(label);
        let row = rows.push(Fans, &format!("fan.{key}"), label, "RPM", rpm);
        if rpm.is_none()
            && let Some(fan) =
                kernel.and_then(|k| k.rejected_fans.iter().find(|f| f.label == label))
        {
            row.issue = Some(SensorIssue::FanInput { raw_rpm: fan.rpm });
        }
    }
    for (label, rpm) in fans {
        rows.push(
            Fans,
            &format!("fan.input.{}", channel(label)),
            label,
            "RPM",
            Some(rpm),
        );
    }
    rows.finish()
}

// Escape punctuation rather than dropping it. Two distinct labels must
// not share history when a filtered input disappears from a sample.
fn channel(label: &str) -> String {
    use std::fmt::Write;
    let mut key = String::new();
    for ch in label.bytes() {
        if ch.is_ascii_alphanumeric() || ch == b'_' {
            key.push(char::from(ch));
        } else {
            let _ = write!(key, "%{ch:02x}");
        }
    }
    key
}

pub(super) fn cpu(c: &CpuMemorySample, kernel: Option<&Kernel>) -> HardwareSensorNode {
    let mut rows = Rows::new(
        "cpu",
        Hardware::Cpu,
        if c.name.trim().is_empty() {
            "CPU"
        } else {
            &c.name
        },
        None,
        PawnIo,
    );
    let cores: BTreeMap<_, _> = c.cores.iter().map(|v| (v.index as usize, v)).collect();
    let temps = kernel
        .map(|k| indexed(&k.cpu_core_temps, "Core #"))
        .unwrap_or_default();
    rows.temp(
        "temp.package",
        "Package",
        degrees(kernel.and_then(|k| k.cpu_package_temp_c)),
        95.,
    );
    rows.temp(
        "temp.max",
        "Max Core",
        degrees(kernel.and_then(|k| k.cpu_max_core_temp_c))
            .or_else(|| temps.values().copied().reduce(f64::max)),
        95.,
    );
    for index in cores.keys().chain(temps.keys()).collect::<BTreeSet<_>>() {
        rows.temp(
            &format!("temp.core.{index}"),
            &format!("Core #{index}"),
            temps.get(index).copied(),
            95.,
        );
    }
    rows.push(
        Powers,
        "power.package",
        "Package Power",
        "W",
        kernel.and_then(|k| k.cpu_package_power_w).map(f64::from),
    );
    rows.user_mode();
    rows.push(
        Clocks,
        "clock.effective",
        "Effective Clock",
        "MHz",
        c.effective_mhz,
    );
    for (index, core) in &cores {
        rows.push(
            Clocks,
            &format!("clock.core.{index}"),
            &format!("Core #{index}"),
            "MHz",
            core.clock_mhz,
        );
    }
    rows.push(Utilization, "load.total", "Total CPU", "%", c.total_pct);
    // Turbo ratios legitimately exceed 100% of nominal frequency.
    rows.push(
        Utilization,
        "load.performance",
        "Processor Performance",
        "%",
        c.performance_pct,
    );
    for (index, core) in &cores {
        rows.push(
            Utilization,
            &format!("load.core.{index}"),
            &format!("Core #{index}"),
            "%",
            core.load_pct,
        );
    }
    rows.finish()
}

pub(super) fn memory(
    name: &str,
    dimms: usize,
    c: &CpuMemorySample,
    kernel: Option<&Kernel>,
) -> HardwareSensorNode {
    let mut rows = Rows::new(
        "ram",
        Hardware::Memory,
        if name.trim().is_empty() {
            "Memory"
        } else {
            name
        },
        None,
        PawnIo,
    );
    let temps = kernel
        .map(|k| indexed(&k.dimm_temps, "DIMM #"))
        .unwrap_or_default();
    // Prefer actual bus addresses when all modules are accounted for,
    // including identified sensors that failed this particular read.
    let mut indices: BTreeSet<_> = temps.keys().copied().collect();
    if let Some(k) = kernel {
        for probe in &k.dimm_probes {
            if (1..=8).contains(&probe.index)
                && probe.status != diag_model::DimmThermalStatus::Unknown
            {
                indices.insert(usize::from(probe.index));
            }
        }
    }
    if indices.len() < dimms.clamp(1, 256) {
        // Anonymous placeholders carry no claim about physical slot order.
        for index in 1..=dimms.clamp(1, 256) {
            indices.insert(index);
            if indices.len() >= dimms.clamp(1, 256) {
                break;
            }
        }
    }
    for index in indices {
        let row = rows.temp(
            &format!("temp.dimm.{index}"),
            &format!("DIMM #{index}"),
            temps.get(&index).copied(),
            85.,
        );
        if row.value.is_none()
            && let Some(probe) =
                kernel.and_then(|k| k.dimm_probes.iter().find(|p| usize::from(p.index) == index))
        {
            row.issue = Some(SensorIssue::Dimm { probe: *probe });
        }
    }
    rows.user_mode();
    rows.push(Utilization, "load", "Memory Load", "%", c.load_pct);
    rows.push(
        Data,
        "used",
        "Used Physical",
        "GB",
        c.used_bytes.map(|v| v as f64 / 1e9),
    );
    rows.push(
        Data,
        "available",
        "Available Physical",
        "GB",
        c.available_bytes.map(|v| v as f64 / 1e9),
    );
    rows.finish()
}
