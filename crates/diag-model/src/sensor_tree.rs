//! A tree is one coherent sampling tick. IDs, unlike labels, are not localized.
use crate::PawnioStatus;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum SensorSourceTier {
    #[default]
    UserMode,
    PawnIo,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum SensorCategory {
    Voltages,
    Temperatures,
    Powers,
    Fans,
    Clocks,
    Utilization,
    #[default]
    Data,
}

impl SensorCategory {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Voltages => "Voltages",
            Self::Temperatures => "Temperatures",
            Self::Powers => "Powers",
            Self::Fans => "Fans",
            Self::Clocks => "Clocks",
            Self::Utilization => "Utilization",
            Self::Data => "Data",
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum HardwareNodeKind {
    Motherboard,
    Cpu,
    Memory,
    Gpu,
    Storage,
    #[default]
    System,
}

/// Evidence for an unavailable reading. A missing field on older reports
/// means unknown, never an assertion that the physical sensor is absent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum SensorIssue {
    RequiresElevation,
    PawnIoInactive,
    AwaitingSample,
    InvalidReading,
    FanInput {
        raw_rpm: u32,
    },
    Dimm {
        probe: crate::DimmThermalProbe,
    },
    GpuVoltage {
        status: crate::WddmVoltageStatus,
        raw_mv: Option<u32>,
    },
    GpuMemory {
        probe: crate::MemoryTempProbe,
    },
    NvmeProbe {
        raw_kelvin: u16,
    },
    AtaCounter {
        statistics_error: Option<String>,
    },
    NoTelemetry,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SensorRow {
    pub id: String,
    pub label: String,
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<SensorIssue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    pub decimals: u8,
    pub source_tier: SensorSourceTier,
    pub is_alert: bool,
}
impl SensorRow {
    pub fn format_value(&self, v: Option<f64>) -> String {
        let Some(v) = v.filter(|v| v.is_finite()) else {
            return "N/A".into();
        };
        let p = usize::from(self.decimals.min(6));
        if self.unit.is_empty() {
            format!("{v:.p$}")
        } else {
            format!("{v:.p$} {}", self.unit)
        }
    }
    pub fn clear(&mut self) {
        self.value = None;
        self.issue = None;
        self.min = None;
        self.max = None;
        self.is_alert = false;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SensorGroup {
    pub category: SensorCategory,
    pub rows: Vec<SensorRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HardwareSensorNode {
    pub id: String,
    pub kind: HardwareNodeKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    pub groups: Vec<SensorGroup>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnifiedSensorTreeReport {
    pub sampled_at_utc: DateTime<Utc>,
    pub pawnio_status: PawnioStatus,
    pub nodes: Vec<HardwareSensorNode>,
}

fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl UnifiedSensorTreeReport {
    /// Keep the path to each matching leaf. A parent match includes its subtree.
    pub fn filtered(&self, query: &str) -> Self {
        let needle = normalized(query);
        let mut result = self.clone();
        if needle.is_empty() {
            return result;
        }
        let matches = |s: &str| normalized(s).contains(&needle);
        result.nodes.retain_mut(|n| {
            if matches(&n.name)
                || matches(&format!("{:?}", n.kind))
                || n.subtitle.as_deref().is_some_and(matches)
            {
                return true;
            }
            n.groups.retain_mut(|g| {
                if matches(g.category.label()) {
                    return true;
                }
                g.rows
                    .retain(|r| matches(&r.label) || matches(&r.id) || matches(&r.unit));
                !g.rows.is_empty()
            });
            !n.groups.is_empty()
        });
        result
    }

    pub fn rows_mut(&mut self) -> impl Iterator<Item = &mut SensorRow> {
        self.nodes
            .iter_mut()
            .flat_map(|n| &mut n.groups)
            .flat_map(|g| &mut g.rows)
    }

    /// Never show a previous connection's readings after a safety transition.
    pub fn invalidate_kernel(&mut self, status: PawnioStatus) {
        let issue = SensorIssue::from_pawnio(&status);
        self.pawnio_status = status;
        for r in self
            .rows_mut()
            .filter(|r| r.source_tier == SensorSourceTier::PawnIo)
        {
            r.clear();
            r.issue = Some(issue.clone());
        }
    }
}

impl SensorIssue {
    pub fn from_pawnio(status: &PawnioStatus) -> Self {
        match status {
            PawnioStatus::RequiresElevation => Self::RequiresElevation,
            s if s.is_active() => Self::AwaitingSample,
            _ => Self::PawnIoInactive,
        }
    }
}
