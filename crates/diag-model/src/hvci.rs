//! Keep the running state, boot-time settings and historical evidence independent.
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HvciSources {
    pub scenario_key_utc: Option<String>,
    pub scenario_enabled: Option<bool>,
    pub wmi_configured: Option<bool>,
    pub wmi_running: Option<bool>,
    pub volatile_enabled: Option<bool>,
    pub policy: Option<u32>,
    pub mdm_policy: Option<u32>,
    pub warnings: Vec<String>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HvciHistory {
    pub readable: bool,
    pub events_3087: u32,
    pub events_3111: u32,
    pub events_3074: u32,
    pub driver_files: Vec<String>,
    pub latest_utc: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HvciState {
    Running,
    OffBySetting,
    ConfiguredNotRunning,
    Off,
    ConflictingEvidence,
    AuditMode,
    #[default]
    Unknown,
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HvciReport {
    pub state: HvciState,
    pub vbs_status: String,
    pub ci_options: Option<u32>,
    pub ci_error: Option<String>,
    pub sources: HvciSources,
    pub history: HvciHistory,
}

impl HvciReport {
    /// Render the same measurements in the CLI, GUI and local Markdown.
    /// The registry key timestamp covers every value beneath the key.
    pub fn rows(&self, english: bool) -> Vec<(&'static str, String)> {
        let t = |zh: &'static str, en: &'static str| if english { en } else { zh };
        let yes = |v: Option<bool>| match v {
            Some(true) => t("是", "Yes"),
            Some(false) => t("否", "No"),
            None => "—",
        };
        let src = &self.sources;
        let h = &self.history;
        use HvciState::*;
        let meaning = match self.state {
            Running => t("記憶體完整性正在運行。", "Memory integrity is running."),
            OffBySetting => t(
                "設定明確關閉，記憶體完整性未運行。",
                "Explicitly disabled in configuration. Memory integrity is off.",
            ),
            ConfiguredNotRunning => t(
                "已設定啟用，尚未運行。核對重新啟動及相容性記錄。",
                "Configured on, currently inactive. Check restart status and compatibility events.",
            ),
            Off => t(
                "未運行。缺少明確的關閉設定。",
                "Inactive. No explicit off setting confirmed.",
            ),
            ConflictingEvidence => t(
                "來源不一致。核對開機設定、執行中狀態及管理原則。",
                "Sources disagree. Compare policy, boot configuration and live state.",
            ),
            AuditMode => t(
                "偵測到稽核模式，須另核對強制執行旗標。",
                "Audit mode detected. Check the separate enforcement bit.",
            ),
            Unknown => t(
                "查詢資料不足，無法判定運行狀態。",
                "Insufficient runtime evidence.",
            ),
        };
        let mut rows = vec![
            (t("狀態判讀", "Assessment"), meaning.to_owned()),
            ("VBS", self.vbs_status.clone()),
            (
                t("HVCI 設定", "HVCI setting"),
                match src.scenario_enabled {
                    Some(true) => "Enabled=1",
                    Some(false) => "Enabled=0",
                    None => "—",
                }
                .into(),
            ),
            (
                t("WMI 設定 / 運行", "WMI configured / running"),
                format!("{} / {}", yes(src.wmi_configured), yes(src.wmi_running)),
            ),
            (
                "Code Integrity",
                self.ci_options
                    .map(|v| format!("0x{v:08X}"))
                    .or_else(|| self.ci_error.clone())
                    .unwrap_or_else(|| "—".into()),
            ),
        ];
        if let Some(v) = self.ci_options {
            rows.push((
                t("HVCI 啟用 / 稽核", "HVCI enabled / audit"),
                format!(
                    "{} / {}",
                    yes(Some(v & 0x400 != 0)),
                    yes(Some(v & 0x800 != 0))
                ),
            ));
        }
        if let Some(v) = src.volatile_enabled {
            rows.push(("CI State · HVCIEnabled", u8::from(v).to_string()));
        }
        if let Some(v) = &src.scenario_key_utc {
            rows.push((t("機碼最後寫入 UTC", "Key last write UTC"), v.clone()));
        }
        let policy = |v: Option<u32>| v.map(|n| n.to_string()).unwrap_or_else(|| "—".into());
        rows.push((
            t("群組原則 / CSP 快取", "Group Policy / CSP cache"),
            format!("{} / {}", policy(src.policy), policy(src.mdm_policy)),
        ));
        let found = h.events_3087 != 0 || h.events_3111 != 0 || h.events_3074 != 0;
        let complete = h.readable && h.warnings.is_empty();
        let summary = if found {
            t(
                "有 HVCI 相關記錄，須核對時間及檔名。未確認關閉原因。",
                "HVCI events recorded. Check times and files. No established cause for the current setting.",
            )
        } else if complete {
            t(
                "保留的事件中未見 HVCI 相容性或原則錯誤。未測試全部驅動。",
                "No matching retained events. Driver compatibility not fully tested.",
            )
        } else {
            t(
                "記錄不足，無法排除相容性問題。",
                "Limited history. Compatibility issues cannot be excluded.",
            )
        };
        if h.readable || found {
            rows.push((
                "CodeIntegrity / Operational",
                format!(
                    "3087 × {}   3111 × {}   3074 × {}",
                    h.events_3087, h.events_3111, h.events_3074
                ),
            ));
        }
        rows.push((t("驅動證據", "Driver evidence"), summary.into()));
        if let Some(v) = &h.latest_utc {
            rows.push((t("最近相關事件 UTC", "Latest match UTC"), v.clone()));
        }
        if !h.driver_files.is_empty() {
            rows.push((
                t("事件內的驅動檔名", "Driver files in events"),
                h.driver_files.join(", "),
            ));
        }
        for w in src.warnings.iter().chain(&h.warnings) {
            rows.push((t("來源警告", "Source warning"), w.clone()));
        }
        let impact = match self.state {
            Running => t(
                "HVCI 運行條件已符合。帳號要求由 Vanguard 判定。",
                "HVCI is running. Vanguard evaluates account requirements.",
            ),
            ConflictingEvidence | Unknown | AuditMode => t(
                "未確認 HVCI 條件。須以 Vanguard 實際提示核對。",
                "HVCI state unresolved. Check the actual Vanguard message.",
            ),
            _ => t(
                "若 Vanguard 要求 HVCI，啟動可能受限。帳號要求未經驗證。",
                "Launch may be restricted if Vanguard requires HVCI. Account requirements unverified.",
            ),
        };
        rows.push(("VALORANT", impact.into()));
        rows
    }
}
