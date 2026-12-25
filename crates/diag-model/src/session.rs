//! Platform-independent, replayable session data.
use crate::{DiagnosticTag, DriveEventBinding, RawEventRecord};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Ephemeral Alt+Tab surface. Only the target identity can reach a recording.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureWindowCandidate {
    pub z_order: usize,
    pub title: String,
    /// Empty when the process cannot be queried. Use PID alone in that case.
    pub process_name: String,
    pub pid: u32,
    pub host_pid: Option<u32>,
    pub hwnd_raw: usize,
    pub is_minimized: bool,
    pub is_uwp_core_window: bool,
    pub is_foreground: bool,
    pub is_topmost: bool,
    pub window_size: (u32, u32),
}

/// Straight-alpha RGBA8. Pixel messages deliberately have no serde impl
/// and are never members of a snapshot, config or report.
#[derive(Default, PartialEq, Eq)]
pub struct RgbaThumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct WindowThumbnailPayload {
    pub generation_id: u64,
    pub hwnd_raw: usize,
    pub thumbnail: Option<RgbaThumbnail>,
    pub icon: Option<RgbaThumbnail>,
    pub preview_unavailable_reason: Option<String>,
}

impl std::fmt::Debug for RgbaThumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RgbaThumbnail")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// One visible top-level application. For a hosted application the handle
/// belongs to the frame and the PID identifies the content process.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowTargetInfo {
    pub hwnd: u64,
    pub pid: u32,
    pub exe_name: String,
    pub window_title: String,
    pub width: u32,
    pub height: u32,
    pub is_fullscreen_like: bool,
    pub is_foreground: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionThresholds {
    pub vram_ratio: f64,
    pub copy_pct: f32,
    pub cpu_perf_drop_pct: f32,
    pub thermal_delta_c: i32,
    pub dpc_us: f64,
    pub dpc_pct: f32,
    pub page_reads_per_sec: f64,
    pub disk_read_ms: f64,
    pub single_core_pct: f32,
    pub cpu_total_below_pct: f32,
    pub background_cpu_pct: f32,
    pub background_gpu_pct: f32,
    pub frame_spike_factor: f64,
}

impl Default for SessionThresholds {
    fn default() -> Self {
        Self {
            vram_ratio: 0.95,
            copy_pct: 15.,
            cpu_perf_drop_pct: 25.,
            thermal_delta_c: 20,
            dpc_us: 1000.,
            dpc_pct: 5.,
            page_reads_per_sec: 50.,
            disk_read_ms: 50.,
            single_core_pct: 98.,
            cpu_total_below_pct: 85.,
            background_cpu_pct: 15.,
            background_gpu_pct: 15.,
            frame_spike_factor: 2.5,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionConfig {
    pub duration_secs: u32,
    pub interval_ms: u32,
    pub target_pid: Option<u32>,
    pub target_exe: Option<String>,
    /// Display label captured at selection time. Sampling never matches a title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_window_title: Option<String>,
    pub enable_etw_present: bool,
    pub enable_etw_dpc: bool,
    pub thresholds: SessionThresholds,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            duration_secs: 60,
            interval_ms: 200,
            target_pid: None,
            target_exe: None,
            target_window_title: None,
            enable_etw_present: true,
            enable_etw_dpc: true,
            thresholds: Default::default(),
        }
    }
}

impl SessionConfig {
    pub fn validate(&self) -> std::io::Result<()> {
        let t = &self.thresholds;
        let invalid = |name| std::io::Error::new(std::io::ErrorKind::InvalidInput, name);
        if self.duration_secs == 0 {
            return Err(invalid("duration_secs"));
        }
        if !(100..=500).contains(&self.interval_ms) {
            return Err(invalid("interval_ms"));
        }
        if self.target_pid == Some(0)
            || self
                .target_exe
                .as_ref()
                .is_some_and(|name| name.trim().is_empty() || self.target_pid.is_some())
        {
            return Err(invalid("target"));
        }
        if ![
            t.copy_pct,
            t.cpu_perf_drop_pct,
            t.dpc_pct,
            t.single_core_pct,
            t.cpu_total_below_pct,
            t.background_cpu_pct,
            t.background_gpu_pct,
        ]
        .into_iter()
        .all(|v| v.is_finite() && v > 0. && v <= 100.)
            || ![
                t.dpc_us,
                t.disk_read_ms,
                t.page_reads_per_sec,
                t.vram_ratio,
                t.frame_spike_factor,
            ]
            .into_iter()
            .all(|v| v.is_finite() && v > 0.)
            || t.thermal_delta_c <= 0
            || t.frame_spike_factor <= 1.
        {
            return Err(invalid("thresholds"));
        }
        Ok(())
    }
}

impl Default for BackgroundProcessPeak {
    fn default() -> Self {
        Self {
            pid: 0,
            name: String::new(),
            cpu_pct: 0.,
            gpu_pct: 0.,
            cpu_available: true,
            gpu_available: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackgroundProcessPeak {
    pub cpu_available: bool,
    pub gpu_available: bool,
    pub pid: u32,
    pub name: String,
    pub cpu_pct: f32,
    pub gpu_pct: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionSample {
    pub offset_ms: u64,
    pub timestamp_utc: DateTime<Utc>,
    pub target_pid: Option<u32>,
    pub target_missing: bool,
    /// Actual ETW stream selected in this interval, including automatic selection.
    pub frame_pid: Option<u32>,
    pub frame_time_p99_ms: Option<f64>,
    pub frame_time_max_ms: Option<f64>,
    pub fps_avg: Option<f64>,
    pub cpu_available: bool,
    pub cpu_total_pct: f32,
    pub cpu_max_single_core_pct: f32,
    pub cpu_max_core_index: u16,
    pub cpu_perf_pct: Option<f32>,
    pub paging_available: bool,
    pub hard_page_faults_per_sec: f64,
    pub gpu_vram_usage_bytes: Option<u64>,
    pub gpu_adapter_luid: Option<String>,
    pub gpu_adapter_capacity_bytes: Option<u64>,
    pub gpu_adapter_dedicated_bytes: Option<u64>,
    pub gpu_vram_budget_bytes: Option<u64>,
    pub gpu_3d_pct: Option<f32>,
    pub gpu_copy_pct: Option<f32>,
    pub gpu_core_temp_c: Option<i32>,
    pub gpu_hotspot_temp_c: Option<i32>,
    pub gpu_thermal_delta_c: Option<f64>,
    pub gpu_throttle_raw: Option<u64>,
    pub dpc_time_pct: Option<f32>,
    pub interrupt_time_pct: Option<f32>,
    pub max_dpc_us: Option<f64>,
    pub max_dpc_driver: Option<String>,
    pub max_disk_read_ms: Option<f64>,
    pub max_disk_index: Option<u32>,
    pub top_background_process: Option<BackgroundProcessPeak>,
}

impl Default for SessionSample {
    fn default() -> Self {
        Self {
            offset_ms: 0,
            timestamp_utc: DateTime::UNIX_EPOCH,
            target_pid: None,
            target_missing: false,
            frame_pid: None,
            frame_time_p99_ms: None,
            frame_time_max_ms: None,
            fps_avg: None,
            cpu_available: true,
            cpu_total_pct: 0.,
            cpu_max_single_core_pct: 0.,
            cpu_max_core_index: 0,
            cpu_perf_pct: None,
            paging_available: true,
            hard_page_faults_per_sec: 0.,
            gpu_vram_usage_bytes: None,
            gpu_adapter_luid: None,
            gpu_adapter_capacity_bytes: None,
            gpu_adapter_dedicated_bytes: None,
            gpu_vram_budget_bytes: None,
            gpu_3d_pct: None,
            gpu_copy_pct: None,
            gpu_core_temp_c: None,
            gpu_hotspot_temp_c: None,
            gpu_thermal_delta_c: None,
            gpu_throttle_raw: None,
            dpc_time_pct: None,
            interrupt_time_pct: None,
            max_dpc_us: None,
            max_dpc_driver: None,
            max_disk_read_ms: None,
            max_disk_index: None,
            top_background_process: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionSpikeEvent {
    pub offset_ms: u64,
    pub timestamp_utc: DateTime<Utc>,
    pub tags: Vec<DiagnosticTag>,
    pub trigger_metrics: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionSummary {
    pub fps_avg: Option<f64>,
    pub fps_1_percent_low: Option<f64>,
    pub max_frame_time_ms: Option<f64>,
    pub spike_count: u32,
    pub tag_counts: BTreeMap<DiagnosticTag, u32>,
    pub silent_tdr_events: Vec<RawEventRecord>,
    pub session_storage_events: Vec<RawEventRecord>,
    pub sample_count: usize,
    pub frame_count: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionReport {
    pub config: SessionConfig,
    pub started_at_utc: DateTime<Utc>,
    pub ended_at_utc: DateTime<Utc>,
    pub etw_present_active: bool,
    pub etw_dpc_active: bool,
    pub degraded_reasons: Vec<String>,
    pub cancelled: bool,
    pub summary: SessionSummary,
    pub spikes: Vec<SessionSpikeEvent>,
    pub samples: Vec<SessionSample>,
}

impl SessionReport {
    /// ETW can deliver a buffer several ticks late. Never carry a reading
    /// across a target loss, foreground change or a prolonged stall.
    pub fn recent_frame(&self) -> Option<&SessionSample> {
        let last = self.samples.last()?;
        let pid = last.target_pid?;
        self.samples
            .iter()
            .rev()
            .take_while(|s| {
                !s.target_missing
                    && s.target_pid == Some(pid)
                    && last.offset_ms.saturating_sub(s.offset_ms) <= 2000
            })
            .find(|s| {
                s.frame_pid == Some(pid) && s.fps_avg.is_some_and(|n| n.is_finite() && n > 0.)
            })
    }
}

#[test]
fn delayed_fps_expires_and_does_not_cross_target_switches() {
    let mut r = SessionReport::default();
    let tick = |offset_ms, target_pid| SessionSample {
        offset_ms,
        target_pid,
        ..Default::default()
    };
    r.samples.push(SessionSample {
        fps_avg: Some(75.),
        frame_pid: Some(5),
        ..tick(100, Some(5))
    });
    r.samples.push(tick(1100, Some(5)));
    assert_eq!(r.recent_frame().unwrap().offset_ms, 100);
    for transition in [None, Some(6)] {
        r.samples[1].target_pid = transition;
        r.samples.push(tick(1200, Some(5)));
        assert!(r.recent_frame().is_none());
        r.samples.pop();
    }
    r.samples[1] = tick(2101, Some(5));
    assert!(r.recent_frame().is_none());
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpuEventBinding {
    pub adapter_index: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub event_locations: Vec<crate::EventLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wer_paths: Vec<String>,
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub tdr_141_117_193: u32,
    pub display_4101: u32,
    pub driver_errors: u32,
    pub whea_17_matched: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CrossCorrelationSummary {
    pub drives: Vec<DriveEventBinding>,
    pub gpus: Vec<GpuEventBinding>,
}
pub type CrossBindingSummary = CrossCorrelationSummary;
