//! AMD Display Library (adl.h, adapter.h, overdrive8.h). Read a single
//! PMLog snapshot. No persistent monitoring or Overdrive setters.
use super::{library, pci::Address};
use diag_model::{GpuTelemetry, GpuTelemetryProvider};
use libloading::Library;
use std::ffi::c_void;

type Handle = *mut c_void;
type Allocate = extern "system" fn(i32) -> *mut c_void;
type Create = unsafe extern "C" fn(Allocate, i32, *mut Handle) -> i32;
type Destroy = unsafe extern "C" fn(Handle) -> i32;
type Count = unsafe extern "C" fn(Handle, *mut i32) -> i32;
type Enumerate = unsafe extern "C" fn(Handle, *mut AdapterInfo, i32) -> i32;
type ReadLog = unsafe extern "C" fn(Handle, i32, *mut PMLog) -> i32;

// ADL_MAIN_MALLOC_CALLBACK uses __stdcall. The selected APIs all take
// caller-owned output buffers. Supply the SDK's standard CRT callback.
extern "system" fn allocate(bytes: i32) -> *mut c_void {
    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
    }
    if bytes <= 0 {
        return std::ptr::null_mut();
    }
    // SAFETY: malloc takes a byte count and returns null on allocation failure.
    unsafe { malloc(bytes as usize) }
}

// Windows layout from adl_structures.h. ADL_MAX_PATH is 256 bytes.
#[repr(C)]
#[derive(Clone)]
struct AdapterInfo {
    size: i32,
    index: i32,
    udid: [u8; 256],
    bus: i32,
    device: i32,
    function: i32,
    vendor: i32,
    name: [u8; 256],
    display: [u8; 256],
    present: i32,
    exists: i32,
    driver: [u8; 256],
    driver_ext: [u8; 256],
    pnp: [u8; 256],
    display_index: i32,
}

impl AdapterInfo {
    fn blank() -> Self {
        // SAFETY: all fields are integers or integer arrays, zero is valid.
        let mut result: Self = unsafe { std::mem::zeroed() };
        result.size = size_of::<Self>() as i32;
        result.index = -1;
        result
    }

    fn matches(&self, id: Address) -> bool {
        self.index >= 0
            && (self.present == 1 || self.exists == 1)
            && self.bus == i32::from(id.bus)
            && self.device == i32::from(id.device)
            && self.function == i32::from(id.function)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sensor {
    supported: i32,
    value: i32,
}

#[repr(C)]
struct PMLog {
    size: i32,
    sensors: [Sensor; 256],
}

impl PMLog {
    fn blank() -> Self {
        Self {
            size: size_of::<Self>() as i32,
            sensors: [Sensor::default(); 256],
        }
    }

    fn telemetry(&self) -> Option<GpuTelemetry> {
        // ADL_PMLOG_* indices from adl_defines.h. A nonzero value alone
        // is insufficient, especially for missing temperature sensors.
        let read = |i: usize| {
            let sensor = self.sensors.get(i)?;
            (sensor.supported == 1 && !matches!(sensor.value, i32::MIN | i32::MAX))
                .then_some(sensor.value)
        };
        let t = GpuTelemetry {
            graphics_clock_mhz: read(1)
                .filter(|n| (1..=100_000).contains(n))
                .map(|n| n as u32),
            memory_clock_mhz: read(2)
                .filter(|n| (1..=100_000).contains(n))
                .map(|n| n as u32),
            memory_junction_temp_c: read(9).filter(|n| (1..=135).contains(n) && *n != 127),
            gpu_load_pct: read(19).filter(|n| (0..=100).contains(n)).map(|n| n as u32),
            memory_controller_pct: read(20).filter(|n| (0..=100).contains(n)).map(|n| n as u32),
            core_voltage_v: read(21)
                .filter(|n| (400..=1700).contains(n))
                .map(|n| f64::from(n) / 1000.),
            core_temp_c: read(8),     // TEMPERATURE_EDGE, degrees C
            hotspot_temp_c: read(27), // TEMPERATURE_HOTSPOT, degrees C
            fan_rpm: read(14).and_then(|x| x.try_into().ok()),
            fan_percent: read(15).and_then(|x| x.try_into().ok()),
            power_watts: read(23).filter(|&x| x >= 0).map(f64::from), // ASIC_POWER
            ..Default::default()
        };
        (t != GpuTelemetry::default()).then_some(GpuTelemetry {
            provider: GpuTelemetryProvider::Adl,
            ..t
        })
    }
}

pub(super) struct Reader {
    handle: Handle,
    destroy: Destroy,
    query: ReadLog,
    indices: Vec<i32>,
    _dll: Library,
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: exclusive owner of one successful ADL2 create. The library
        // stays loaded through Drop and owns both stored function pointers.
        let _ = unsafe { (self.destroy)(self.handle) };
    }
}

pub(super) fn read(id: Address) -> Option<GpuTelemetry> {
    Reader::open(id)?.sample()
}

impl Reader {
    pub(super) fn open(id: Address) -> Option<Self> {
        let dll = library::system(if cfg!(target_pointer_width = "64") {
            "atiadlxx.dll"
        } else {
            "atiadlxy.dll"
        })?;
        // SAFETY: signatures match the ADL2 exports in the headers above. Bind
        // all required operations before creation, including the destructor.
        let (create, destroy, count, enumerate, query) = unsafe {
            (
                *dll.get::<Create>(b"ADL2_Main_Control_Create\0").ok()?,
                *dll.get::<Destroy>(b"ADL2_Main_Control_Destroy\0").ok()?,
                *dll.get::<Count>(b"ADL2_Adapter_NumberOfAdapters_Get\0")
                    .ok()?,
                *dll.get::<Enumerate>(b"ADL2_Adapter_AdapterInfo_Get\0")
                    .ok()?,
                *dll.get::<ReadLog>(b"ADL2_New_QueryPMLogData_Get\0").ok()?,
            )
        };
        let mut handle = std::ptr::null_mut();
        // SAFETY: the allocation callback has static lifetime, handle is a
        // pointer-sized writable slot. Include adapters without a display.
        if unsafe { create(allocate, 0, &mut handle) } != 0 || handle.is_null() {
            return None;
        }
        let mut context = Self {
            handle,
            destroy,
            query,
            indices: Vec::new(),
            _dll: dll,
        };
        let mut n = 0;
        // SAFETY: ADL writes one signed count, bounded below before allocation.
        if unsafe { count(context.handle, &mut n) } != 0 || !(1..=4096).contains(&n) {
            return None;
        }
        let mut info = vec![AdapterInfo::blank(); n as usize];
        let bytes = i32::try_from(size_of_val(info.as_slice())).ok()?;
        // SAFETY: info holds n initialized Windows AdapterInfo values. The
        // input size specifies the entire writable buffer in bytes.
        if unsafe { enumerate(context.handle, info.as_mut_ptr(), bytes) } != 0 {
            return None;
        }
        // A physical GPU can have several logical ADL indices.
        context.indices = info
            .iter()
            .filter(|a| a.matches(id))
            .map(|a| a.index)
            .collect();
        (!context.indices.is_empty()).then_some(context)
    }

    pub(super) fn sample(&self) -> Option<GpuTelemetry> {
        self.indices.iter().find_map(|&index| {
            let mut log = PMLog::blank();
            // SAFETY: the index came from this context. ADLPMLogDataOutput is
            // initialized with its size and space for ADL_PMLOG_MAX_SENSORS.
            if unsafe { (self.query)(self.handle, index, &mut log) } != 0 {
                return None;
            }
            log.telemetry()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_load_memory_and_millivolts_require_supported_channels() {
        let mut data = PMLog::blank();
        for (index, value) in [
            (1, 2700),
            (2, 7400),
            (9, 80),
            (19, 70),
            (20, 52),
            (21, 1088),
        ] {
            data.sensors[index] = Sensor {
                supported: 1,
                value,
            };
        }
        let t = data.telemetry().unwrap();
        assert_eq!(
            (t.graphics_clock_mhz, t.memory_clock_mhz),
            (Some(2700), Some(7400))
        );
        assert_eq!(
            (t.gpu_load_pct, t.memory_controller_pct),
            (Some(70), Some(52))
        );
        assert_eq!(t.memory_junction_temp_c, Some(80));
        assert_eq!(t.core_voltage_v, Some(1.088));
        data.sensors[9].value = 127;
        data.sensors[21].value = 65535;
        assert!(data.telemetry().unwrap().memory_junction_temp_c.is_none());
        assert!(data.telemetry().unwrap().core_voltage_v.is_none());
    }

    #[test]
    fn adl_layout_and_physical_index() {
        assert_eq!(size_of::<AdapterInfo>(), 1572);
        assert_eq!(std::mem::offset_of!(AdapterInfo, bus), 264);
        assert_eq!(size_of::<PMLog>(), 2052);
        let mut adapter = AdapterInfo::blank();
        adapter.index = 4;
        adapter.exists = 1;
        adapter.bus = 3;
        assert!(adapter.matches(Address::new(3, 0, 0).unwrap()));
        assert!(!adapter.matches(Address::new(3, 0, 1).unwrap()));
    }

    #[test]
    fn partial_sensors_do_not_invent_a_hotspot_or_fan_speed() {
        let mut log = PMLog::blank();
        log.sensors[27].value = 99;
        assert_eq!(log.telemetry(), None);
        log.sensors[8] = Sensor {
            supported: 1,
            value: 79,
        };
        log.sensors[14] = Sensor {
            supported: 1,
            value: -1,
        };
        log.sensors[15] = Sensor {
            supported: 1,
            value: 0,
        };
        let data = log.telemetry().unwrap();
        assert_eq!(data.provider, GpuTelemetryProvider::Adl);
        assert_eq!(data.core_temp_c, Some(79));
        assert_eq!(data.hotspot_temp_c, None);
        assert_eq!(data.fan_rpm, None);
        assert_eq!(data.fan_percent, Some(0));
    }
}
