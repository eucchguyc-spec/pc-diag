use super::*;

notes!(
    SPARE,
    ["備援區塊消耗", "媒體淘汰區塊增加"],
    ["Spare block consumption", "Rising media block retirements"],
    [
        "NVMe SMART > Available Spare 與 Threshold",
        "Media Errors 計數"
    ],
    [
        "NVMe SMART > Available Spare and Threshold",
        "Media Errors counter"
    ]
);
notes!(
    HEAT,
    ["散熱接觸不良", "環境溫度超出控制器範圍"],
    [
        "Poor heatsink contact",
        "Ambient temperature outside operating range"
    ],
    ["NVMe SMART > Composite Temperature", "M.2 散熱及風道"],
    [
        "NVMe SMART > Composite Temperature",
        "M.2 thermal contact and airflow"
    ]
);
notes!(
    MEDIA,
    ["媒體錯誤累積", "控制器內部錯誤"],
    ["Accumulated media errors", "Internal controller fault"],
    ["NVMe SMART > Media Errors", "NVMe Error Information Log"],
    ["NVMe SMART > Media Errors", "NVMe Error Information Log"]
);
notes!(
    BACKUP,
    ["揮發性快取備援裝置故障", "備援電源異常"],
    ["Volatile cache backup failure", "Backup power fault"],
    ["NVMe SMART > Critical Warning", "廠商斷電保護狀態"],
    [
        "NVMe SMART > Critical Warning",
        "Vendor power-loss protection status"
    ]
);
notes!(
    LIMIT,
    ["板卡功率限制", "驅動時脈策略"],
    ["Board power limit", "Driver clock policy"],
    ["GPU 功率及上限", "NVML 的時脈事件遮罩"],
    ["GPU power and limit", "NVML clock event mask"]
);
notes!(
    THERMAL,
    ["GPU 或顯存溫度超限", "冷卻不足"],
    ["GPU or memory temperature limit", "Insufficient cooling"],
    ["GPU 核心、熱點及顯存溫度", "風扇轉速與散熱器"],
    [
        "GPU core, hotspot and memory temperatures",
        "Fan speed and cooler"
    ]
);
notes!(
    BRAKE,
    ["外部功率限制訊號", "平台供電負載限制"],
    ["External power brake signal", "Platform power constraint"],
    ["GPU 功率與平台電源狀態", "PSU 及顯卡供電接頭"],
    [
        "GPU power and platform status",
        "PSU and GPU power connectors"
    ]
);
notes!(
    UNKNOWN,
    ["版本差異", "保留欄位或未列出的子碼"],
    ["Version difference", "Reserved field or unlisted subtype"],
    ["原始事件與數值", "來源規格版本"],
    ["Raw event and value", "Source specification revision"]
);
notes!(
    LOST,
    ["突然斷電", "硬體重設", "系統鎖死且未寫入傾印"],
    [
        "Sudden power loss",
        "Hardware reset",
        "Hang without a completed dump"
    ],
    [
        "系統記錄 > 6008 及 volmgr",
        "PSU 24-pin、CPU 及 GPU 供電接頭",
        "重設按鈕"
    ],
    [
        "System log > 6008 and volmgr",
        "PSU 24-pin, CPU and GPU power connectors",
        "Reset switch"
    ]
);
notes!(
    BUTTON,
    ["系統無回應後長按電源鍵", "人工強制關機"],
    [
        "Long power-button press after a hang",
        "Manual forced shutdown"
    ],
    ["機箱電源按鈕", "關機前的 Display、WHEA 及 disk 事件"],
    [
        "Chassis power switch",
        "Display, WHEA and disk events before shutdown"
    ]
);
notes!(
    BLUE,
    ["核心驅動停止錯誤", "硬件例外觸發藍畫面"],
    [
        "Kernel driver stop error",
        "Hardware exception causing a stop"
    ],
    [
        "Minidump 的 BugCheck 及四個參數",
        "系統記錄 > BugCheck 1001"
    ],
    [
        "Minidump BugCheck and four parameters",
        "System log > BugCheck 1001"
    ]
);
notes!(
    SLEEP,
    ["睡眠轉換期間裝置停滯", "待命期間供電中斷"],
    [
        "Stalled device during sleep transition",
        "Standby power interruption"
    ],
    [
        "Kernel-Power 42 / 107 / 506 / 507",
        "Power-Troubleshooter 1 的喚醒來源"
    ],
    [
        "Kernel-Power 42 / 107 / 506 / 507",
        "Power-Troubleshooter 1 wake source"
    ]
);
notes!(
    MCA,
    [
        "CPU 核心或快取錯誤",
        "超頻或供電電壓不穩",
        "記憶體控制器錯誤"
    ],
    [
        "CPU core or cache error",
        "Unstable overclock or supply voltage",
        "Memory controller error"
    ],
    [
        "Minidump > !errrec P2 的 MCA Bank",
        "BIOS > CPU 倍頻與電壓",
        "WHEA-Logger 的 APIC ID"
    ],
    [
        "Minidump > !errrec P2 MCA bank",
        "BIOS > CPU ratio and voltage",
        "WHEA-Logger APIC ID"
    ]
);
notes!(
    BUS,
    ["PCIe 裝置錯誤", "插槽接觸不良或延長線訊號衰減"],
    ["PCIe endpoint fault", "Slot contact or riser signal loss"],
    [
        "Minidump > !errrec P2 的 PCIe 區段",
        "PCIe 裝置、插槽與延長線",
        "協商鏈路速率"
    ],
    [
        "Minidump > !errrec P2 PCIe section",
        "PCIe endpoint, slot and riser",
        "Negotiated link rate"
    ]
);
notes!(
    GENERIC,
    ["平台硬件錯誤", "韌體彙報的裝置錯誤"],
    ["Platform hardware fault", "Firmware-reported device error"],
    ["Minidump > !errrec P2 的區段類型", "WHEA-Logger 原始記錄"],
    [
        "Minidump > !errrec P2 section type",
        "Raw WHEA-Logger event"
    ]
);
notes!(
    BOOTERR,
    ["韌體保留的硬件錯誤記錄", "開機階段硬件異常"],
    [
        "Firmware-preserved hardware error",
        "Hardware fault during startup"
    ],
    ["Minidump > !errrec P2 的 BOOT 記錄", "UEFI 硬件事件記錄"],
    [
        "Minidump > !errrec P2 BOOT record",
        "UEFI hardware event log"
    ]
);

pub(super) const FLAGS: &[Entry] = &[
    row!(
        NvmeCriticalWarning,
        "NVMe CriticalWarning",
        "CriticalWarning",
        "NVMe / SMART",
        true,
        Some("P1=CriticalWarning"),
        "目前控制器健康警告位元遮罩",
        "Current controller health warning bitmask",
        ACTIVITY
    ),
    row!(
        NvmeCriticalWarning,
        "NVMe OK",
        "CriticalWarning = 0",
        "NVMe / SMART",
        true,
        None,
        "控制器未設定警告位元",
        "No controller warning bit is set",
        ACTIVITY
    ),
    row!(
        NvmeCriticalWarning,
        "NVMe Unknown",
        "CriticalWarning reserved",
        "NVMe / SMART",
        false,
        None,
        "包含未列出的警告位元",
        "Unlisted warning bits are set",
        UNKNOWN
    ),
];

pub(super) const NVML_FLAGS: &[Entry] = &[
    row!(
        NvmlThrottle,
        "NVML ThrottleReasons",
        "nvmlDeviceGetCurrentClocksEventReasons",
        "NVML / Clock",
        true,
        Some("P1=ThrottleReasons"),
        "目前影響 GPU 時脈的事件遮罩",
        "Current GPU clock event bitmask",
        ACTIVITY
    ),
    row!(
        NvmlThrottle,
        "NVML None",
        "nvmlClocksEventReasonNone",
        "NVML / Clock",
        true,
        None,
        "目前沒有時脈限制事件",
        "No active clock event",
        ACTIVITY
    ),
    row!(
        NvmlThrottle,
        "NVML Unknown",
        "NVML reserved",
        "NVML / Clock",
        false,
        None,
        "包含未列出的時脈事件位元",
        "Unlisted clock event bits are set",
        UNKNOWN
    ),
];

pub(super) const NVME: &[Entry] = &[
    row!(
        NvmeCriticalWarning,
        "NVMe bit 0",
        "AvailableSpaceLow",
        "NVMe / SMART",
        false,
        None,
        "可用備援空間低於門檻",
        "Available spare capacity is below threshold",
        SPARE
    ),
    row!(
        NvmeCriticalWarning,
        "NVMe bit 1",
        "TemperatureThreshold",
        "NVMe / SMART",
        false,
        None,
        "控制器溫度觸發上限或下限警告",
        "Controller temperature crossed an upper or lower threshold",
        HEAT
    ),
    row!(
        NvmeCriticalWarning,
        "NVMe bit 2",
        "ReliabilityDegraded",
        "NVMe / SMART",
        false,
        None,
        "媒體或控制器內部錯誤令可靠性下降",
        "Media or internal errors degraded subsystem reliability",
        MEDIA
    ),
    row!(
        NvmeCriticalWarning,
        "NVMe bit 3",
        "ReadOnly",
        "NVMe / SMART",
        false,
        None,
        "媒體已進入唯讀模式",
        "Media has entered read-only mode",
        MEDIA
    ),
    row!(
        NvmeCriticalWarning,
        "NVMe bit 4",
        "VolatileMemoryBackupDeviceFailed",
        "NVMe / SMART",
        false,
        None,
        "揮發性記憶體備援裝置故障",
        "Volatile memory backup device failed",
        BACKUP
    ),
];

pub(super) const NVML: &[Entry] = &[
    row!(
        NvmlThrottle,
        "NVML bit 0",
        "nvmlClocksEventReasonGpuIdle",
        "NVML / Clock",
        true,
        None,
        "GPU 閒置降頻",
        "GPU idle clocks",
        ACTIVITY
    ),
    row!(
        NvmlThrottle,
        "NVML bit 1",
        "nvmlClocksEventReasonApplicationsClocksSetting",
        "NVML / Clock",
        true,
        None,
        "應用程式時脈設定限制頻率",
        "Application clock setting limits frequency",
        ACTIVITY
    ),
    row!(
        NvmlThrottle,
        "NVML bit 2",
        "nvmlClocksEventReasonSwPowerCap",
        "NVML / Power",
        false,
        None,
        "軟體功率上限限制時脈",
        "Software power cap limits clocks",
        LIMIT
    ),
    row!(
        NvmlThrottle,
        "NVML bit 3",
        "nvmlClocksThrottleReasonHwSlowdown",
        "NVML / Hardware",
        false,
        None,
        "硬件觸發降頻，需核對溫度與電源旗標",
        "Hardware slowdown reported with thermal or power context",
        LIMIT
    ),
    row!(
        NvmlThrottle,
        "NVML bit 4",
        "nvmlClocksEventReasonSyncBoost",
        "NVML / Clock",
        true,
        None,
        "同步加速群組限制時脈",
        "Sync Boost group limits clocks",
        ACTIVITY
    ),
    row!(
        NvmlThrottle,
        "NVML bit 5",
        "nvmlClocksEventReasonSwThermalSlowdown",
        "NVML / Thermal",
        false,
        None,
        "軟體溫控策略降低時脈",
        "Software thermal control reduced clocks",
        THERMAL
    ),
    row!(
        NvmlThrottle,
        "NVML bit 6",
        "nvmlClocksThrottleReasonHwThermalSlowdown",
        "NVML / Thermal",
        false,
        None,
        "硬件溫控觸發降頻",
        "Hardware thermal slowdown active",
        THERMAL
    ),
    row!(
        NvmlThrottle,
        "NVML bit 7",
        "nvmlClocksThrottleReasonHwPowerBrakeSlowdown",
        "NVML / Power",
        false,
        None,
        "外部電源限制訊號觸發硬件降頻",
        "External power brake triggered hardware slowdown",
        BRAKE
    ),
    row!(
        NvmlThrottle,
        "NVML bit 8",
        "nvmlClocksEventReasonDisplayClockSetting",
        "NVML / Clock",
        true,
        None,
        "顯示時脈設定限制頻率",
        "Display clock setting limits frequency",
        ACTIVITY
    ),
    row!(
        NvmlThrottle,
        "NVML bit 9",
        "nvmlClocksEventReasonBoardLimit",
        "NVML / Policy",
        false,
        None,
        "板卡策略限制頻率",
        "Board limit policy restricts clocks",
        LIMIT
    ),
    row!(
        NvmlThrottle,
        "NVML bit 10",
        "nvmlClocksEventReasonReliability",
        "NVML / Policy",
        false,
        None,
        "可靠性策略限制頻率",
        "Reliability policy restricts clocks",
        LIMIT
    ),
];

pub(super) const BOOT: &[Entry] = &[
    row!(
        BootType,
        "BootType 0x0",
        "ColdBoot",
        "Kernel-Boot / 27",
        true,
        None,
        "完整開機",
        "Cold boot",
        ACTIVITY
    ),
    row!(
        BootType,
        "BootType 0x1",
        "FastStartup",
        "Kernel-Boot / 27",
        true,
        None,
        "快速啟動",
        "Fast startup",
        ACTIVITY
    ),
    row!(
        BootType,
        "BootType 0x2",
        "HibernateResume",
        "Kernel-Boot / 27",
        true,
        None,
        "從休眠恢復",
        "Resume from hibernation",
        ACTIVITY
    ),
    row!(
        BootType,
        "BootType unknown",
        "Unknown",
        "Kernel-Boot / 27",
        false,
        None,
        "未列出的啟動模式",
        "Unlisted boot mode",
        UNKNOWN
    ),
];

pub(super) const POWER: &[Entry] = &[
    row!(
        EventLog,
        "KP41 Loss",
        "SuddenPowerLoss",
        "Power / KP41",
        false,
        None,
        "停止碼及電源鍵時間均為零，未正常關機，供電中斷未獲證實",
        "Unclean shutdown with zero stop code and button timestamp. Power loss is unconfirmed",
        LOST
    ),
    row!(
        EventLog,
        "KP41 Button",
        "ForcedPowerOff",
        "Power / KP41",
        false,
        None,
        "停止碼為零，電源鍵時間非零，符合長按強制關機",
        "Nonzero power-button timestamp and zero stop code match forced shutdown",
        BUTTON
    ),
    row!(
        EventLog,
        "KP41 Bugcheck",
        "BSOD",
        "Kernel / KP41",
        false,
        None,
        "停止碼非零，前次工作階段因核心錯誤停止",
        "Nonzero bug check code recorded for the prior session",
        BLUE
    ),
    row!(
        EventLog,
        "KP41 Sleep",
        "SleepInProgress",
        "Power / KP41",
        false,
        None,
        "事件標示睡眠轉換正在進行",
        "Sleep transition flag set at shutdown",
        SLEEP
    ),
];

pub(super) const WHEA: &[Entry] = &[
    row!(
        BugCheck,
        "0x124 P1=0x0",
        "Machine Check",
        "CPU / MCA",
        false,
        None,
        "機器檢查例外，P3 及 P4 為 MCi_STATUS 的高低位",
        "Machine check exception with MCi_STATUS in P3 and P4",
        MCA
    ),
    row!(
        BugCheck,
        "0x124 P1=0x4",
        "PCI Express",
        "Hardware / PCIe",
        false,
        None,
        "不可更正的 PCI Express 錯誤",
        "Uncorrectable PCI Express error",
        BUS
    ),
    row!(
        BugCheck,
        "0x124 P1=0x5",
        "Generic",
        "Hardware / Platform",
        false,
        None,
        "一般硬件錯誤來源",
        "Generic hardware error source",
        GENERIC
    ),
    row!(
        BugCheck,
        "0x124 P1=0x7",
        "BOOT",
        "Hardware / Boot",
        false,
        None,
        "開機錯誤來源",
        "Boot error source",
        BOOTERR
    ),
    row!(
        BugCheck,
        "0x124 P1 other",
        "Other source",
        "Hardware / WHEA",
        false,
        None,
        "其他 WHEA 來源，詳見 P2 記錄",
        "Other WHEA source identified by the record at P2",
        GENERIC
    ),
];

pub(super) const PLANNED: &[Entry] = &[
    row!(
        ShutdownReason,
        "Shutdown Unplanned",
        "Unplanned",
        "Shutdown / Flag",
        true,
        None,
        "未設定計劃性旗標",
        "Planned flag clear",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown Planned",
        "SHTDN_REASON_FLAG_PLANNED",
        "Shutdown / Flag",
        true,
        None,
        "已設定計劃性旗標",
        "Planned flag set",
        ACTIVITY
    ),
];

pub(super) const MAJOR: &[Entry] = &[
    row!(
        ShutdownReason,
        "Shutdown MAJOR 0",
        "SHTDN_REASON_MAJOR_OTHER",
        "Shutdown / MAJOR",
        true,
        None,
        "其他",
        "Other",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MAJOR 1",
        "SHTDN_REASON_MAJOR_HARDWARE",
        "Shutdown / MAJOR",
        true,
        None,
        "硬件",
        "Hardware",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MAJOR 2",
        "SHTDN_REASON_MAJOR_OPERATINGSYSTEM",
        "Shutdown / MAJOR",
        true,
        None,
        "作業系統",
        "Operating system",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MAJOR 3",
        "SHTDN_REASON_MAJOR_SOFTWARE",
        "Shutdown / MAJOR",
        true,
        None,
        "軟體",
        "Software",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MAJOR 4",
        "SHTDN_REASON_MAJOR_APPLICATION",
        "Shutdown / MAJOR",
        true,
        None,
        "應用程式",
        "Application",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MAJOR 5",
        "SHTDN_REASON_MAJOR_SYSTEM",
        "Shutdown / MAJOR",
        true,
        None,
        "系統",
        "System",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MAJOR 6",
        "SHTDN_REASON_MAJOR_POWER",
        "Shutdown / MAJOR",
        true,
        None,
        "電源",
        "Power",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MAJOR 7",
        "SHTDN_REASON_MAJOR_LEGACY_API",
        "Shutdown / MAJOR",
        true,
        None,
        "舊版關機介面",
        "Legacy shutdown API",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MAJOR ?",
        "Unknown",
        "Shutdown / MAJOR",
        true,
        None,
        "未列出的主因",
        "Unlisted reason",
        ACTIVITY
    ),
];

pub(super) const MINOR: &[Entry] = &[
    row!(
        ShutdownReason,
        "Shutdown MINOR 0",
        "SHTDN_REASON_MINOR_OTHER",
        "Shutdown / MINOR",
        true,
        None,
        "其他",
        "Other",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 1",
        "SHTDN_REASON_MINOR_MAINTENANCE",
        "Shutdown / MINOR",
        true,
        None,
        "維護",
        "Maintenance",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 2",
        "SHTDN_REASON_MINOR_INSTALLATION",
        "Shutdown / MINOR",
        true,
        None,
        "安裝",
        "Installation",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 3",
        "SHTDN_REASON_MINOR_UPGRADE",
        "Shutdown / MINOR",
        true,
        None,
        "升級",
        "Upgrade",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 4",
        "SHTDN_REASON_MINOR_RECONFIG",
        "Shutdown / MINOR",
        true,
        None,
        "重新設定",
        "Reconfiguration",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 5",
        "SHTDN_REASON_MINOR_HUNG",
        "Shutdown / MINOR",
        true,
        None,
        "無回應",
        "Unresponsive",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 6",
        "SHTDN_REASON_MINOR_UNSTABLE",
        "Shutdown / MINOR",
        true,
        None,
        "不穩定",
        "Unstable",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 7",
        "SHTDN_REASON_MINOR_DISK",
        "Shutdown / MINOR",
        true,
        None,
        "磁碟",
        "Disk",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 8",
        "SHTDN_REASON_MINOR_PROCESSOR",
        "Shutdown / MINOR",
        true,
        None,
        "處理器",
        "Processor",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 9",
        "SHTDN_REASON_MINOR_NETWORKCARD",
        "Shutdown / MINOR",
        true,
        None,
        "網絡卡",
        "Network adapter",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0xA",
        "SHTDN_REASON_MINOR_POWER_SUPPLY",
        "Shutdown / MINOR",
        true,
        None,
        "電源供應器",
        "Power supply",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0xB",
        "SHTDN_REASON_MINOR_CORDUNPLUGGED",
        "Shutdown / MINOR",
        true,
        None,
        "電源線移除",
        "Power cable disconnected",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0xC",
        "SHTDN_REASON_MINOR_ENVIRONMENT",
        "Shutdown / MINOR",
        true,
        None,
        "環境",
        "Environment",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0xD",
        "SHTDN_REASON_MINOR_HARDWARE_DRIVER",
        "Shutdown / MINOR",
        true,
        None,
        "硬件驅動",
        "Hardware driver",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0xE",
        "SHTDN_REASON_MINOR_OTHERDRIVER",
        "Shutdown / MINOR",
        true,
        None,
        "其他驅動",
        "Other driver",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0xF",
        "SHTDN_REASON_MINOR_BLUESCREEN",
        "Shutdown / MINOR",
        true,
        None,
        "藍畫面",
        "Stop error",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x10",
        "SHTDN_REASON_MINOR_SERVICEPACK",
        "Shutdown / MINOR",
        true,
        None,
        "服務套件",
        "Service pack",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x11",
        "SHTDN_REASON_MINOR_HOTFIX",
        "Shutdown / MINOR",
        true,
        None,
        "熱修正",
        "Hotfix",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x12",
        "SHTDN_REASON_MINOR_SECURITYFIX",
        "Shutdown / MINOR",
        true,
        None,
        "安全性修正",
        "Security fix",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x13",
        "SHTDN_REASON_MINOR_SECURITY",
        "Shutdown / MINOR",
        true,
        None,
        "安全性",
        "Security",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x14",
        "SHTDN_REASON_MINOR_NETWORK_CONNECTIVITY",
        "Shutdown / MINOR",
        true,
        None,
        "網絡連線",
        "Network connectivity",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x15",
        "SHTDN_REASON_MINOR_WMI",
        "Shutdown / MINOR",
        true,
        None,
        "管理介面",
        "WMI",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x16",
        "SHTDN_REASON_MINOR_SERVICEPACK_UNINSTALL",
        "Shutdown / MINOR",
        true,
        None,
        "移除服務套件",
        "Service pack removal",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x17",
        "SHTDN_REASON_MINOR_HOTFIX_UNINSTALL",
        "Shutdown / MINOR",
        true,
        None,
        "移除熱修正",
        "Hotfix removal",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x18",
        "SHTDN_REASON_MINOR_SECURITYFIX_UNINSTALL",
        "Shutdown / MINOR",
        true,
        None,
        "移除安全性修正",
        "Security fix removal",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x19",
        "SHTDN_REASON_MINOR_MMC",
        "Shutdown / MINOR",
        true,
        None,
        "管理主控台",
        "MMC",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x1A",
        "SHTDN_REASON_MINOR_SYSTEMRESTORE",
        "Shutdown / MINOR",
        true,
        None,
        "系統還原",
        "System Restore",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x20",
        "SHTDN_REASON_MINOR_TERMSRV",
        "Shutdown / MINOR",
        true,
        None,
        "終端服務",
        "Remote Desktop Services",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x21",
        "SHTDN_REASON_MINOR_DC_PROMOTION",
        "Shutdown / MINOR",
        true,
        None,
        "網域控制站升級",
        "Domain controller promotion",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0x22",
        "SHTDN_REASON_MINOR_DC_DEMOTION",
        "Shutdown / MINOR",
        true,
        None,
        "網域控制站降級",
        "Domain controller demotion",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR 0xFF",
        "SHTDN_REASON_MINOR_NONE",
        "Shutdown / MINOR",
        true,
        None,
        "未指定",
        "None",
        ACTIVITY
    ),
    row!(
        ShutdownReason,
        "Shutdown MINOR ?",
        "Unknown",
        "Shutdown / MINOR",
        true,
        None,
        "未列出的次因",
        "Unlisted reason",
        ACTIVITY
    ),
];
