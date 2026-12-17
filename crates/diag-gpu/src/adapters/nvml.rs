//! NVIDIA nvml.h, C ABI. Initialization is reference-counted, so a
//! successful Init must be paired with Shutdown even if lookup later fails.
mod sensors;
use super::{library, pci::Address};
use diag_model::{GpuTelemetry, GpuTelemetryProvider, HotspotProbe};
use libloading::Library;
use std::ffi::{CString, c_char, c_void};

type Device = *mut c_void;
type Control = unsafe extern "C" fn() -> i32;
type Lookup = unsafe extern "C" fn(*const c_char, *mut Device) -> i32;
type Query<T> = unsafe extern "C" fn(Device, *mut T) -> i32;
type Temperature = unsafe extern "C" fn(Device, i32, *mut u32) -> i32;
const GPU: i32 = 0;
const GPU_MAX: i32 = 1;

#[repr(C)]
struct FanSpeedV1 {
    version: u32,
    fan: u32,
    speed: u32,
}

#[repr(C)]
struct TemperatureV1 {
    version: u32,
    sensor: i32,
    temperature: i32,
}

pub(super) struct Reader {
    dll: Library,
    shutdown: Control,
    device: Device,
}
impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: dll stays loaded through Drop. One shutdown per successful init.
        let _ = unsafe { (self.shutdown)() };
    }
}

pub(super) fn read(address: Address) -> Option<GpuTelemetry> {
    Some(Reader::open(address)?.sensors())
}

impl Reader {
    pub(super) fn open(address: Address) -> Option<Self> {
        let dll = library::system("nvml.dll").or_else(library::nvml_legacy)?;
        let bus_id = CString::new(format!(
            "0000:{:02x}:{:02x}.{:x}",
            address.bus, address.device, address.function
        ))
        .ok()?;
        // SAFETY: both control functions are void-argument nvmlReturn_t calls.
        // Resolve shutdown before init. Neither symbol outlives dll.
        let shutdown = unsafe {
            let shutdown = dll.get::<Control>(b"nvmlShutdown\0").ok()?;
            let init = dll.get::<Control>(b"nvmlInit_v2\0").ok()?;
            if init() != 0 {
                return None;
            }
            *shutdown
        };
        let mut reader = Self {
            dll,
            shutdown,
            device: std::ptr::null_mut(),
        };
        // SAFETY: nvmlDevice_t is opaque. Lookup writes one handle through a
        // pointer-to-pointer and reads a NUL-terminated PCI bus ID.
        unsafe {
            let lookup = reader
                .dll
                .get::<Lookup>(b"nvmlDeviceGetHandleByPciBusId_v2\0")
                .ok()?;
            if lookup(bus_id.as_ptr(), &mut reader.device) != 0 || reader.device.is_null() {
                return None;
            }
        }
        Some(reader)
    }

    pub(super) fn sample(&self, inventory: bool) -> GpuTelemetry {
        // SAFETY: lookup returned this non-null handle in the current session.
        let mut telemetry = unsafe { counters(&self.dll, self.device, inventory) };
        let probe = telemetry.hotspot_probe.take();
        if telemetry != GpuTelemetry::default() {
            telemetry.provider = GpuTelemetryProvider::Nvml;
        }
        telemetry.hotspot_probe = probe;
        telemetry
    }
}

fn sample<T>(mut output: T, query: impl FnOnce(&mut T) -> Option<i32>) -> Option<T> {
    (query(&mut output)? == 0).then_some(output)
}

fn temperature_v1(
    sensor: i32,
    query: impl FnOnce(&mut TemperatureV1) -> Option<i32>,
) -> Option<i32> {
    let input = TemperatureV1 {
        version: size_of::<TemperatureV1>() as u32 | (1 << 24),
        sensor,
        temperature: 0,
    };
    sample(input, query).map(|value| value.temperature)
}

/// # Safety
/// The non-null device handle must belong to the live NVML session in dll.
unsafe fn counters(dll: &Library, device: Device, inventory: bool) -> GpuTelemetry {
    // SAFETY: nvml.h declares all seven queries below with the same
    // unsigned int output. Both power counters are in milliwatts.
    let (fan_percent, power_watts, power_limit_watts, nvml_pcie_link) = if !inventory {
        (None, None, None, None)
    } else {
        // SAFETY: see above, the device belongs to this DLL.
        unsafe {
            let get = |name: &[u8]| {
                sample(0u32, |out| {
                    Some(dll.get::<Query<u32>>(name).ok()?(device, out))
                })
            };
            let watts = |mw: u32| f64::from(mw) / 1000.0;
            let lane_value = |name: &[u8]| u8::try_from(get(name)?).ok().filter(|&v| v > 0);
            (
                get(b"nvmlDeviceGetFanSpeed\0"),
                get(b"nvmlDeviceGetPowerUsage\0").map(watts),
                get(b"nvmlDeviceGetEnforcedPowerLimit\0").map(watts),
                super::link([
                    lane_value(b"nvmlDeviceGetCurrPcieLinkGeneration\0"),
                    lane_value(b"nvmlDeviceGetCurrPcieLinkWidth\0"),
                    lane_value(b"nvmlDeviceGetMaxPcieLinkGeneration\0"),
                    lane_value(b"nvmlDeviceGetMaxPcieLinkWidth\0"),
                ]),
            )
        }
    };
    let mut probe = HotspotProbe::default();
    // SAFETY: the legacy call takes the GPU sensor enum and UINT*.
    // The versioned replacement accepts a C struct with a signed value.
    // New drivers may implement NVML_TEMPERATURE_GPU_MAX (die hotspot).
    let (core_temp_c, hotspot_temp_c) = unsafe {
        let versioned = dll
            .get::<Query<TemperatureV1>>(b"nvmlDeviceGetTemperatureV\0")
            .ok();
        let mut get = |sensor| {
            temperature_v1(sensor, |out| {
                let status = versioned.as_ref()?(device, out);
                if sensor == GPU_MAX {
                    probe.nvml_v_status = Some(status);
                }
                Some(status)
            })
        };
        let mut legacy = |sensor| {
            sample(0u32, |out| {
                let status = dll.get::<Temperature>(b"nvmlDeviceGetTemperature\0").ok()?(
                    device, sensor, out,
                );
                if sensor == GPU_MAX {
                    probe.nvml_legacy_status = Some(status);
                }
                Some(status)
            })
            .and_then(|temp| i32::try_from(temp).ok())
        };
        (
            legacy(GPU).or_else(|| get(GPU)),
            get(GPU_MAX).or_else(|| legacy(GPU_MAX)),
        )
    };
    probe.nvml_core_c = core_temp_c;
    let fan = FanSpeedV1 {
        version: size_of::<FanSpeedV1>() as u32 | (1 << 24),
        fan: 0,
        speed: 0,
    };
    // SAFETY: nvmlFanSpeedInfo_v1_t consists of three UINTs. Fan index 0
    // and the v1 size are inputs, with the speed field filled on success.
    let fan_rpm = if !inventory {
        None
    } else {
        // SAFETY: same versioned structure as above.
        unsafe {
            sample(fan, |out| {
                Some(dll
                    .get::<Query<FanSpeedV1>>(b"nvmlDeviceGetFanSpeedRPM\0")
                    .ok()?(device, out))
            })
            .map(|fan| fan.speed)
        }
    };
    // SAFETY: both names take a device and unsigned long long*.
    let throttle_reasons_raw = unsafe {
        let get = |name: &[u8]| {
            sample(0u64, |out| {
                Some(dll.get::<Query<u64>>(name).ok()?(device, out))
            })
        };
        get(b"nvmlDeviceGetCurrentClocksThrottleReasons\0")
            .or_else(|| get(b"nvmlDeviceGetCurrentClocksEventReasons\0"))
    };
    GpuTelemetry {
        nvml_pcie_link,
        core_temp_c,
        hotspot_temp_c,
        hotspot_source: hotspot_temp_c.map(|_| "Nvml".to_owned()),
        hotspot_probe: Some(probe),
        fan_rpm,
        fan_percent,
        power_watts,
        power_limit_watts,
        throttle_reasons_raw,
        ..Default::default()
    }
}

pub(super) fn clock_reasons(raw: u64) -> (Vec<String>, bool) {
    let flags = crate::CLOCK_REASONS
        .iter()
        .filter(|&&(bit, _, _)| raw & bit != 0)
        .map(|&(_, name, _)| name.to_owned())
        .collect();
    (flags, crate::throttle_active(raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_failed_symbols_are_not_zero_readings() {
        assert_eq!(sample(0, |_| None), None);
        assert_eq!(sample(0, |_| Some(3)), None);
        assert_eq!(sample(0, |_| Some(0)), Some(0));
        assert_eq!(size_of::<FanSpeedV1>(), 12);
        assert_eq!(size_of::<TemperatureV1>(), 12);
    }

    #[test]
    fn hotspot_uses_the_max_die_sensor_only_when_supported() {
        assert_eq!(temperature_v1(GPU_MAX, |_| Some(3)), None);
        assert_eq!(
            temperature_v1(GPU_MAX, |out| {
                assert_eq!(out.version, 0x0100000c);
                assert_eq!(out.sensor, 1);
                out.temperature = 93;
                Some(0)
            }),
            Some(93)
        );
    }

    #[test]
    fn idle_does_not_mask_simultaneous_throttle_events() {
        let (flags, active) = clock_reasons(3);
        assert_eq!(flags, ["GpuIdle", "ApplicationsClocksSetting"]);
        assert!(!active);
        for bit in [4, 8, 32, 64, 128] {
            assert!(clock_reasons(bit | 1).1);
        }
        assert!(!clock_reasons(1 << 63).1);
    }
}
