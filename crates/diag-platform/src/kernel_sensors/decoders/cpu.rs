//! Intel SDM vol. 4, IA32_*_THERM_STATUS, IA32_TEMPERATURE_TARGET,
//! MSR_RAPL_POWER_UNIT, MSR_PKG_ENERGY_STATUS. AMD PPR Family 17h,
//! MSRC001_0299 / 029B. Samples use elapsed monotonic time, never UI time.
use super::{KernelSensorSnapshot, TempReading, Transport, amd, temperature};
use std::{mem::offset_of, time::Instant};
use windows::Win32::System::{
    SystemInformation::{
        GROUP_AFFINITY, GetLogicalProcessorInformationEx, PROCESSOR_RELATIONSHIP,
        RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
    },
    Threading::{GetCurrentThread, SetThreadGroupAffinity},
};

const INTEL: &str = "IntelMSR.bin";

// IA32_PERF_STATUS is model-specific. Do not interpret the operating point
// of an unknown Intel CPU as an Alder/Raptor Lake multiplier.
fn intel_ratio(signature: u32, raw: i64) -> Option<f32> {
    let family = (signature >> 8) & 0xf;
    let model = ((signature >> 12) & 0xf0) | ((signature >> 4) & 0xf);
    if family != 6 || !matches!(model, 0x97 | 0x9a | 0xb7 | 0xba | 0xbf) {
        return None;
    }
    let ratio = ((raw >> 8) & 0xff) as u8;
    (1..=127).contains(&ratio).then_some(f32::from(ratio))
}

fn thermal_active(raw: i64) -> bool {
    // Bit 0 is current status; bit 1 is a sticky historical log.
    raw as u32 != u32::MAX && (raw & 1) != 0
}

#[derive(Default)]
pub(super) struct Energy(Option<(Instant, u32, u32)>);

impl Energy {
    pub(super) fn sample(
        &mut self,
        io: &mut impl Transport,
        module: &'static str,
        unit: i64,
        status: i64,
    ) -> Option<f32> {
        let raw = io.scalar(module, "ioctl_read_msr", &[unit])?;
        if raw == -1 || raw == 0 {
            return None;
        }
        let exponent = ((raw >> 8) & 0x1f) as u32;
        let energy = io.scalar(module, "ioctl_read_msr", &[status])? as u32;
        self.observe(Instant::now(), energy, exponent)
    }

    fn observe(&mut self, now: Instant, energy: u32, exponent: u32) -> Option<f32> {
        let (last, start, previous_unit) = self.0.replace((now, energy, exponent))?;
        let seconds = now.checked_duration_since(last)?.as_secs_f64();
        if !(0.001..=60.).contains(&seconds) || previous_unit != exponent {
            return None;
        }
        // One unsigned rollover. Reject stale intervals, reset discontinuities
        // and stationary counters rather than displaying false package power.
        let joules = f64::from(energy.wrapping_sub(start)) / f64::from(1u32.checked_shl(exponent)?);
        let watts = (joules / seconds) as f32;
        (watts > 0. && watts <= 2000.).then_some(watts)
    }
}

pub(super) enum Processor {
    Intel(Vec<GROUP_AFFINITY>),
    Ryzen {
        family: u32,
        model: u32,
        brand: String,
    },
    Unknown,
}

impl Processor {
    pub(super) fn diagnostic(
        &self,
        io: &mut impl Transport,
        topology: &diag_model::CpuTopologyMap,
    ) -> diag_model::CpuDiagTelemetry {
        let mut result = diag_model::CpuDiagTelemetry::default();
        match self {
            Self::Intel(_) => {
                #[cfg(target_arch = "x86_64")]
                let signature = std::arch::x86_64::__cpuid(1).eax;
                #[cfg(not(target_arch = "x86_64"))]
                let signature = 0;
                for core in &topology.cores {
                    let Some(logical) = core.logical_processor_ids.first() else {
                        continue;
                    };
                    let Some(mask) = 1usize.checked_shl(*logical) else {
                        continue;
                    };
                    if core.affinity_mask & mask == 0 {
                        continue;
                    }
                    let Some(_pinned) = Affinity::bind(&GROUP_AFFINITY {
                        Group: core.group,
                        Mask: mask,
                        ..Default::default()
                    }) else {
                        continue;
                    };
                    // Keep the hottest valid package in this pass, including
                    // multi-socket machines. The pinned CPU is restored by Drop.
                    let tj = target(io.scalar(INTEL, "ioctl_read_msr", &[0x1a2]));
                    if let Some(t) = io
                        .scalar(INTEL, "ioctl_read_msr", &[0x1b1])
                        .and_then(|raw| thermal(tj, raw))
                    {
                        result.pkg_temp_c = Some(result.pkg_temp_c.map_or(t, |old| t.max(old)));
                    }
                    result.cores.push(diag_model::CpuDiagCoreSample {
                        core_index: core.core_index,
                        ratio: io
                            .scalar(INTEL, "ioctl_read_msr", &[0x198])
                            .and_then(|raw| intel_ratio(signature, raw)),
                        thermal_throttled: io
                            .scalar(INTEL, "ioctl_read_msr", &[0x19c])
                            .is_some_and(thermal_active),
                        ..Default::default()
                    });
                }
            }
            Self::Ryzen { family, brand, .. } if (0x17..=0x1a).contains(family) => {
                result.pkg_temp_c = amd::package(io, brand);
            }
            _ => {}
        }
        result
    }

    #[cfg(target_arch = "x86_64")]
    pub(super) fn identify() -> Self {
        use std::arch::x86_64::__cpuid;
        let id = __cpuid(0);
        let vendor = [id.ebx, id.edx, id.ecx].map(u32::to_le_bytes).concat();
        match vendor.as_slice() {
            b"GenuineIntel" => Self::Intel(cores().unwrap_or_default()),
            b"AuthenticAMD" if id.eax >= 1 => {
                let fms = __cpuid(1).eax;
                let family = ((fms >> 8) & 15) + ((fms >> 20) & 255);
                let model = ((fms >> 4) & 15) | ((fms >> 12) & 0xf0);
                let mut bytes = Vec::new();
                if __cpuid(0x80000000).eax >= 0x80000004 {
                    for leaf in 0x80000002..=0x80000004 {
                        let id = __cpuid(leaf);
                        bytes.extend(
                            [id.eax, id.ebx, id.ecx, id.edx]
                                .into_iter()
                                .flat_map(u32::to_le_bytes),
                        );
                    }
                }
                Self::Ryzen {
                    family,
                    model,
                    brand: String::from_utf8_lossy(&bytes).into_owned(),
                }
            }
            _ => Self::Unknown,
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    pub(super) fn identify() -> Self {
        Self::Unknown
    }

    pub(super) fn sample(
        &self,
        io: &mut impl Transport,
        energy: &mut Energy,
        sample: &mut KernelSensorSnapshot,
    ) {
        match self {
            Self::Intel(cores) => {
                sample.cpu_vendor = "Intel".into();
                for (index, core) in cores.iter().enumerate() {
                    let Some(_pinned) = Affinity::bind(core) else {
                        continue;
                    };
                    let tj = target(io.scalar(INTEL, "ioctl_read_msr", &[0x1a2]));
                    if index == 0 {
                        sample.cpu_package_temp_c = io
                            .scalar(INTEL, "ioctl_read_msr", &[0x1b1])
                            .and_then(|v| thermal(tj, v));
                        sample.cpu_package_power_w = energy.sample(io, INTEL, 0x606, 0x611);
                    }
                    if let Some(celsius) = io
                        .scalar(INTEL, "ioctl_read_msr", &[0x19c])
                        .and_then(|v| thermal(tj, v))
                    {
                        sample.cpu_core_temps.push(TempReading {
                            label: format!("Core #{index}"),
                            celsius,
                        });
                    }
                }
            }
            Self::Ryzen {
                family,
                model,
                brand,
            } => {
                sample.cpu_vendor = "AMD".into();
                if (0x17..=0x1a).contains(family) {
                    amd::sample(io, energy, *family, *model, brand, sample);
                }
            }
            Self::Unknown => sample.cpu_vendor = "Unknown".into(),
        }
        sample.cpu_max_core_temp_c = sample
            .cpu_core_temps
            .iter()
            .map(|t| t.celsius)
            .reduce(f32::max);
    }
}

fn target(raw: Option<i64>) -> u8 {
    raw.map(|v| (v >> 16) as u8)
        .filter(|n| (50..=135).contains(n) && *n != 127)
        .unwrap_or(100)
}
fn thermal(target: u8, raw: i64) -> Option<f32> {
    if raw & (1 << 31) == 0 {
        return None;
    }
    let delta = (raw >> 16) as u8;
    temperature(f32::from(target.checked_sub(delta)?))
}

// One set bit per physical core, including hybrid CPUs and processor groups.
// Variable length records may be smaller than the full C union. Decode the
// needed fields using SDK offsets and bounds-checked slices, not a cast.
fn cores() -> Option<Vec<GROUP_AFFINITY>> {
    let mut len = 0;
    // SAFETY: A null first buffer is the documented byte-count query.
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len) };
    if !(1..=1_048_576).contains(&len) {
        return None;
    }
    let mut storage = vec![0_u64; (len as usize).div_ceil(8)];
    // SAFETY: Storage has at least len writable bytes, aligned for the x64
    // SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX header, and remains live.
    unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(storage.as_mut_ptr().cast()),
            &mut len,
        )
    }
    .ok()?;
    let bytes = storage
        .into_iter()
        .flat_map(u64::to_ne_bytes)
        .collect::<Vec<_>>();
    parse_cores(bytes.get(..len as usize)?)
}

fn parse_cores(mut bytes: &[u8]) -> Option<Vec<GROUP_AFFINITY>> {
    const REL: usize = offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Anonymous);
    const COUNT: usize = REL + offset_of!(PROCESSOR_RELATIONSHIP, GroupCount);
    const MASK: usize = REL + offset_of!(PROCESSOR_RELATIONSHIP, GroupMask);
    const GROUP: usize = MASK + offset_of!(GROUP_AFFINITY, Group);
    let mut result = Vec::new();
    while !bytes.is_empty() {
        let len = u32::from_ne_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
        let (data, tail) = bytes.split_at_checked(len)?;
        if i32::from_ne_bytes(data.get(..4)?.try_into().ok()?) != RelationProcessorCore.0
            || u16::from_ne_bytes(data.get(COUNT..COUNT + 2)?.try_into().ok()?) != 1
        {
            return None;
        }
        let group = u16::from_ne_bytes(data.get(GROUP..GROUP + 2)?.try_into().ok()?);
        let bits = usize::from_ne_bytes(data.get(MASK..GROUP)?.try_into().ok()?);
        let mask = 1usize.checked_shl(bits.trailing_zeros())?;
        result.push(GROUP_AFFINITY {
            Group: group,
            Mask: mask,
            ..Default::default()
        });
        bytes = tail;
    }
    Some(result)
}

struct Affinity(GROUP_AFFINITY, std::marker::PhantomData<*mut ()>);
impl Affinity {
    fn bind(core: &GROUP_AFFINITY) -> Option<Self> {
        let mut previous = GROUP_AFFINITY::default();
        // SAFETY: both non-overlapping masks live through this synchronous
        // call. The pseudo-handle refers only to this sampler thread.
        unsafe { SetThreadGroupAffinity(GetCurrentThread(), core, Some(&mut previous)) }
            .as_bool()
            .then(|| Self(previous, std::marker::PhantomData))
    }
}
impl Drop for Affinity {
    fn drop(&mut self) {
        // SAFETY: !Send guard restores the exact mask on its original thread.
        let _ = unsafe { SetThreadGroupAffinity(GetCurrentThread(), &self.0, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn cpu_watchdog_ratio_is_model_specific_and_thermal_is_live_not_latched() {
        assert_eq!(intel_ratio(0x90672, 0x1234_3201), Some(50.));
        assert_eq!(intel_ratio(0xb0671, 0x3a00), Some(58.));
        assert_eq!(intel_ratio(0xb0671, -1), None);
        assert_eq!(intel_ratio(0xb0671, 0), None);
        assert_eq!(intel_ratio(0x306c3, 0x3200), None);
        assert!(thermal_active(0x8000_0001));
        assert!(!thermal_active(0x8000_0002));
        assert!(!thermal_active(-1));
    }
    #[test]
    fn dts_uses_per_core_target_validity_and_fallback() {
        assert_eq!(
            thermal(target(Some(105 << 16)), (1 << 31) | (35 << 16)),
            Some(70.)
        );
        assert_eq!(thermal(target(None), (1 << 31) | (35 << 16)), Some(65.));
        assert_eq!(thermal(100, 30 << 16), None);
        assert_eq!(thermal(100, -1), None);
        assert_eq!(thermal(100, (1 << 31) | (100 << 16)), None);
    }
    #[test]
    fn rapl_wraps_unsigned_counter_and_rejects_unknown_interval() {
        let t = Instant::now();
        let mut energy = Energy::default();
        assert_eq!(energy.observe(t, 0xffff_0000, 16), None);
        assert_eq!(
            energy.observe(t + Duration::from_millis(250), 0x1_0000, 16),
            Some(8.)
        );
        assert_eq!(
            energy.observe(t + Duration::from_millis(250), 0x2_0000, 16),
            None
        );
        assert_eq!(energy.observe(t + Duration::from_secs(1), 0, 16), None);
        assert_eq!(energy.observe(t + Duration::from_secs(2), 1, 17), None);
        assert_eq!(energy.observe(t + Duration::from_secs(100), 100, 17), None);
    }
    #[test]
    fn topology_selects_one_sibling_and_rejects_zero_mask_or_truncation() {
        let mut record = [0u8; 48];
        record[4] = 48;
        record[30] = 1;
        record[32] = 0b1100;
        record[40] = 2;
        let cores = parse_cores(&record).unwrap();
        assert_eq!((cores[0].Mask, cores[0].Group), (4, 2));
        assert!(parse_cores(&record[..42]).is_none());
        record[32] = 0;
        assert!(parse_cores(&record).is_none());
        record[4] = 0;
        assert!(parse_cores(&record).is_none());
    }
}
