//! Portable IPv4 latency observations. A timeout has no RTT, including in exports.
use crate::LanMibCounters;
use serde::{Deserialize, Serialize};
use std::{io, net::Ipv4Addr};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PingTestConfig {
    pub interval_ms: u32,
    pub spike_delta_ms: f64,
    pub public_target: String,
    pub custom_game_target: Option<String>,
    pub max_ring_samples: usize,
    pub gateway_override: Option<String>,
}
impl Default for PingTestConfig {
    fn default() -> Self {
        Self {
            interval_ms: 200,
            spike_delta_ms: 40.,
            public_target: "1.1.1.1".into(),
            custom_game_target: None,
            max_ring_samples: 18000,
            gateway_override: None,
        }
    }
}
fn address(text: &str, domain: bool) -> bool {
    if let Ok(ip) = text.parse::<Ipv4Addr>() {
        return !(ip.is_multicast() || ip.is_broadcast() || ip.is_unspecified());
    }
    let name = text.strip_suffix('.').unwrap_or(text);
    domain
        && !name.is_empty()
        && name.len() <= 253
        && !name.bytes().all(|b| b == b'.' || b.is_ascii_digit())
        && name.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
impl PingTestConfig {
    pub fn timeout_ms(&self) -> u32 {
        self.interval_ms.saturating_mul(4).clamp(800, 1500)
    }
    pub fn validate(&self) -> io::Result<()> {
        for (valid, field) in [
            (
                matches!(self.interval_ms, 100 | 200 | 500 | 1000),
                "interval_ms",
            ),
            (
                self.spike_delta_ms.is_finite()
                    && self.spike_delta_ms > 0.
                    && self.spike_delta_ms <= 60000.,
                "spike_delta_ms",
            ),
            (
                (1..=36000).contains(&self.max_ring_samples),
                "max_ring_samples",
            ),
            (address(&self.public_target, true), "public_target"),
            (
                self.custom_game_target
                    .as_deref()
                    .is_none_or(|v| address(v, true)),
                "custom_game_target",
            ),
            (
                self.gateway_override
                    .as_deref()
                    .is_none_or(|v| address(v, false)),
                "gateway_override",
            ),
        ] {
            if !valid {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("ping_test.{field}"),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PingTestMode {
    #[default]
    Quick1Min,
    Standard3Min,
    BackgroundMonitor,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActiveNetworkMedium {
    WiredLan {
        name: String,
        link_speed_mbps: Option<u64>,
    },
    Wifi {
        name: String,
        ssid: Option<String>,
        rssi_dbm: Option<i32>,
        link_speed_mbps: Option<u64>,
    },
    #[default]
    Unknown,
}
impl ActiveNetworkMedium {
    pub fn speed(&self) -> Option<u64> {
        match self {
            Self::WiredLan {
                link_speed_mbps, ..
            }
            | Self::Wifi {
                link_speed_mbps, ..
            } => *link_speed_mbps,
            Self::Unknown => None,
        }
    }
    pub fn label(&self) -> String {
        let rate = self
            .speed()
            .map_or_else(String::new, |v| format!(" · {v} Mbps"));
        match self {
            Self::WiredLan { name, .. } => format!("LAN · {name}{rate}"),
            Self::Wifi { name, rssi_dbm, .. } => format!(
                "Wi-Fi · {name}{}{rate}",
                rssi_dbm.map_or_else(String::new, |v| format!(" · {v} dBm"))
            ),
            Self::Unknown => "Unknown".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PingRoute {
    pub gateway: String,
    pub public_ip: String,
    pub custom_ip: Option<String>,
    pub interface_luid: u64,
    pub interface_index: u32,
    pub medium: ActiveNetworkMedium,
    pub lan_eee_enabled: Option<bool>,
    /// Gateway and public probes take different interfaces (e.g. an active VPN).
    pub split_route: bool,
    pub warnings: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PingLocalSnapshot {
    pub medium: ActiveNetworkMedium,
    pub mib: Option<LanMibCounters>,
    pub cpu_total_pct: Option<f64>,
    pub cpu_max_core_pct: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PingSample {
    pub seq: u64,
    pub timestamp_ms: i64,
    pub gateway_rtt_ms: Option<f64>,
    pub public_rtt_ms: Option<f64>,
    pub custom_rtt_ms: Option<f64>,
    pub gateway_baseline_ms: Option<f64>,
    pub public_baseline_ms: Option<f64>,
    pub custom_baseline_ms: Option<f64>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PingTargetStats {
    pub sent: u64,
    pub received: u64,
    pub loss_pct: f64,
    pub min_ms: Option<f64>,
    pub avg_ms: Option<f64>,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub spike_count: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PingTargetKind {
    #[default]
    Gateway,
    Public,
    Custom,
    Both,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpikeEventRecord {
    pub seq: u64,
    pub timestamp_ms: i64,
    pub timestamp_local: String,
    pub target_kind: PingTargetKind,
    pub rtt_ms: Option<f64>,
    pub baseline_ms: Option<f64>,
    pub delta_ms: Option<f64>,
    /// Both uses the gateway for the primary columns. Keep the public result independently.
    pub public_rtt_ms: Option<f64>,
    pub public_baseline_ms: Option<f64>,
    pub medium_snapshot: ActiveNetworkMedium,
    pub mib_delta: Option<LanMibCounters>,
    pub speed_dropped: bool,
    pub rssi_drop_dbm: Option<i32>,
    pub wifi_scan_detected: bool,
    pub cpu_total_pct: Option<f64>,
    pub cpu_max_core_pct: Option<f64>,
    pub correlated_events: Vec<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PingDiagnosisCategory {
    Healthy,
    LocalWifiOrScan,
    LocalLanOrCable,
    LocalSystemCpuLoad,
    IspOrExternalRoute,
    #[default]
    MixedOrInconclusive,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PingDiagnosisVerdict {
    pub category: PingDiagnosisCategory,
    pub headline: String,
    pub evidence: Vec<String>,
    pub next_checks: Vec<String>,
    pub periodic_scan_detected: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PingTestReport {
    pub config: PingTestConfig,
    pub route: PingRoute,
    pub mode: PingTestMode,
    pub duration_secs: u64,
    pub elapsed_secs: f64,
    pub samples: Vec<PingSample>,
    pub spikes: Vec<SpikeEventRecord>,
    pub gateway: PingTargetStats,
    pub public: PingTargetStats,
    pub custom: Option<PingTargetStats>,
    pub verdict: PingDiagnosisVerdict,
    pub warnings: Vec<String>,
    pub cancelled: bool,
    pub samples_total: u64,
    pub spike_events: u64,
    pub current_medium: ActiveNetworkMedium,
    pub collecting_events: bool,
    pub error: Option<String>,
}
