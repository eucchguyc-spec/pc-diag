use super::*;

notes!(
    INSTALL,
    ["裝置識別碼與 INF 不符", "驅動套件不完整"],
    [
        "No matching INF for hardware ID",
        "Incomplete driver package"
    ],
    [
        "裝置管理員 > 詳細資料 > 硬件識別碼",
        "Windows > INF > setupapi.dev.log"
    ],
    [
        "Device Manager > Details > Hardware Ids",
        "Windows > INF > setupapi.dev.log"
    ]
);
notes!(
    DRIVER,
    ["驅動初始化失敗", "裝置或韌體回應異常"],
    [
        "Driver initialization failure",
        "Device or firmware not responding"
    ],
    ["裝置管理員 > 事件與驅動版本", "Kernel-PnP > Configuration"],
    [
        "Device Manager > Events and driver version",
        "Kernel-PnP > Configuration"
    ]
);
notes!(
    RES,
    ["系統資源不足", "驅動資源配置錯誤"],
    ["Insufficient resources", "Driver allocation fault"],
    ["裝置管理員 > 資源", "系統資訊 > 硬件資源 > 衝突/共用"],
    [
        "Device Manager > Resources",
        "System Information > Hardware Resources > Conflicts/Sharing"
    ]
);
notes!(
    STATE,
    ["裝置設定變更", "安裝或移除作業尚未完成"],
    [
        "Changed device configuration",
        "Pending installation or removal"
    ],
    ["裝置管理員 > 事件", "系統記錄 > Kernel-PnP"],
    ["Device Manager > Events", "System log > Kernel-PnP"]
);
notes!(
    DISABLED,
    ["管理員停用裝置", "硬件或韌體停用裝置"],
    [
        "Administrative device disablement",
        "Hardware or firmware disablement"
    ],
    ["裝置管理員 > 一般 > 裝置狀態", "BIOS > 內建裝置設定"],
    [
        "Device Manager > General > Device status",
        "BIOS > Onboard devices"
    ]
);
notes!(
    GONE,
    ["周邊裝置離線", "USB 或 PCIe 連線中斷"],
    ["Peripheral offline", "USB or PCIe link interrupted"],
    ["裝置管理員 > 顯示隱藏裝置", "裝置連接埠與線材"],
    [
        "Device Manager > Show hidden devices",
        "Device port and cable"
    ]
);
notes!(
    SIGN,
    ["簽章無法驗證", "驅動檔案損毀"],
    ["Signature verification failure", "Corrupt driver file"],
    [
        "裝置管理員 > 驅動程式 > 數位簽署人",
        "CodeIntegrity > Operational"
    ],
    [
        "Device Manager > Driver > Digital Signer",
        "CodeIntegrity > Operational"
    ]
);
notes!(
    SERVICE,
    ["驅動服務已停用", "服務鍵或驅動映像損毀"],
    [
        "Disabled driver service",
        "Damaged service key or driver image"
    ],
    [
        "裝置管理員 > 詳細資料 > 服務",
        "系統記錄 > Service Control Manager"
    ],
    [
        "Device Manager > Details > Service",
        "System log > Service Control Manager"
    ]
);
notes!(
    TPM,
    ["韌體 TPM 停用", "TPM 版本低於 2.0"],
    ["Firmware TPM disabled", "TPM below version 2.0"],
    [
        "tpm.msc > 規格版本",
        "BIOS > Security > Intel PTT / AMD fTPM"
    ],
    [
        "tpm.msc > Specification Version",
        "BIOS > Security > Intel PTT / AMD fTPM"
    ]
);
notes!(
    SECURE,
    ["安全開機未啟用", "傳統開機模式", "UEFI 金鑰未配置"],
    [
        "Secure Boot disabled",
        "Legacy boot mode",
        "Unprovisioned UEFI keys"
    ],
    [
        "msinfo32 > 安全開機狀態",
        "BIOS > Boot / Security > Secure Boot 與 CSM"
    ],
    [
        "msinfo32 > Secure Boot State",
        "BIOS > Boot / Security > Secure Boot and CSM"
    ]
);
notes!(
    VBS,
    ["UEFI 或 TPM 2.0 條件不足", "安全功能狀態不完整"],
    [
        "Unmet UEFI or TPM 2.0 requirement",
        "Incomplete platform security state"
    ],
    [
        "msinfo32 > BIOS 模式及虛擬化型安全性",
        "tpm.msc > 規格版本",
        "Windows 安全性 > 核心隔離 > 記憶體完整性"
    ],
    [
        "msinfo32 > BIOS Mode and Virtualization-based security",
        "tpm.msc > Specification Version",
        "Windows Security > Core isolation > Memory integrity"
    ]
);
notes!(
    HVCI,
    [
        "記憶體完整性未啟用",
        "不相容的核心驅動程式阻礙啟用",
        "虛擬化型安全性未運行"
    ],
    [
        "Memory integrity disabled",
        "Incompatible kernel driver preventing activation",
        "Virtualization-based security inactive"
    ],
    [
        "Windows 安全性 > 裝置安全性 > 核心隔離 > 記憶體完整性",
        "核心隔離 > 檢視不相容的驅動程式（如有）",
        "msinfo32 > 虛擬化型安全性 > 執行中的服務 > HVCI"
    ],
    [
        "Windows Security > Device security > Core isolation > Memory integrity",
        "Core isolation > Review incompatible drivers (if listed)",
        "msinfo32 > Virtualization-based security > Services Running > Hypervisor enforced Code Integrity"
    ]
);
notes!(
    VAN_INCOMPATIBLE,
    [
        "Vanguard 提示中指名的驅動或程式不相容",
        "更新或移除軟件後，舊版本檔案仍可能載入"
    ],
    [
        "A driver or application named by Vanguard is incompatible",
        "An older component may remain loaded after an update or removal"
    ],
    [
        "Vanguard 訊息 > 記錄完整檔名、路徑和時間",
        "檔案內容 > 數位簽章及產品版本",
        "Windows 事件檢視器 > CodeIntegrity / Operational，按檔名及時間交叉核對"
    ],
    [
        "Vanguard dialog > Record the exact filename, path and time",
        "File properties > Digital signatures and product version",
        "Event Viewer > CodeIntegrity / Operational, correlate filename and time"
    ]
);
notes!(
    VGC,
    ["Vanguard 服務停用或啟動失敗", "Vanguard 安裝不完整"],
    [
        "Disabled or failed Vanguard service",
        "Incomplete Vanguard installation"
    ],
    [
        "services.msc > vgc 的狀態及啟動類型",
        "系統記錄 > Service Control Manager > vgk / vgc"
    ],
    [
        "services.msc > vgc status and startup type",
        "System log > Service Control Manager > vgk / vgc"
    ]
);

pub(super) const PROBLEMS: &[Entry] = &[
    row!(
        DeviceProblem,
        "CM_PROB 1",
        "CM_PROB_NOT_CONFIGURED",
        "PnP / Install",
        false,
        None,
        "裝置尚未正確設定",
        "Device not configured correctly",
        INSTALL
    ),
    row!(
        DeviceProblem,
        "CM_PROB 3",
        "CM_PROB_OUT_OF_MEMORY",
        "PnP / Resources",
        false,
        None,
        "驅動損毀或系統資源不足",
        "Driver corruption or low system resources",
        RES
    ),
    row!(
        DeviceProblem,
        "CM_PROB 10",
        "CM_PROB_FAILED_START",
        "PnP / Start",
        false,
        None,
        "裝置啟動失敗",
        "Device failed to start",
        DRIVER
    ),
    row!(
        DeviceProblem,
        "CM_PROB 12",
        "CM_PROB_NORMAL_CONFLICT",
        "PnP / Resources",
        false,
        None,
        "可分配給裝置的資源不足",
        "No free resource configuration for the device",
        RES
    ),
    row!(
        DeviceProblem,
        "CM_PROB 14",
        "CM_PROB_NEED_RESTART",
        "PnP / Restart",
        false,
        None,
        "裝置變更等待重新啟動",
        "Device change pending restart",
        STATE
    ),
    row!(
        DeviceProblem,
        "CM_PROB 18",
        "CM_PROB_REINSTALL",
        "PnP / Install",
        false,
        None,
        "裝置需要重新安裝驅動",
        "Driver reinstallation required",
        INSTALL
    ),
    row!(
        DeviceProblem,
        "CM_PROB 19",
        "CM_PROB_REGISTRY",
        "PnP / Registry",
        false,
        None,
        "裝置登錄設定不完整或損毀",
        "Incomplete or damaged device registry configuration",
        SERVICE
    ),
    row!(
        DeviceProblem,
        "CM_PROB 21",
        "CM_PROB_WILL_BE_REMOVED",
        "PnP / Remove",
        false,
        None,
        "Windows 正在移除裝置",
        "Device removal in progress",
        STATE
    ),
    row!(
        DeviceProblem,
        "CM_PROB 22",
        "CM_PROB_DISABLED",
        "PnP / Config",
        false,
        None,
        "裝置已在 Windows 中停用",
        "Device disabled in Windows",
        DISABLED
    ),
    row!(
        DeviceProblem,
        "CM_PROB 24",
        "CM_PROB_DEVICE_NOT_THERE",
        "PnP / Device",
        false,
        None,
        "裝置未出現、無法運作或驅動不完整",
        "Device absent, not functioning or missing required drivers",
        GONE
    ),
    row!(
        DeviceProblem,
        "CM_PROB 28",
        "CM_PROB_FAILED_INSTALL",
        "PnP / Install",
        false,
        None,
        "裝置所需驅動尚未安裝",
        "Required device driver not installed",
        INSTALL
    ),
    row!(
        DeviceProblem,
        "CM_PROB 29",
        "CM_PROB_HARDWARE_DISABLED",
        "PnP / Firmware",
        false,
        None,
        "韌體未提供裝置所需資源",
        "Firmware did not provide required device resources",
        DISABLED
    ),
    row!(
        DeviceProblem,
        "CM_PROB 31",
        "CM_PROB_FAILED_ADD",
        "PnP / Driver",
        false,
        None,
        "Windows 無法加入所需驅動",
        "Windows could not add a required device driver",
        DRIVER
    ),
    row!(
        DeviceProblem,
        "CM_PROB 32",
        "CM_PROB_DISABLED_SERVICE",
        "PnP / Service",
        false,
        None,
        "裝置的驅動服務已停用",
        "Device driver service disabled",
        SERVICE
    ),
    row!(
        DeviceProblem,
        "CM_PROB 37",
        "CM_PROB_FAILED_DRIVER_ENTRY",
        "PnP / Driver",
        false,
        None,
        "驅動入口函式初始化失敗",
        "Driver entry routine failed to initialize",
        DRIVER
    ),
    row!(
        DeviceProblem,
        "CM_PROB 39",
        "CM_PROB_DRIVER_FAILED_LOAD",
        "PnP / Driver",
        false,
        None,
        "Windows 無法載入驅動映像",
        "Driver image could not be loaded",
        INSTALL
    ),
    row!(
        DeviceProblem,
        "CM_PROB 43",
        "CM_PROB_FAILED_POST_START",
        "PnP / Driver",
        false,
        None,
        "驅動回報裝置故障，Windows 停止裝置",
        "Driver reported a failure and Windows stopped the device",
        DRIVER
    ),
    row!(
        DeviceProblem,
        "CM_PROB 45",
        "CM_PROB_PHANTOM",
        "PnP / Device",
        false,
        None,
        "先前連接的裝置目前離線",
        "Previously connected device is absent",
        GONE
    ),
    row!(
        DeviceProblem,
        "CM_PROB 47",
        "CM_PROB_HELD_FOR_EJECT",
        "PnP / Eject",
        false,
        None,
        "裝置等待安全移除",
        "Device held for safe removal",
        STATE
    ),
    row!(
        DeviceProblem,
        "CM_PROB 52",
        "CM_PROB_UNSIGNED_DRIVER",
        "PnP / Signature",
        false,
        None,
        "Windows 無法驗證驅動數位簽章",
        "Driver signature could not be verified",
        SIGN
    ),
    row!(
        DeviceProblem,
        "CM_PROB 54",
        "CM_PROB_DEVICE_RESET",
        "PnP / Reset",
        false,
        None,
        "裝置處於重設流程",
        "Device reset in progress",
        STATE
    ),
];

pub(super) const VAN: &[Entry] = &[
    row!(
        Vanguard,
        "VAN9001",
        "VAN9001",
        "Vanguard / TPM",
        false,
        None,
        "Vanguard 未偵測到已啟用的 TPM 2.0",
        "Vanguard did not detect an enabled TPM 2.0 device",
        TPM
    ),
    row!(
        Vanguard,
        "VAN9003",
        "VAN9003",
        "Vanguard / UEFI",
        false,
        None,
        "Vanguard 未偵測到已啟用的安全開機",
        "Vanguard did not detect active Secure Boot",
        SECURE
    ),
    row!(
        Vanguard,
        "VAN9005",
        "VAN9005",
        "Vanguard / VBS",
        false,
        None,
        "Vanguard 未確認 VBS 所需的 TPM 2.0 及 UEFI 環境",
        "Vanguard could not verify the TPM 2.0 and UEFI prerequisites for VBS",
        VBS
    ),
    row!(
        Vanguard,
        "VAN1067",
        "VAN1067",
        "Vanguard / Service",
        false,
        None,
        "Vanguard 啟動或系統連線檢查發生錯誤",
        "Vanguard startup or system check-in failed",
        VGC
    ),
    row!(
        Vanguard,
        "VAN -81",
        "VAN -81",
        "Vanguard / Service",
        false,
        None,
        "必要服務啟動失敗",
        "Required service failed to start",
        VGC
    ),
];

pub(super) const VAN_COMPATIBILITY: &[Entry] = &[row!(
    Vanguard,
    "VAN: INCOMPATIBLE SOFTWARE",
    "VAN_INCOMPATIBLE_SOFTWARE",
    "Vanguard / Driver compatibility",
    false,
    None,
    "核對 Vanguard 指名的檔案。只有服務運行或 HVCI 關閉不足以判定是哪個驅動。",
    "Identify the file named by Vanguard. Service activity or an inactive HVCI setting alone cannot identify the driver.",
    VAN_INCOMPATIBLE
)];

pub(super) const VAN_RESTRICTION: &[Entry] = &[row!(
    Vanguard,
    "VAN: RESTRICTION: 5",
    "VAN: RESTRICTION: 5",
    "Vanguard / HVCI",
    false,
    None,
    "Vanguard 無法確認記憶體完整性（HVCI）已啟用並正常運行",
    "Vanguard could not verify active memory integrity (HVCI)",
    HVCI
)];
