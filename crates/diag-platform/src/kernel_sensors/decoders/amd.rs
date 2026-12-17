//! SMN temperature fields follow Linux hwmon/k10temp.c. SVI2 planes and
//! version-specific PM fields follow the hardware layouts documented by
//! LibreHardwareMonitor (Hardware/Cpu/Amd17Cpu.cs and Hardware/RyzenSMU.cs).
use super::voltage::Rail;
use super::{IsabusMutexGuard, KernelSensorSnapshot, Transport, cpu::Energy, temperature};

const ZEN: &str = "AMDFamily17.bin";
const SMU: &str = "RyzenSMU.bin";

pub(super) fn package(io: &mut impl Transport, brand: &str) -> Option<f32> {
    let _pci = IsabusMutexGuard::pci().ok()?;
    smn(io, 0x59800).and_then(|bits| tdie(bits, brand))
}

pub(super) fn sample(
    io: &mut impl Transport,
    energy: &mut Energy,
    family: u32,
    model: u32,
    brand: &str,
    out: &mut KernelSensorSnapshot,
) {
    // Energy counters provide package watts on older processors without a
    // recognized PM table. Do not confuse configured PPT limits with power.
    out.cpu_package_power_w = energy.sample(io, ZEN, 0xc001_0299, 0xc001_029b);
    let Ok(_pci) = IsabusMutexGuard::pci() else {
        return;
    };
    out.cpu_package_temp_c = smn(io, 0x59800).and_then(|bits| tdie(bits, brand));
    out.cpu_vcore_v = svi2(io, family, model);

    if matches!(family, 0x19 | 0x1a)
        && let Some(pm) = read_pm(io)
    {
        out.cpu_package_power_w = pm.ppt.or(out.cpu_package_power_w);
        out.cpu_package_temp_c = out.cpu_package_temp_c.or(pm.temp);
        out.cpu_vcore_v = pm.vdd.or(out.cpu_vcore_v);
    }
    if let Some(volts) = out.cpu_vcore_v {
        Rail::Core.record(out, volts);
    }
}

fn smn(io: &mut impl Transport, address: i64) -> Option<u32> {
    let value = io.scalar(ZEN, "ioctl_read_smn", &[address])? as u32;
    (value != u32::MAX).then_some(value)
}

fn tdie(bits: u32, brand: &str) -> Option<f32> {
    let mut celsius = (bits >> 21) as f32 * 0.125;
    if bits & (1 << 19) != 0 || (bits >> 16) & 3 == 3 {
        celsius -= 49.;
    }
    let offset = if ["1600X", "1700X", "1800X"]
        .iter()
        .any(|id| brand.contains(id))
    {
        20.
    } else if brand.contains("Threadripper 19") || brand.contains("Threadripper 29") {
        27.
    } else if brand.contains("2700X") {
        10.
    } else {
        0.
    };
    temperature(celsius - offset)
}

fn valid_vcore(volts: f32) -> Option<f32> {
    Rail::Core.valid(volts)
}

fn svi2(io: &mut impl Transport, family: u32, model: u32) -> Option<f32> {
    let plane = match (family, model) {
        (0x17, 0x01 | 0x08 | 0x11 | 0x18) => 0x5a00c,
        (0x17, 0x31) => 0x5a014,
        (0x17, 0x71) | (0x19, 0x21) => 0x5a010,
        _ => return None,
    };
    if smn(io, 0x5a008)? & 1 != 0 {
        return None;
    }
    let value = smn(io, plane)?;
    if value == 0 {
        return None;
    }
    let vid = (value >> 16) & 0xff;
    valid_vcore(1.55 - 0.00625 * vid as f32)
}

#[derive(Debug, PartialEq)]
struct Telemetry {
    ppt: Option<f32>,
    temp: Option<f32>,
    vdd: Option<f32>,
}

// PawnIO packs two little-endian IEEE-754 readings in each 64-bit cell.
// No generic SMU command, arbitrary physical address or write interface.
fn read_pm(io: &mut impl Transport) -> Option<Telemetry> {
    let mut metadata = [0; 2];
    io.request(SMU, "ioctl_resolve_pm_table", &[], &mut metadata)?;
    let version = metadata[0];
    if !matches!(version, 0x0054_0004 | 0x0062_1202) || metadata[1] == 0 {
        return None;
    }
    io.request(SMU, "ioctl_update_pm_table", &[], &mut [])?;
    let mut table = [0; 24];
    io.request(SMU, "ioctl_read_pm_table", &[], &mut table)?;
    decode_pm(version, &table)
}
fn decode_pm(version: i64, table: &[i64]) -> Option<Telemetry> {
    let value = |index: usize| {
        let bits = (*table.get(index / 2)? >> (32 * (index % 2))) as u32;
        Some(f32::from_bits(bits))
    };
    let (ppt, vdd) = match version {
        0x0054_0004 => (3, value(47).and_then(valid_vcore)), // Raphael VDDCR
        0x0062_1202 => (1, None), // Granite Ridge field 52 is a temperature!
        _ => return None,
    };
    Some(Telemetry {
        ppt: value(ppt).filter(|w| *w > 0. && *w <= 2000.),
        temp: value(11).and_then(temperature),
        vdd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svi2_requires_the_documented_plane_and_enabled_telemetry() {
        struct Plane(i64);
        impl Transport for Plane {
            fn request(
                &mut self,
                module: &'static str,
                name: &'static str,
                input: &[i64],
                out: &mut [i64],
            ) -> Option<()> {
                assert_eq!((module, name), (ZEN, "ioctl_read_smn"));
                out[0] = match input {
                    [0x5a008] => self.0,
                    [0x5a010] => 48 << 16,
                    [0x5a014] => 56 << 16,
                    [0x5a00c] => 0,
                    _ => panic!("unexpected SVI2 register"),
                };
                Some(())
            }
        }
        assert_eq!(svi2(&mut Plane(0), 0x17, 0x71), Some(1.25));
        assert_eq!(svi2(&mut Plane(1), 0x17, 0x71), None);
        assert_eq!(svi2(&mut Plane(0), 0x17, 0x01), None);
        assert_eq!(svi2(&mut Plane(0), 0x19, 0x61), None);
    }

    #[test]
    fn zen_decodes_smu_ranges_and_model_offsets() {
        assert_eq!(tdie(600 << 21, "Ryzen 7 1700X"), Some(55.));
        assert_eq!(tdie((800 << 21) | (1 << 19), "Ryzen 9 7950X"), Some(51.));
        assert_eq!(tdie((800 << 21) | (3 << 16), "Ryzen 9 9950X"), Some(51.));
        assert_eq!(tdie(u32::MAX, ""), None);
        assert_eq!(tdie(0, ""), None);
    }

    #[test]
    fn zen_pm_table_version_selects_measured_power_not_limits() {
        let mut table = [0i64; 24];
        let high = |v: f32| i64::from(v.to_bits()) << 32;
        table[0] = high(33.) | i64::from(200f32.to_bits());
        table[1] = high(44.);
        table[5] = high(50.);
        table[23] = high(1.25);
        assert_eq!(
            decode_pm(0x0054_0004, &table),
            Some(Telemetry {
                ppt: Some(44.),
                temp: Some(50.),
                vdd: Some(1.25)
            })
        );
        assert_eq!(
            decode_pm(0x0062_1202, &table),
            Some(Telemetry {
                ppt: Some(33.),
                temp: Some(50.),
                vdd: None
            })
        );
        assert_eq!(decode_pm(0x0054_0005, &table), None);
        table[1] = high(f32::NAN);
        table[5] = high(127.);
        assert_eq!(
            decode_pm(0x0054_0004, &table[..8]),
            Some(Telemetry {
                ppt: None,
                temp: None,
                vdd: None
            })
        );
    }
}
