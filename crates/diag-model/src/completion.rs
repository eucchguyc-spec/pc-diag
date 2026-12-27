//! Desktop completion data. No dependency on the presentation framework.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestKind {
    #[default]
    Ram,
    CpuDegradation,
    GpuVram,
    StorageScan,
    AutoTriage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NavTab {
    #[default]
    Ram,
    CpuDegradation,
    GpuVram,
    StorageScan,
    StorageBenchmark,
    AutoTriage,
}

impl NavTab {
    pub fn test_kind(self) -> TestKind {
        match self {
            Self::Ram => TestKind::Ram,
            Self::CpuDegradation => TestKind::CpuDegradation,
            Self::GpuVram => TestKind::GpuVram,
            Self::StorageScan | Self::StorageBenchmark => TestKind::StorageScan,
            Self::AutoTriage => TestKind::AutoTriage,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestCompletionVerdict {
    Passed,
    CompletedWithWarnings,
    Failed,
    AbortedByGuard,
    #[default]
    CancelledByUser,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TestCompletionSummary {
    pub run_id: u64,
    pub test_kind: TestKind,
    pub title: String,
    pub verdict: TestCompletionVerdict,
    pub duration_secs: f64,
    pub error_count: u64,
    pub warning_count: u64,
    pub highlights: Vec<(String, String)>,
    pub target_tab: NavTab,
    pub finished_at_local: String,
}
