//! Pure aggregation of one synchronized set of sensor providers. The driver
//! session is external: constructing or resetting this collector never opens it.
mod cpu;
pub(crate) use cpu::DiagnosticCounters;
pub use cpu::{CoreSample, CpuMemorySample};
mod devices;
pub(crate) use devices::SnapshotCounters;
mod runtime;
pub(crate) use runtime::TreeMonitor;

mod adapters;
mod board;
mod rows;
#[cfg(test)]
mod tests;

use diag_model::{
    DriveStorageReport, GpuAdapterReport, KernelSensorSnapshot, PawnioStatus, SensorIssue,
    SensorSourceTier, UnifiedSensorTreeReport,
};
use std::{collections::BTreeMap, time::SystemTime};

#[derive(Default)]
pub struct SensorTreeCollector {
    ranges: BTreeMap<String, Range>,
    // Keep sensitive serials inside the collector, never in exported row IDs.
    hardware: BTreeMap<String, (String, String, u64)>,
}

struct Range {
    source: SensorSourceTier,
    min: f64,
    max: f64,
}

pub struct SensorInputs<'a> {
    pub cpu: &'a CpuMemorySample,
    pub board: &'a str,
    pub dimms: usize,
    pub memory_name: &'a str,
    pub gpus: &'a [GpuAdapterReport],
    pub disks: &'a [DriveStorageReport],
    pub status: PawnioStatus,
    pub kernel: Option<&'a KernelSensorSnapshot>,
}

impl SensorTreeCollector {
    pub fn collect(&mut self, input: SensorInputs<'_>) -> UnifiedSensorTreeReport {
        // Discard old readings if the session ended or a stale sample
        // outlived the session that produced it.
        let kernel = input
            .kernel
            .filter(|k| input.status.is_active() && k.status == input.status);
        if !input.status.is_active() {
            self.discard_pawnio();
        }
        let mut nodes = vec![
            board::motherboard(input.board, kernel),
            board::cpu(input.cpu, kernel),
            board::memory(input.memory_name, input.dimms, input.cpu, kernel),
        ];
        for gpu in input.gpus.iter().filter(|g| !g.is_software) {
            let key = format!("gpu.{}", gpu.adapter_index);
            self.bind(
                &key,
                (
                    gpu.instance_id.as_ref().unwrap_or(&gpu.luid).clone(),
                    gpu.name.clone(),
                    gpu.vram_dedicated_bytes,
                ),
            );
            nodes.push(adapters::gpu(gpu, key));
        }
        for disk in input.disks {
            let key = format!("disk.{}", disk.device_index);
            self.bind(
                &key,
                (disk.serial.clone(), disk.model.clone(), disk.capacity_bytes),
            );
            nodes.push(adapters::disk(disk, key));
        }
        let mut report = UnifiedSensorTreeReport {
            sampled_at_utc: SystemTime::now().into(),
            pawnio_status: input.status,
            nodes,
        };
        self.update(&mut report);
        report
    }

    fn bind(&mut self, key: &str, identity: (String, String, u64)) {
        if self
            .hardware
            .get(key)
            .is_some_and(|current| *current != identity)
        {
            let prefix = format!("{key}.");
            self.ranges.retain(|k, _| !k.starts_with(&prefix));
        }
        self.hardware.insert(key.into(), identity);
    }

    pub fn discard_pawnio(&mut self) {
        self.ranges
            .retain(|_, r| r.source != SensorSourceTier::PawnIo);
    }

    pub fn reset_sensor_min_max(&mut self) {
        self.ranges.clear();
    }

    /// Immediately reset visible extrema even when polling is paused. Missing
    /// values have no baseline until their next successful measurement.
    pub fn seed(&mut self, report: &mut UnifiedSensorTreeReport) {
        self.reset_sensor_min_max();
        self.update(report);
    }

    fn update(&mut self, report: &mut UnifiedSensorTreeReport) {
        for node in &mut report.nodes {
            for row in node.groups.iter_mut().flat_map(|group| &mut group.rows) {
                if row.source_tier == SensorSourceTier::PawnIo && !report.pawnio_status.is_active()
                {
                    row.value = None;
                    row.issue = Some(SensorIssue::from_pawnio(&report.pawnio_status));
                    row.is_alert = false;
                    self.ranges.remove(&row.id);
                }
                row.value = row.value.filter(|v| v.is_finite());
                if let Some(value) = row.value {
                    row.issue = None;
                    let range = self.ranges.entry(row.id.clone()).or_insert(Range {
                        source: row.source_tier,
                        min: value,
                        max: value,
                    });
                    range.min = range.min.min(value);
                    range.max = range.max.max(value);
                } else if row.issue.is_none() {
                    row.issue = Some(SensorIssue::NoTelemetry);
                }
                let range = self.ranges.get(&row.id);
                row.min = range.map(|r| r.min);
                row.max = range.map(|r| r.max);
            }
        }
    }
}
