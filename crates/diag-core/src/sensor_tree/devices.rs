//! The hardware handles belong to one polling thread. Full inventory jobs reuse
//! their own already-collected device reports rather than re-probing buses.
use super::{CpuMemorySample, SensorInputs, SensorTreeCollector, cpu::CpuMemorySampler};
use crate::kernel_sensors::Sensors;
use diag_model::{
    DriveStorageReport, GpuAdapterReport, KernelSensorSnapshot, PawnioStatus, PlatformReport,
    SystemSnapshot,
};
use std::{
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Board {
    model: String,
    memory: String,
    dimms: usize,
}

impl Board {
    fn from(platform: Option<&PlatformReport>) -> Self {
        let Some(p) = platform else {
            return Self::default();
        };
        let model = p
            .baseboard
            .as_ref()
            .map(|b| {
                if b.product.is_empty() {
                    b.manufacturer.clone()
                } else {
                    b.product.clone()
                }
            })
            .unwrap_or_default();
        let memory = &p.memory;
        let mut parts: Vec<_> = memory
            .dimms
            .iter()
            .filter(|d| d.populated)
            .filter_map(|d| d.part_number.as_deref().map(str::trim))
            .filter(|s| !s.is_empty())
            .collect();
        parts.sort_unstable();
        parts.dedup();
        let mut title = if parts.is_empty() {
            "Memory".into()
        } else {
            parts.join(" / ")
        };
        if memory.total_capacity_bytes > 0 {
            title.push_str(&format!(
                " · {:.1} GiB",
                memory.total_capacity_bytes as f64 / 1073741824.
            ));
        }
        Self {
            model,
            memory: title,
            dimms: memory.populated_slots,
        }
    }

    fn inputs<'a>(
        &'a self,
        cpu: &'a CpuMemorySample,
        gpus: &'a [GpuAdapterReport],
        disks: &'a [DriveStorageReport],
        status: PawnioStatus,
        kernel: Option<&'a KernelSensorSnapshot>,
    ) -> SensorInputs<'a> {
        SensorInputs {
            cpu,
            board: &self.model,
            dimms: self.dimms,
            memory_name: &self.memory,
            gpus,
            disks,
            status,
            kernel,
        }
    }
}

pub(super) struct Devices {
    board: Board,
    cpu: CpuMemorySampler,
    gpu: diag_gpu::SensorGpu,
    drives: diag_storage::SensorDrives,
    first: Option<Instant>,
}

impl Devices {
    pub(super) fn open(sensors: &Sensors) -> Self {
        let cpu = CpuMemorySampler::new();
        // RAPL needs a baseline. An inactive session never opens a driver.
        sensors.prime_monitor();
        let first = Some(Instant::now());
        let board = Board::from(diag_platform::sensor_identity().ok().as_ref());
        Self {
            cpu,
            first,
            board,
            gpu: diag_gpu::SensorGpu::new(),
            drives: Default::default(),
        }
    }

    pub(super) fn read(
        &mut self,
        sensors: &Sensors,
        mut consume: impl FnMut(SensorInputs<'_>, u64),
    ) {
        let gpus = self.gpu.sample();
        let disks = self.drives.sample();
        if let Some(begin) = self.first.take() {
            thread::sleep(Duration::from_millis(220).saturating_sub(begin.elapsed()));
        }
        let cpu = self.cpu.sample();
        let generation = sensors.identity().0;
        let kernel = sensors.monitor_sample();
        let (current, status) = sensors.identity();
        let sample = kernel.as_ref().filter(|_| generation == current);
        consume(
            self.board.inputs(&cpu, &gpus, &disks, status, sample),
            current,
        );
    }
}

pub(crate) struct SnapshotCounters(CpuMemorySampler);
impl SnapshotCounters {
    pub(crate) fn new() -> Self {
        Self(CpuMemorySampler::new())
    }
    pub(crate) fn attach(mut self, snap: &mut SystemSnapshot, status: PawnioStatus) {
        let cpu = self.0.sample();
        let board = Board::from(snap.platform.as_ref());
        let inputs = board.inputs(
            &cpu,
            snap.gpu.as_ref().map_or(&[], |g| g.adapters.as_slice()),
            snap.storage.as_deref().unwrap_or_default(),
            status,
            snap.kernel_sensors.as_ref(),
        );
        snap.sensor_tree = Some(SensorTreeCollector::default().collect(inputs));
    }
}
