//! One DXGI inventory and lifetime-bound, read-only vendor handles per
//! monitoring worker. Display topology and EDID are not queried here.
mod pdh;
use super::{AMD, INTEL, NVIDIA, adl, classify, driver, enumerate_on, nvml, pci::Endpoint};
use crate::nvapi;
use diag_model::GpuAdapterReport;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

struct Device {
    base: GpuAdapterReport,
    endpoint: Option<Endpoint>,
    nvml: Option<nvml::Reader>,
    adl: Option<adl::Reader>,
    perf: Option<driver::Performance>,
}

pub struct SensorGpu {
    compute: bool,
    factory: Option<IDXGIFactory1>,
    devices: Vec<Device>,
    nvapi: Option<nvapi::Session>,
    fallback: Option<pdh::Counters>,
    tried_pdh: bool,
}

impl Default for SensorGpu {
    fn default() -> Self {
        Self::new()
    }
}

impl SensorGpu {
    pub fn new() -> Self {
        Self::open(false)
    }

    /// Only pair a vendor handle with a uniquely identified physical GPU.
    /// If identity is ambiguous, retain direct LUID counters but no PCI data.
    pub fn for_compute() -> Self {
        Self::open(true)
    }

    pub fn bdf(&self, luid: &str) -> Option<String> {
        let mut matches = self.devices.iter().filter(|d| d.base.luid == luid);
        let endpoint = matches.next()?.endpoint?;
        matches.next().is_none().then(|| endpoint.bdf())
    }

    fn open(compute: bool) -> Self {
        // SAFETY: windows-rs owns the resulting DXGI interface.
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok();
        let mut devices = Vec::new();
        if let Some(factory) = factory.as_ref() {
            for adapter in enumerate_on(factory, &mut Vec::new()) {
                let mut base = adapter.report;
                if compute && (adapter.indirect || !matches!(base.vendor_id, NVIDIA | AMD | INTEL))
                {
                    continue;
                }
                // Only updated device-wide readings belong to this view.
                base.vram_current_usage_bytes = None;
                base.vram_budget_bytes = None;
                let mut nvml = None;
                let mut adl = None;
                let address = if compute {
                    adapter.endpoint.map(|e| e.address)
                } else {
                    adapter.address
                };
                match (base.vendor_id, address) {
                    (NVIDIA, Some(address)) => nvml = nvml::Reader::open(address),
                    (AMD, Some(address)) => adl = adl::Reader::open(address),
                    _ => {}
                }
                let perf = driver::Performance::open(&base.luid);
                devices.push(Device {
                    base,
                    endpoint: adapter.endpoint,
                    nvml,
                    adl,
                    perf,
                });
            }
        }
        let nvapi = devices
            .iter()
            .any(|d| d.nvml.is_some())
            .then(nvapi::Session::open)
            .flatten();
        Self {
            compute,
            factory,
            devices,
            nvapi,
            fallback: None,
            tried_pdh: false,
        }
    }

    pub fn sample(&mut self) -> Vec<GpuAdapterReport> {
        if self.factory.as_ref().is_none_or(|factory| {
            // SAFETY: the interface belongs to this thread and outlives the call.
            !unsafe { factory.IsCurrent() }.as_bool()
        }) {
            *self = Self::open(self.compute);
        }
        let mut reports = Vec::with_capacity(self.devices.len());
        let mut need_pdh = false;
        for device in &self.devices {
            let mut report = device.base.clone();
            if self.compute {
                report.pcie_link = device.endpoint.and_then(Endpoint::link);
            }
            report.telemetry = Some(
                device
                    .nvml
                    .as_ref()
                    .map(nvml::Reader::sensors)
                    .or_else(|| device.adl.as_ref()?.sample())
                    .unwrap_or_default(),
            );
            if device.nvml.is_some()
                && let Some(api) = &self.nvapi
            {
                api.temperatures(&mut report);
            }
            if let Some(t) = &mut report.telemetry {
                if let Some(perf) = &device.perf {
                    perf.fill(t);
                }
                need_pdh |= t.gpu_load_pct.is_none() || t.vram_used_bytes.is_none();
            }
            classify(&mut report);
            reports.push(report);
        }
        if need_pdh && !self.tried_pdh {
            self.fallback = pdh::Counters::open();
            self.tried_pdh = true;
        }
        if need_pdh && let Some(pdh) = self.fallback.as_mut() {
            pdh.fill(&mut reports);
        }
        reports
    }
}
