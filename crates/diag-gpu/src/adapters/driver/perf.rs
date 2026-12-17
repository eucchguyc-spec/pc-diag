//! Optional WDDM fallbacks documented in d3dkmthk.h. Adapter Power is
//! per-mille of TDP, not watts, and is deliberately excluded.
use super::{Handle, LUID};
use diag_model::GpuTelemetry;
use windows::Wdk::Graphics::Direct3D::*;

pub(in crate::adapters) struct Performance {
    handle: Handle,
    node_zero_is_3d: bool,
}

fn mhz(hz: u64) -> Option<u32> {
    let n = u32::try_from(hz / 1_000_000).ok()?;
    (1..=100_000).contains(&n).then_some(n)
}

fn fill_node(t: &mut GpuTelemetry, p: D3DKMT_NODE_PERFDATA) {
    if t.graphics_clock_mhz.is_none() {
        t.graphics_clock_mhz = mhz(p.Frequency);
    }
    if t.core_voltage_v.is_none() && (400..=1700).contains(&p.Voltage) {
        t.core_voltage_v = Some(f64::from(p.Voltage) / 1000.);
    }
}

impl Performance {
    pub(in crate::adapters) fn open(luid: &str) -> Option<Self> {
        let id = u64::from_str_radix(luid.strip_prefix("0x")?, 16).ok()?;
        let mut open = D3DKMT_OPENADAPTERFROMLUID {
            AdapterLuid: LUID {
                LowPart: id as u32,
                HighPart: (id >> 32) as i32,
            },
            hAdapter: 0,
        };
        // SAFETY: LUID comes from DXGI. A successful query is transferred
        // immediately to a single RAII owner.
        unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.ok().ok()?;
        let handle = Handle(open.hAdapter);
        // SAFETY: the zero-initialized selector specifies node 0 on physical
        // adapter 0. Only a confirmed 3D engine can provide graphics values.
        let metadata = unsafe { handle.read::<D3DKMT_NODEMETADATA>(KMTQAITYPE_NODEMETADATA) };
        let node_zero_is_3d = metadata.is_some_and(|m| {
            let ty = m.NodeData.EngineType;
            ty == DXGK_ENGINE_TYPE_3D
        });
        Some(Self {
            handle,
            node_zero_is_3d,
        })
    }

    pub(in crate::adapters) fn fill(&self, t: &mut GpuTelemetry) {
        if self.node_zero_is_3d && (t.core_voltage_v.is_none() || t.graphics_clock_mhz.is_none()) {
            // SAFETY: both selector fields in the initialized SDK structure
            // are zero, matching the node and physical adapter verified above.
            if let Some(node) = unsafe {
                self.handle
                    .read::<D3DKMT_NODE_PERFDATA>(KMTQAITYPE_NODEPERFDATA)
            } {
                fill_node(t, node);
            }
        }
        if t.core_temp_c.is_some() && t.memory_clock_mhz.is_some() && t.fan_rpm.is_some() {
            return;
        }
        // SAFETY: zero selects physical adapter 0. No nested pointers.
        let data = unsafe {
            self.handle
                .read::<D3DKMT_ADAPTER_PERFDATA>(KMTQAITYPE_ADAPTERPERFDATA)
        };
        if let Some(data) = data {
            if t.memory_clock_mhz.is_none() {
                t.memory_clock_mhz = mhz(data.MemoryFrequency);
            }
            if t.core_temp_c.is_none() && (10..=1350).contains(&data.Temperature) {
                let temp = (data.Temperature + 5) / 10;
                if temp != 127 {
                    t.core_temp_c = Some(temp as i32);
                }
            }
            if t.fan_rpm.is_none() && t.fan_rpms.len() <= 1 && (100..=15_000).contains(&data.FanRPM)
            {
                t.fan_rpm = Some(data.FanRPM);
                if let Some(slot) = t.fan_rpms.first_mut() {
                    *slot = t.fan_rpm;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_hertz_and_millivolts_are_not_percent_of_tdp() {
        let mut t = GpuTelemetry::default();
        let mut p = D3DKMT_NODE_PERFDATA {
            Frequency: 2_873_000_000,
            Voltage: 965,
            ..Default::default()
        };
        fill_node(&mut t, p);
        assert_eq!(
            (t.graphics_clock_mhz, t.core_voltage_v),
            (Some(2873), Some(0.965))
        );
        p.Voltage = 900;
        fill_node(&mut t, p);
        assert_eq!(t.core_voltage_v, Some(0.965));
        t = GpuTelemetry::default();
        p.Voltage = u32::MAX;
        p.Frequency = u64::MAX;
        fill_node(&mut t, p);
        assert!(
            t.core_voltage_v.is_none() && t.graphics_clock_mhz.is_none() && t.power_watts.is_none()
        );
    }
}
