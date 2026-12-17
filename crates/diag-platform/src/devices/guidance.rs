//! Local service notes. Device Manager's problem number is the observation.
//! Causes are possible explanations only, never inferred failures.
use crate::system::devices::problem_symbol;
use windows::Win32::Devices::DeviceAndDriverInstallation::CM_PROB;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProblemGuidance {
    pub code_name: &'static str,
    pub spec: &'static str,
    pub causes: &'static [&'static str],
    pub check: &'static str,
}

pub fn lookup_cm_problem_guidance(code: u32, is_usb: bool) -> ProblemGuidance {
    let (spec, causes, check): (&str, &[&str], &str) = match (code, is_usb) {
        (43, true) => (
            "USB device descriptor request failed or hardware reported failure",
            &[
                "USB 線材或前置面板接觸不良、供電不足",
                "裝置主控晶片異常",
                "主板 xHCI 控制器或連接埠異常",
            ],
            "移除 Hub，改用主板後方原生 USB 埠及已知正常的線材單獨測試。",
        ),
        (43, false) => (
            "Windows stopped the device after a reported failure",
            &["驅動程式回報裝置故障", "裝置供電或連接不穩"],
            "查看裝置內容的事件及驅動程式版本，核對硬件連接及供電。",
        ),
        (28, _) => (
            "No compatible driver installed for device",
            &["缺少主板晶片組、Serial IO、MEI 或周邊裝置驅動程式"],
            "在裝置內容的詳細資料核對 VID/PID 或 VEN/DEV，安裝相符的原廠驅動程式。",
        ),
        (10, _) => (
            "Device failed to start (I/O timeout or driver init error)",
            &["驅動版本不相容", "ACPI 或電源狀態未重設", "裝置故障"],
            "檢查裝置啟動事件及最近的驅動更新。桌面電腦正常關機後可拔除電源線 30 秒再開機，或回復已知正常版本。",
        ),
        (31, _) => (
            "Windows could not load the drivers required for this device",
            &["必要驅動或相依服務載入失敗", "更新後版本不匹配"],
            "核對裝置內容的相依服務、INF 及同一時段的 Kernel-PnP 事件。",
        ),
        (39, _) => (
            "Device driver could not be loaded",
            &[
                "驅動檔缺失或損毀",
                "UpperFilters / LowerFilters 指向失效的篩選器驅動",
            ],
            "核對驅動程式詳細資料及篩選器服務，從原廠套件修復驅動程式。",
        ),
        (52, _) => (
            "Windows could not verify the driver signature",
            &["數位簽章驗證失敗", "驅動套件不完整或已變更"],
            "核對 CodeIntegrity / Operational 記錄、簽發者及原廠簽署版本。",
        ),
        (22, _) => (
            "Device disabled",
            &["裝置已在 Windows 停用"],
            "核對裝置管理員的啟用狀態及停用原因。",
        ),
        (14, _) => (
            "Device restart required",
            &["驅動程式更新仍待重新啟動"],
            "儲存工作並重新啟動 Windows，之後重新檢查裝置狀態。",
        ),
        (32, _) => (
            "Driver service disabled",
            &["裝置驅動服務已停用", "其他服務接管裝置"],
            "核對驅動程式服務、啟動方式及裝置安裝記錄。",
        ),
        (0, _) => (
            "Device not started or pending removal",
            &["裝置狀態轉換", "啟動尚未完成"],
            "待裝置狀態穩定後重新掃描，核對裝置內容及 Kernel-PnP 記錄。",
        ),
        _ => (
            "Configuration Manager reported a device problem",
            &["裝置設定、驅動程式或硬件狀態異常"],
            "核對裝置內容的一般、事件及驅動程式分頁，對照安裝記錄。",
        ),
    };
    ProblemGuidance {
        code_name: problem_symbol(CM_PROB(code)),
        spec,
        causes,
        check,
    }
}
