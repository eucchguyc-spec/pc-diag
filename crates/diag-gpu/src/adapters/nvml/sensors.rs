//! Device-wide counters for the monitor. Recording keeps its short NVML path.
//! Layout and field IDs: NVIDIA/go-nvml pkg/nvml/nvml.h.
use super::{Device, FanSpeedV1, GpuTelemetry, Query, Reader, sample};
use diag_model::MemoryTempProbe;

type Indexed = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type Clock = unsafe extern "C" fn(Device, i32, *mut u32) -> i32;
type Fields = unsafe extern "C" fn(Device, i32, *mut FieldValue) -> i32;
type GetThermalSettings = unsafe extern "C" fn(Device, u32, *mut ThermalSettings) -> i32;
const MEMORY_TEMP: u32 = 82;
const THERMAL_TARGET_ALL: u32 = 15;
const THERMAL_TARGET_MEMORY: i32 = 2;
const NOT_SUPPORTED: i32 = 3;
const GRAPHICS_CLOCK: i32 = 0;
const MEMORY_CLOCK: i32 = 2;

#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

// Use the original nvmlMemory_t ABI. Windows and Linux use the same 3x u64
// layout. Reject sentinel values and inconsistent counters.
fn used(memory: Memory) -> Option<u64> {
    (memory.total > 0
        && memory.total != u64::MAX
        && memory.used <= memory.total
        && memory.free <= memory.total)
        .then_some(memory.used)
}

#[repr(C)]
#[derive(Default)]
struct FieldValue {
    id: u32,
    scope: u32,
    timestamp: i64,
    latency_us: i64,
    value_type: i32,
    status: i32,
    // nvmlValue_t has 8-byte size and alignment. Initialize all bits and
    // decode only the bytes selected by the validated nvmlValueType_t.
    bits: u64,
}

// NVML_MAX_THERMAL_SENSORS_PER_GPU is 3. Use signed integers for C enums
// so future driver values and UNKNOWN (-1) are always valid representations.
#[repr(C)]
#[derive(Default)]
struct ThermalSensor {
    controller: i32,
    minimum: i32,
    maximum: i32,
    current: i32,
    target: i32,
}

#[repr(C)]
#[derive(Default)]
struct ThermalSettings {
    count: u32,
    sensors: [ThermalSensor; 3],
}

const _: () = {
    assert!(size_of::<FieldValue>() == 40);
    assert!(std::mem::offset_of!(FieldValue, bits) == 32);
    assert!(size_of::<Utilization>() == 8);
    assert!(size_of::<Memory>() == 24);
    assert!(size_of::<ThermalSensor>() == 20);
    assert!(std::mem::offset_of!(ThermalSensor, current) == 12);
    assert!(std::mem::offset_of!(ThermalSensor, target) == 16);
    assert!(size_of::<ThermalSettings>() == 64);
    assert!(std::mem::offset_of!(ThermalSettings, sensors) == 4);
};

impl FieldValue {
    fn temperature(self) -> Option<i32> {
        if self.status != 0 || self.id != MEMORY_TEMP {
            return None;
        }
        let c = match self.value_type {
            0 => f64::from_bits(self.bits),
            1 | 2 => f64::from(self.bits as u32), // ULONG is 32-bit on Windows.
            3 => self.bits as f64,
            4 => (self.bits as i64) as f64,
            5 => f64::from(self.bits as i32),
            6 => f64::from(self.bits as u16),
            _ => return None,
        };
        ((1.0..=135.0).contains(&c) && c.round() != 127.).then_some(c.round() as i32)
    }
}

fn memory_temperature(
    query: impl FnOnce(&mut FieldValue) -> Option<i32>,
    thermal: impl FnOnce(&mut ThermalSettings) -> Option<i32>,
) -> (Option<i32>, MemoryTempProbe) {
    let mut field = FieldValue {
        id: MEMORY_TEMP,
        status: -1,
        ..Default::default()
    };
    let mut probe = MemoryTempProbe {
        nvml_query_status: query(&mut field),
        ..Default::default()
    };
    // A successful batch can still contain a per-field error. Never
    // interpret untouched output bytes as a measured zero or status.
    if probe.nvml_query_status == Some(0) {
        if field.id != MEMORY_TEMP || field.status == -1 {
            return (None, probe);
        }
        probe.nvml_field_status = Some(field.status);
        if let Some(temp) = field.temperature() {
            return (Some(temp), probe);
        }
    }
    // One optional public query for missing/unsupported or sentinel values.
    // Don't retry a lost GPU, a permissions error or an invalid request.
    if !matches!(
        probe.nvml_field_status.or(probe.nvml_query_status),
        None | Some(0 | NOT_SUPPORTED)
    ) {
        return (None, probe);
    }
    let mut packet = ThermalSettings::default();
    probe.nvml_thermal_status = thermal(&mut packet);
    if probe.nvml_thermal_status == Some(0)
        && let Some(sensors) = packet.sensors.get(..packet.count as usize)
    {
        probe.thermal_targets = sensors.iter().map(|s| s.target).collect();
        let mut matches = sensors.iter().filter(|s| s.target == THERMAL_TARGET_MEMORY);
        if let (Some(sensor), None) = (matches.next(), matches.next()) {
            probe.memory_target_c = Some(sensor.current);
        }
    }
    let temp = probe
        .memory_target_c
        .filter(|&c| (1..=135).contains(&c) && c != 127);
    (temp, probe)
}

impl Reader {
    pub(in crate::adapters) fn sensors(&self) -> GpuTelemetry {
        let mut t = self.sample(true);
        let dll = &self.dll;
        let device = self.device;
        // SAFETY: these calls use the live per-reader handle and exact nvml.h
        // signatures. Every output is initialized and checked before use.
        unsafe {
            if let Some(load) = sample(Utilization::default(), |out| {
                Some(dll
                    .get::<Query<Utilization>>(b"nvmlDeviceGetUtilizationRates\0")
                    .ok()?(device, out))
            }) {
                t.gpu_load_pct = (load.gpu <= 100).then_some(load.gpu);
                t.memory_controller_pct = (load.memory <= 100).then_some(load.memory);
            }
            t.vram_used_bytes = sample(Memory::default(), |out| {
                Some(dll
                    .get::<Query<Memory>>(b"nvmlDeviceGetMemoryInfo\0")
                    .ok()?(device, out))
            })
            .and_then(used);
            let clock = |kind| {
                sample(0, |out| {
                    Some(dll.get::<Clock>(b"nvmlDeviceGetClockInfo\0").ok()?(
                        device, kind, out,
                    ))
                })
                .filter(|n| (1..=100_000).contains(n))
            };
            t.graphics_clock_mhz = clock(GRAPHICS_CLOCK);
            t.memory_clock_mhz = clock(MEMORY_CLOCK);
            let (temp, probe) = memory_temperature(
                |out| {
                    Some(dll.get::<Fields>(b"nvmlDeviceGetFieldValues\0").ok()?(
                        device, 1, out,
                    ))
                },
                |out| {
                    Some(dll
                        .get::<GetThermalSettings>(b"nvmlDeviceGetThermalSettings\0")
                        .ok()?(
                        device, THERMAL_TARGET_ALL, out
                    ))
                },
            );
            t.memory_junction_temp_c = temp;
            t.memory_temp_probe = Some(probe);
            let count = sample(0, |out| {
                Some(dll.get::<Query<u32>>(b"nvmlDeviceGetNumFans\0").ok()?(
                    device, out,
                ))
            });
            let speed = dll.get::<Indexed>(b"nvmlDeviceGetFanSpeed_v2\0").ok();
            let rpm = dll
                .get::<Query<FanSpeedV1>>(b"nvmlDeviceGetFanSpeedRPM\0")
                .ok();
            for i in 0..count.filter(|n| *n <= 32).unwrap_or(1) {
                let pct =
                    sample(0, |out| Some(speed.as_ref()?(device, i, out))).filter(|n| *n <= 100);
                let measured = if i == 0 {
                    t.fan_rpm
                } else {
                    let slot = FanSpeedV1 {
                        version: size_of::<FanSpeedV1>() as u32 | (1 << 24),
                        fan: i,
                        speed: 0,
                    };
                    sample(slot, |out| Some(rpm.as_ref()?(device, out))).map(|fan| fan.speed)
                };
                t.fan_percents.push(pct.or_else(|| {
                    (i == 0 && count.unwrap_or(1) == 1)
                        .then_some(t.fan_percent)
                        .flatten()
                }));
                t.fan_rpms.push(measured);
            }
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_probe_records_api_and_field_results_independently() {
        for (query_status, field_status, temp) in [(0, 0, Some(61)), (0, 4, None), (4, 0, None)] {
            let (got, probe) = memory_temperature(
                |field| {
                    assert_eq!(field.id, 82);
                    field.bits = 61;
                    field.value_type = 1;
                    field.status = field_status;
                    Some(query_status)
                },
                |_| panic!("No fallback on successful field or denied query"),
            );
            assert_eq!(got, temp);
            assert_eq!(probe.nvml_query_status, Some(query_status));
            assert_eq!(
                probe.nvml_field_status,
                (query_status == 0).then_some(field_status)
            );
            assert_eq!(probe.nvml_thermal_status, None);
        }
    }

    #[test]
    fn only_accept_explicit_memory_target_and_bounded_packet() {
        for (count, kind, raw, expected) in [
            (2, 2, 64, Some(64)),
            (1, 2, 64, None),
            (2, 2, 0, None),
            (2, 2, 127, None),
            (2, 8, 64, None),
            (4, 2, 64, None),
        ] {
            let (temp, probe) = memory_temperature(
                |field| {
                    field.status = 3;
                    Some(0)
                },
                |packet| {
                    packet.count = count;
                    packet.sensors[0].target = 1;
                    packet.sensors[0].current = 51;
                    packet.sensors[1].target = kind;
                    packet.sensors[1].current = raw;
                    Some(0)
                },
            );
            assert_eq!(temp, expected);
            assert_eq!(probe.nvml_field_status, Some(3));
            assert_eq!(probe.nvml_thermal_status, Some(0));
            if count == 1 {
                assert_eq!(probe.thermal_targets, [1]);
            }
        }
    }

    #[test]
    fn missing_symbol_and_failed_fallback_leave_no_temperature() {
        let (temp, probe) = memory_temperature(|_| None, |_| Some(3));
        assert_eq!(temp, None);
        assert_eq!(probe.nvml_query_status, None);
        assert_eq!(probe.nvml_field_status, None);
        assert_eq!(probe.nvml_thermal_status, Some(3));
        assert!(probe.thermal_targets.is_empty());
    }

    #[test]
    fn field_requires_matching_id_valid_type_and_per_field_status() {
        let field = |id, status, value_type, bits| {
            FieldValue {
                id,
                status,
                value_type,
                bits,
                ..Default::default()
            }
            .temperature()
        };
        assert_eq!(field(82, 0, 1, 72), Some(72));
        assert_eq!(field(82, 0, 0, 63.75f64.to_bits()), Some(64));
        assert_eq!(field(82, 3, 1, 72), None);
        assert_eq!(field(83, 0, 1, 72), None);
        assert_eq!(field(82, 0, 7, 72), None);
        for value in [0, 127, 255, u64::MAX] {
            assert_eq!(field(82, 0, 1, value), None);
        }
        assert_eq!(field(82, 0, 0, f64::NAN.to_bits()), None);
    }
    #[test]
    fn global_vram_rejects_invalid_device_totals() {
        assert_eq!(used(Memory::default()), None);
        assert_eq!(
            used(Memory {
                total: 4,
                free: 1,
                used: 3
            }),
            Some(3)
        );
        assert_eq!(
            used(Memory {
                total: 4,
                free: 1,
                used: 5
            }),
            None
        );
    }
}
