//! Local synthetic inference. Matrix coordinates are selection slots, not DXGI indices.
use crate::{GpuTelemetry, PcieLinkInfo, Severity, TestCompletionVerdict};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiGpuMode {
    #[default]
    SingleOrIndependent,
    MultiGpuPipeline,
    MultiGpuSyncBurst,
    PcieMatrixOnly,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiGpuTripAction {
    #[default]
    AbortOnTrip,
    CooldownPause,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiGpuConfig {
    pub mode: AiGpuMode,
    pub vram_pct: u32,
    pub fp16_ratio_pct: u32,
    /// Zero runs until explicitly stopped.
    pub duration_secs: u64,
    pub size_mb: u32,
    pub abort_on_sdc: bool,
    pub core_enabled: bool,
    pub vram_enabled: bool,
    pub per_gpu_enabled: bool,
    pub total_enabled: bool,
    pub max_core_temp_c: f64,
    pub max_vram_or_hotspot_temp_c: f64,
    pub max_per_gpu_watts: f64,
    pub max_total_gpu_watts: f64,
    pub trip_hold_secs: f64,
    pub hysteresis_c: f64,
    pub on_trip: AiGpuTripAction,
}
impl AiGpuConfig {
    pub fn validate(&self) -> std::io::Result<()> {
        for (name, value, lo, hi) in [
            ("max_core_temp_c", self.max_core_temp_c, 60., 100.),
            (
                "max_vram_or_hotspot_temp_c",
                self.max_vram_or_hotspot_temp_c,
                70.,
                115.,
            ),
            ("max_per_gpu_watts", self.max_per_gpu_watts, 50., 800.),
            ("max_total_gpu_watts", self.max_total_gpu_watts, 100., 2500.),
            ("trip_hold_secs", self.trip_hold_secs, 0., 60.),
            ("hysteresis_c", self.hysteresis_c, 1., 30.),
            ("vram_pct", f64::from(self.vram_pct), 1., 100.),
            ("size_mb", f64::from(self.size_mb), 1., 256.),
            ("duration_secs", self.duration_secs as f64, 0., 86400.),
        ] {
            if !(lo..=hi).contains(&value) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("ai_gpu_test.{name}"),
                ));
            }
        }
        Ok(())
    }
}
impl Default for AiGpuConfig {
    fn default() -> Self {
        Self {
            mode: Default::default(),
            vram_pct: 85,
            fp16_ratio_pct: 20,
            duration_secs: 180,
            size_mb: 256,
            abort_on_sdc: true,
            core_enabled: true,
            vram_enabled: true,
            per_gpu_enabled: false,
            total_enabled: false,
            max_core_temp_c: 88.,
            max_vram_or_hotspot_temp_c: 102.,
            max_per_gpu_watts: 350.,
            max_total_gpu_watts: 650.,
            trip_hold_secs: 2.,
            hysteresis_c: 8.,
            on_trip: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiGpuDevice {
    pub gpu_index: u32,
    pub luid: String,
    pub bdf: Option<String>,
    pub name: String,
    pub discrete: bool,
    pub vram_mib: u64,
    pub fp16: bool,
    pub precision: String,
    pub initial: AiGpuReading,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiGpuReading {
    pub gpu_index: u32,
    pub link: PcieLinkInfo,
    pub telemetry: GpuTelemetry,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiGpuEvent {
    pub timestamp: DateTime<Utc>,
    pub gpu_index: Option<u32>,
    pub severity: Severity,
    pub message: String,
    pub reading: Option<AiGpuReading>,
    pub event_id: Option<u32>,
    pub record_id: Option<u64>,
    pub round: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard: Option<AiGpuGuardEvidence>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiGpuGuardEvidence {
    pub metric: String,
    pub measured: Option<f64>,
    pub limit: f64,
    pub unit: String,
    pub action: String,
    pub reason: String,
    /// All constituents of a total-power trip. Single-card trips use event.reading.
    pub contributors: Vec<AiGpuReading>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiGpuRow {
    pub device: AiGpuDevice,
    pub reading: AiGpuReading,
    pub allocated_mib: u64,
    pub rounds: u64,
    pub active_round: Option<u64>,
    pub fp16_rounds: u64,
    pub checks: u64,
    pub sdc_error_count: u64,
    pub tflops: f64,
    pub tokens_per_sec: f64,
    pub status: String,
    pub paused: bool,
    pub peak_temp_c: Option<i32>,
    pub peak_watts: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiPcieRow {
    pub gpu_index: u32,
    pub size_mib: u32,
    pub link: PcieLinkInfo,
    pub h2d: Option<f64>,
    pub d2h: Option<f64>,
    pub peers: Vec<Option<f64>>,
    pub severity: Severity,
    pub reasons: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiPcieMatrix {
    pub rows: Vec<AiPcieRow>,
}
impl AiPcieMatrix {
    pub fn cell(&self, row: usize, col: usize) -> String {
        fn rate(x: Option<f64>) -> String {
            x.map_or_else(|| "—".to_owned(), |v| format!("{v:.2}"))
        }
        let Some(src) = self.rows.get(row) else {
            return rate(None);
        };
        if row == col {
            format!("{} / {}", rate(src.h2d), rate(src.d2h))
        } else {
            rate(src.peers.get(col).copied().flatten())
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiGpuReport {
    pub started_at: DateTime<Utc>,
    pub config: AiGpuConfig,
    pub elapsed_secs: f64,
    pub compute_secs: f64,
    pub verdict: Option<TestCompletionVerdict>,
    pub status: String,
    pub gpus: Vec<AiGpuRow>,
    pub matrix: AiPcieMatrix,
    pub events: Vec<AiGpuEvent>,
    pub error_count: u64,
    pub warning_count: u64,
    pub total_watts: Option<f64>,
    pub whea17_delta: Option<u64>,
    pub peak_total_watts: Option<f64>,
    pub max_sync_skew_ms: Option<f64>,
    pub relay_ms: Option<f64>,
    pub relay_gbps: Option<f64>,
}
