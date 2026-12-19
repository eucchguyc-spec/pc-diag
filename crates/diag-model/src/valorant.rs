//! Point-in-time observations. The ten preflight checks describe the platform.
//! No combination of process and service names proves a successful game launch.
use crate::{ValorantReadinessReport, VanguardServiceState};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VanguardCondition {
    NotInstalled,
    Incomplete,
    Disabled,
    Unknown,
    Running,
    Stopped,
    Transitioning,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ValorantLaunchObservation {
    VanguardNotInstalled,
    VanguardIncomplete,
    VanguardDisabled,
    VanguardUnknown,
    VanguardStopped,
    VanguardTransitioning,
    VanguardPaused,
    GameUnknown,
    VanguardOnly,
    LauncherOnly,
    GameAndVanguardObserved,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ValorantRuntimeEvidence {
    pub observed_at_utc: DateTime<Utc>,
    pub vanguard: VanguardServiceState,
    pub pawnio_service: String,
    pub managed_pawnio_service: String,
    pub riot_client_running: Option<bool>,
    pub valorant_launcher_running: Option<bool>,
    pub valorant_game_running: Option<bool>,
    pub process_query_error: Option<String>,
}

impl VanguardServiceState {
    /// "installed" is an old presence hint. False also occurs after access
    /// denied, so use the separate observations to establish absence.
    pub fn condition(&self) -> VanguardCondition {
        use VanguardCondition::*;
        let services = [
            (self.vgk_status.as_str(), self.vgk_start_type.as_str()),
            (self.vgc_status.as_str(), self.vgc_start_type.as_str()),
        ];
        let known_state = |s: &str| {
            matches!(
                s,
                "Running"
                    | "Stopped"
                    | "Paused"
                    | "StartPending"
                    | "StopPending"
                    | "PausePending"
                    | "ContinuePending"
            )
        };
        let known_start = |s: &str| matches!(s, "System" | "Boot" | "Automatic" | "Manual");
        if services.iter().any(|(_, start)| *start == "Disabled") {
            return Disabled;
        }
        if services.iter().all(|(state, _)| *state == "Not Installed") {
            return NotInstalled;
        }
        if services.iter().any(|(state, _)| *state == "Not Installed") {
            return if services
                .iter()
                .any(|(s, t)| *s != "Not Installed" && (known_state(s) || known_start(t)))
            {
                Incomplete
            } else {
                Unknown
            };
        }
        if !services
            .iter()
            .all(|(state, start)| known_state(state) && known_start(start))
        {
            return Unknown;
        }
        if services.iter().any(|(s, _)| s.ends_with("Pending")) {
            return Transitioning;
        }
        if services.iter().any(|(s, _)| *s == "Paused") {
            return Paused;
        }
        if services.iter().any(|(s, _)| *s == "Stopped") {
            return Stopped;
        }
        Running
    }

    pub fn stopped_on_demand_only(&self) -> bool {
        self.condition() == VanguardCondition::Stopped
            && (self.vgk_status != "Stopped" || self.vgk_start_type == "Manual")
            && (self.vgc_status != "Stopped" || self.vgc_start_type == "Manual")
    }
}

impl ValorantLaunchObservation {
    fn from_state(
        services: &VanguardServiceState,
        game: Option<bool>,
        launcher: Option<bool>,
    ) -> Self {
        use VanguardCondition::*;
        match services.condition() {
            NotInstalled => Self::VanguardNotInstalled,
            Incomplete => Self::VanguardIncomplete,
            Disabled => Self::VanguardDisabled,
            Unknown => Self::VanguardUnknown,
            Stopped => Self::VanguardStopped,
            Transitioning => Self::VanguardTransitioning,
            Paused => Self::VanguardPaused,
            Running => match game {
                None => Self::GameUnknown,
                Some(true) => Self::GameAndVanguardObserved,
                Some(false) if launcher == Some(true) => Self::LauncherOnly,
                Some(false) => Self::VanguardOnly,
            },
        }
    }

    pub fn summary(self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::VanguardNotInstalled => (
                "Vanguard 未安裝，無法驗證遊戲啟動",
                "Vanguard not installed. Game launch unverified.",
            ),
            Self::VanguardIncomplete => (
                "Vanguard 服務不齊，無法確認啟動",
                "Vanguard installation incomplete. Launch unverified.",
            ),
            Self::VanguardDisabled => (
                "Vanguard 服務已停用，請核對啟動設定",
                "A Vanguard service is disabled. Check its startup type.",
            ),
            Self::VanguardUnknown => (
                "Vanguard 狀態未能確認，請檢查查詢權限",
                "Vanguard state unknown. Check query permissions.",
            ),
            Self::VanguardStopped => (
                "Vanguard 尚未完全運行，單次快照無法確認啟動失敗",
                "A Vanguard service is stopped. Launch failure unconfirmed.",
            ),
            Self::VanguardTransitioning => (
                "Vanguard 狀態變更中，稍後再查",
                "Vanguard is changing state. Check again shortly.",
            ),
            Self::VanguardPaused => (
                "Vanguard 服務暫停中，未確認啟動",
                "A Vanguard service is paused. Launch unverified.",
            ),
            Self::GameUnknown => (
                "Vanguard 運行中，未取得遊戲程序狀態",
                "Vanguard running. Game process state unknown.",
            ),
            Self::VanguardOnly => (
                "Vanguard 運行中，未見遊戲程序",
                "Vanguard running. No game process observed.",
            ),
            Self::LauncherOnly => (
                "只見 VALORANT 啟動器，未見遊戲主程序",
                "VALORANT launcher seen. Game process not observed.",
            ),
            Self::GameAndVanguardObserved => (
                "遊戲與 Vanguard 同時運行，未確認已進入主選單",
                "Game and Vanguard running. Main menu unverified.",
            ),
        };
        if english { en } else { zh }
    }
}

impl ValorantReadinessReport {
    pub fn launch_observation(&self) -> ValorantLaunchObservation {
        self.runtime.as_ref().map_or_else(
            || ValorantLaunchObservation::from_state(&self.vanguard_services, None, None),
            ValorantRuntimeEvidence::launch_observation,
        )
    }
    pub fn launch_summary(&self, english: bool) -> &'static str {
        self.launch_observation().summary(english)
    }
}

impl ValorantRuntimeEvidence {
    pub fn launch_observation(&self) -> ValorantLaunchObservation {
        ValorantLaunchObservation::from_state(
            &self.vanguard,
            self.valorant_game_running,
            self.valorant_launcher_running,
        )
    }
    pub fn launch_summary(&self, english: bool) -> &'static str {
        self.launch_observation().summary(english)
    }

    pub fn rows(&self, english: bool) -> Vec<(&'static str, String)> {
        let text = |zh: &'static str, en: &'static str| if english { en } else { zh };
        let process = |running| {
            match running {
                Some(true) => text("運行中", "Running"),
                Some(false) => text("未見程序", "Not observed"),
                None => text("無法查詢", "Unknown"),
            }
            .to_owned()
        };
        let service = |s: &str| {
            if s.is_empty() {
                "Unknown".to_owned()
            } else {
                s.to_owned()
            }
        };
        let mut rows = vec![
            (
                text("快照時間 UTC", "Snapshot UTC"),
                self.observed_at_utc.format("%Y-%m-%d %H:%M:%S").to_string(),
            ),
            ("Riot Client", process(self.riot_client_running)),
            ("VALORANT.exe", process(self.valorant_launcher_running)),
            (
                "VALORANT-Win64-Shipping.exe",
                process(self.valorant_game_running),
            ),
            ("PawnIO", service(&self.pawnio_service)),
            ("pc_diag_pawnio", service(&self.managed_pawnio_service)),
        ];
        if let Some(error) = &self.process_query_error {
            rows.push((text("程序查詢", "Process query"), error.clone()));
        }
        rows.push((text("判讀","Interpretation"), text(
            "系統驅動可在感測器關閉後繼續運行。僅憑同時運行或服務狀態，無法確認相容性或攔截原因。",
            "The system driver can remain loaded after sensors are switched off. Service and process states alone cannot establish compatibility or the cause of a block."
        ).into()));
        rows
    }
}

#[cfg(test)]
mod tests;
