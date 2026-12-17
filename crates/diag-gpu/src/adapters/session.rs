//! Keep the DXGI adapter and vendor sessions on the sampling thread.
use super::{NVIDIA, enumerate, memory_info, nvml};
use crate::nvapi;
use diag_model::{GpuAdapterReport, SessionSample};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};

pub struct SessionGpu {
    adapter: IDXGIAdapter1,
    gpu: GpuAdapterReport,
    nvml: Option<nvml::Reader>,
    api: Option<nvapi::Session>,
}

impl SessionGpu {
    pub fn open(reasons: &mut Vec<String>) -> Option<Self> {
        let mut devices = enumerate(reasons).into_iter();
        let first = devices.next()?;
        let primary = if first.report.is_discrete {
            first
        } else {
            devices.find(|d| d.report.is_discrete).unwrap_or(first)
        };
        let gpu = primary.report;
        // SAFETY: returned COM interfaces are owned, and we re-check the LUID
        // before pairing a vendor handle with a possibly changed DXGI index.
        let (adapter, desc) = unsafe {
            let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
            let adapter = factory.EnumAdapters1(gpu.adapter_index).ok()?;
            let desc = adapter.GetDesc1().ok()?;
            (adapter, desc)
        };
        if crate::luid(desc.AdapterLuid) != gpu.luid {
            return None;
        }
        let mut nvml = None;
        let mut api = None;
        if gpu.vendor_id == NVIDIA {
            nvml = primary.address.and_then(nvml::Reader::open);
            if nvml.is_some() {
                api = nvapi::Session::open();
            } else {
                reasons.push("NVML:Unavailable".into());
            }
        }
        Some(Self {
            adapter,
            gpu,
            nvml,
            api,
        })
    }

    pub fn sample(&mut self, s: &mut SessionSample) {
        s.gpu_adapter_luid = Some(self.gpu.luid.clone());
        if self.gpu.is_discrete && self.gpu.vram_dedicated_bytes > 0 {
            s.gpu_adapter_capacity_bytes = Some(self.gpu.vram_dedicated_bytes);
        }
        // DXGI reports the querying process. Keep global PDH usage separate.
        if let Some(mem) = memory_info(&self.adapter) {
            s.gpu_vram_usage_bytes = Some(mem.CurrentUsage);
            s.gpu_vram_budget_bytes = Some(mem.Budget);
        }
        if let Some(nvml) = &self.nvml {
            self.gpu.telemetry = Some(nvml.sample(false));
            if let Some(api) = &self.api {
                api.temperatures(&mut self.gpu);
            }
            if let Some(t) = &self.gpu.telemetry {
                s.gpu_core_temp_c = t.core_temp_c;
                s.gpu_hotspot_temp_c = t.hotspot_temp_c;
                s.gpu_throttle_raw = t.throttle_reasons_raw;
                if let Some((core, hot)) = t.hotspot_probe.as_ref().and_then(|p| p.paired_celsius())
                {
                    s.gpu_core_temp_c = Some(core.round() as i32);
                    s.gpu_hotspot_temp_c = Some(hot.round() as i32);
                    s.gpu_thermal_delta_c = Some(hot - core);
                }
            }
        }
    }
}
