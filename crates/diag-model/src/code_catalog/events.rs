use super::*;

notes!(
    UNCLEAN,
    [
        "供電中斷或硬體重設",
        "系統停止回應後強制關機",
        "核心停止錯誤"
    ],
    [
        "Power loss or hardware reset",
        "Forced shutdown after a hang",
        "Kernel stop error"
    ],
    [
        "系統記錄 > Kernel-Power 41 及 EventLog 6008",
        "Minidump 的停止碼",
        "電源供應器與主機板供電接頭"
    ],
    [
        "System log > Kernel-Power 41 and EventLog 6008",
        "Minidump stop code",
        "PSU and motherboard power connectors"
    ]
);
notes!(
    UPDATE,
    ["更新套件相依性未滿足", "元件存放區損毀", "系統卷空間不足"],
    [
        "Unmet update prerequisites",
        "Component store corruption",
        "Low system volume space"
    ],
    [
        "Windows Update > 更新歷程",
        "Windows > Logs > CBS > CBS.log",
        "Setup > Servicing"
    ],
    [
        "Windows Update > Update history",
        "Windows > Logs > CBS > CBS.log",
        "Setup > Servicing"
    ]
);
notes!(
    LOAD,
    [
        "UMDF 反射程式早於服務控制管理員啟動",
        "裝置驅動或相依服務未能初始化"
    ],
    [
        "UMDF reflector started before the Service Control Manager",
        "Device driver or dependency failed to initialize"
    ],
    [
        "系統日誌 > Kernel-General 12、UMDF 10118、Kernel-PnP 219",
        "裝置管理員 > 相同執行個體的目前狀態及問題碼"
    ],
    [
        "System log > Kernel-General 12, UMDF 10118, Kernel-PnP 219",
        "Device Manager > Current status and problem code of the same instance"
    ]
);
notes!(
    PNP,
    ["驅動套件不相符", "裝置列舉或啟動失敗"],
    [
        "Driver package mismatch",
        "Device enumeration or start failure"
    ],
    [
        "裝置管理員 > 詳細資料 > 裝置執行個體路徑",
        "Windows > INF > setupapi.dev.log"
    ],
    [
        "Device Manager > Details > Device instance path",
        "Windows > INF > setupapi.dev.log"
    ]
);
notes!(
    DISPLAY,
    ["顯示驅動例外", "GPU 回應逾時", "GPU 供電不穩"],
    [
        "Display driver exception",
        "GPU timeout",
        "Unstable GPU power"
    ],
    [
        "系統記錄 > Display 4101 與顯卡廠商事件",
        "LiveKernelReports > WATCHDOG",
        "GPU 功率及溫度"
    ],
    [
        "System log > Display 4101 and vendor events",
        "LiveKernelReports > WATCHDOG",
        "GPU power and temperature"
    ]
);
notes!(
    PCIE,
    [
        "PCIe 訊號品質下降",
        "端點或上游連線不穩",
        "M.2 Wi-Fi 網卡或 SSD 插槽接觸不良、ASPM 省電狀態切換異常"
    ],
    [
        "Degraded PCIe signal quality",
        "Unstable endpoint or upstream link",
        "Poor M.2 Wi-Fi or SSD contact, or unstable ASPM transitions"
    ],
    [
        "WHEA 記錄的 Bus / Device / Function",
        "PCIe 插槽及延長線",
        "端點協商速率及 ASPM，核對硬件 ID 後再判斷是否涉及網卡或 SSD"
    ],
    [
        "WHEA Bus / Device / Function",
        "PCIe slot and riser",
        "Endpoint link rate and ASPM, after matching the recorded device ID to the adapter or SSD"
    ]
);
notes!(
    CPU,
    ["處理器快取或互連錯誤", "記憶體控制器不穩"],
    [
        "CPU cache or interconnect fault",
        "Memory controller instability"
    ],
    [
        "WHEA 記錄的 APIC ID 及 MCA Bank",
        "BIOS 的 CPU 與記憶體時序"
    ],
    [
        "WHEA APIC ID and MCA bank",
        "CPU and memory timings in BIOS"
    ]
);
notes!(
    LINK,
    ["儲存裝置回應逾時", "控制器或連線重設"],
    ["Storage device timeout", "Controller or link reset"],
    [
        "系統記錄 > 129 / 153 的裝置路徑",
        "控制器驅動及韌體",
        "PCIe 或 SATA 連線"
    ],
    [
        "System events 129 / 153 device path",
        "Controller driver and firmware",
        "PCIe or SATA connection"
    ]
);
notes!(
    SECTOR,
    ["媒體讀取失敗", "磁區重映射異常"],
    ["Media read failure", "Sector remapping error"],
    [
        "事件中的實體磁碟編號及 LBA",
        "SMART 05 / C5 / C6 或 NVMe 媒體錯誤"
    ],
    [
        "Physical drive number and LBA in event",
        "SMART 05 / C5 / C6 or NVMe media errors"
    ]
);
notes!(
    VOLUME,
    ["磁碟區中繼資料損毀", "底層儲存 I/O 失敗"],
    ["Volume metadata corruption", "Underlying storage I/O fault"],
    ["NTFS 記錄的磁碟區識別", "相鄰 disk / stornvme 記錄"],
    ["NTFS volume identifier", "Adjacent disk or stornvme events"]
);
notes!(
    CRASH,
    ["程式未處理例外", "相依模組版本不相容"],
    [
        "Unhandled application exception",
        "Incompatible module version"
    ],
    [
        "應用程式記錄 > 例外碼及故障模組",
        "WER > ReportArchive > Report.wer"
    ],
    [
        "Application log > Exception and faulting module",
        "WER > ReportArchive > Report.wer"
    ]
);
notes!(
    HANG,
    ["主執行緒等待 I/O", "程序內鎖定競爭"],
    ["UI thread blocked on I/O", "Lock contention in the process"],
    [
        "工作管理員 > 詳細資料 > 分析等候鏈結",
        "WER 的 AppHang 報告"
    ],
    [
        "Task Manager > Details > Analyze wait chain",
        "WER AppHang report"
    ]
);

pub(super) const LOG: &[Entry] = &[
    row!(
        EventLog,
        "KP41",
        "Kernel-Power 41",
        "Kernel / Power",
        false,
        Some("P1=BugcheckCode | P2=PowerButtonTimestamp | P3=SleepInProgress"),
        "上次關機程序未完成，本次啟動記錄異常終止",
        "Startup detected an incomplete shutdown of the previous session",
        UNCLEAN
    ),
    row!(
        EventLog,
        "EventLog 6008",
        "EventLog 6008",
        "System / Power",
        false,
        None,
        "事件記錄服務偵測到上次關機異常",
        "Event Log detected an unexpected shutdown of the prior session",
        UNCLEAN
    ),
    row!(
        EventLog,
        "User32 1074",
        "User32 1074",
        "System / Shutdown",
        true,
        Some("P1=ReasonCode"),
        "程序發出關機或重新啟動要求",
        "A process requested shutdown or restart",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-General 12",
        "Kernel-General 12",
        "System / Boot",
        true,
        None,
        "作業系統啟動",
        "Operating system startup",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-General 13",
        "Kernel-General 13",
        "System / Boot",
        true,
        None,
        "作業系統進入關機流程",
        "Operating system shutdown initiated",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-Boot 27",
        "Kernel-Boot 27",
        "System / Boot",
        true,
        Some("P1=BootType"),
        "核心開機記錄包含啟動模式",
        "Kernel boot record identifies the startup mode",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-Power 42",
        "Kernel-Power 42",
        "Power / Sleep",
        true,
        None,
        "系統進入睡眠狀態",
        "System entering sleep",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-Power 107",
        "Kernel-Power 107",
        "Power / Resume",
        true,
        None,
        "系統從睡眠恢復",
        "System resumed from sleep",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-Power 506",
        "Kernel-Power 506",
        "Power / Standby",
        true,
        None,
        "進入新式待命",
        "Modern Standby entry",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-Power 507",
        "Kernel-Power 507",
        "Power / Standby",
        true,
        None,
        "離開新式待命",
        "Modern Standby exit",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Power-Troubleshooter 1",
        "Power-Troubleshooter 1",
        "Power / Wake",
        true,
        None,
        "系統從低電源狀態恢復並記錄喚醒來源",
        "Wake record after a low-power transition",
        ACTIVITY
    ),
    row!(
        EventLog,
        "WindowsUpdateClient 19",
        "WindowsUpdateClient 19",
        "Windows Update",
        true,
        None,
        "更新安裝成功",
        "Update installation succeeded",
        ACTIVITY
    ),
    row!(
        EventLog,
        "WindowsUpdateClient 20",
        "WindowsUpdateClient 20",
        "Windows Update",
        false,
        None,
        "更新安裝失敗，錯誤碼記於 errorCode",
        "Update installation failed with a recorded error code",
        UPDATE
    ),
    row!(
        EventLog,
        "WindowsUpdateClient 43",
        "WindowsUpdateClient 43",
        "Windows Update",
        true,
        None,
        "開始安裝更新",
        "Update installation started",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Servicing 2",
        "Servicing 2",
        "Setup / CBS",
        true,
        None,
        "元件維護記錄套件狀態變更完成",
        "Servicing completed a package state change",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Servicing 4",
        "Servicing 4",
        "Setup / CBS",
        true,
        None,
        "套件狀態變更需要重新啟動",
        "Package state transition requires a restart",
        ACTIVITY
    ),
    row!(
        EventLog,
        "UserPnp 20001",
        "UserPnp 20001",
        "PnP / Driver",
        true,
        None,
        "驅動安裝程序結束，結果見 Status",
        "Driver installation finished with a status value",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-PnP 400",
        "Kernel-PnP 400",
        "PnP / Driver",
        true,
        None,
        "裝置設定記錄包含驅動與執行個體識別",
        "Device configuration record with driver and instance ID",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-PnP 410",
        "Kernel-PnP 410",
        "PnP / Driver",
        true,
        None,
        "裝置已啟動",
        "Device started",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-PnP 219",
        "Kernel-PnP 219",
        "PnP / Driver",
        false,
        None,
        "一次驅動載入失敗。開機時 WUDFRd 若伴隨同執行緒的 10118，可能與啟動時序有關。須核對裝置現況",
        "One driver load attempt failed. WUDFRd with a same-thread 10118 at boot suggests startup timing. Check the current device state",
        LOAD
    ),
    row!(
        EventLog,
        "UMDF 10118",
        "DriverFrameworks-UserMode 10118",
        "UMDF / SCM",
        true,
        None,
        "UMDF 反射程式暫時未能連接服務控制管理員 (SCM)，會重試。此事件未記錄重試結果",
        "The UMDF reflector could not reach the Service Control Manager (SCM) and will retry. The retry outcome is unknown",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Kernel-PnP 411",
        "Kernel-PnP 411",
        "PnP / Driver",
        false,
        None,
        "裝置啟動時發生問題",
        "A problem occurred during device startup",
        PNP
    ),
    row!(
        EventLog,
        "Kernel-PnP 420",
        "Kernel-PnP 420",
        "PnP / Driver",
        true,
        None,
        "裝置執行個體已移除",
        "Device instance removed",
        ACTIVITY
    ),
    row!(
        EventLog,
        "USBHUB3",
        "USBHUB3",
        "USB / Hub",
        true,
        None,
        "USB 集線器提供者記錄連接埠或裝置狀態",
        "USB hub provider recorded port or device state",
        ACTIVITY
    ),
    row!(
        EventLog,
        "SCM 7045",
        "Service Control Manager 7045",
        "SCM / Service",
        true,
        None,
        "系統已安裝新服務或驅動服務",
        "Service or driver service installed",
        ACTIVITY
    ),
    row!(
        EventLog,
        "Display 4101",
        "Display 4101",
        "Display / TDR",
        false,
        None,
        "顯示驅動停止回應後已恢復",
        "Display driver recovered after becoming unresponsive",
        DISPLAY
    ),
    row!(
        EventLog,
        "nvlddmkm 0",
        "nvlddmkm 0",
        "NVIDIA / Display",
        false,
        None,
        "NVIDIA 顯示驅動事件，子碼見原始記錄",
        "NVIDIA display driver event with provider-specific data",
        DISPLAY
    ),
    row!(
        EventLog,
        "nvlddmkm 13",
        "nvlddmkm 13",
        "NVIDIA / Display",
        false,
        None,
        "NVIDIA 驅動記錄事件 13，圖形例外細節見事件資料",
        "NVIDIA event 13 with graphics exception details in event data",
        DISPLAY
    ),
    row!(
        EventLog,
        "nvlddmkm 14",
        "nvlddmkm 14",
        "NVIDIA / Display",
        false,
        None,
        "NVIDIA 驅動記錄事件 14，裝置及子碼見原始資料",
        "NVIDIA event 14 with provider-specific device and subcode",
        DISPLAY
    ),
    row!(
        EventLog,
        "nvlddmkm 153",
        "nvlddmkm 153",
        "NVIDIA / Display",
        false,
        None,
        "NVIDIA 顯示驅動記錄事件 153",
        "Event 153 from the NVIDIA display driver",
        DISPLAY
    ),
    row!(
        EventLog,
        "amdwddmg",
        "amdwddmg",
        "AMD / Display",
        false,
        None,
        "AMD 顯示驅動事件，狀態見事件資料",
        "AMD display driver event with vendor-specific status",
        DISPLAY
    ),
    row!(
        EventLog,
        "WHEA 17",
        "WHEA-Logger 17",
        "WHEA / PCIe",
        false,
        None,
        "已更正的 PCI Express 硬件錯誤",
        "Corrected PCI Express hardware error",
        PCIE
    ),
    row!(
        EventLog,
        "WHEA 18",
        "WHEA-Logger 18",
        "WHEA / Processor",
        false,
        None,
        "處理器元件回報致命硬件錯誤",
        "Fatal hardware error reported by a processor component",
        CPU
    ),
    row!(
        EventLog,
        "WHEA 19",
        "WHEA-Logger 19",
        "WHEA / Processor",
        false,
        None,
        "處理器元件回報已更正硬件錯誤",
        "Corrected hardware error reported by a processor component",
        CPU
    ),
    row!(
        EventLog,
        "stornvme 129",
        "stornvme 129",
        "NVMe / StorPort",
        false,
        None,
        "儲存堆疊向裝置發出重設",
        "Storage stack issued a device reset",
        LINK
    ),
    row!(
        EventLog,
        "storahci 129",
        "storahci 129",
        "SATA / StorPort",
        false,
        None,
        "AHCI 儲存裝置收到重設要求",
        "Reset issued to an AHCI storage device",
        LINK
    ),
    row!(
        EventLog,
        "disk 7",
        "disk 7",
        "Storage / Media",
        false,
        None,
        "磁碟驅動回報損壞區塊",
        "Disk driver reported a bad block",
        SECTOR
    ),
    row!(
        EventLog,
        "disk 11",
        "disk 11",
        "Storage / Controller",
        false,
        None,
        "磁碟驅動偵測到控制器錯誤",
        "Disk driver detected a controller error",
        LINK
    ),
    row!(
        EventLog,
        "disk 51",
        "disk 51",
        "Storage / Paging I/O",
        false,
        None,
        "分頁 I/O 操作發生裝置錯誤",
        "Device error during a paging I/O operation",
        LINK
    ),
    row!(
        EventLog,
        "disk 153",
        "disk 153",
        "Storage / Retry",
        false,
        None,
        "指定邏輯區塊的 I/O 要求已重試",
        "An I/O request was retried at the specified logical block",
        LINK
    ),
    row!(
        EventLog,
        "NTFS 55",
        "NTFS 55",
        "NTFS / Volume",
        false,
        None,
        "檔案系統結構損毀或無法使用",
        "File system structure is corrupt or unusable",
        VOLUME
    ),
    row!(
        EventLog,
        "NTFS 137",
        "NTFS 137",
        "NTFS / Transaction",
        false,
        None,
        "交易資源管理員啟動失敗",
        "Transactional resource manager failed to start",
        VOLUME
    ),
    row!(
        EventLog,
        "AppError 1000",
        "Application Error 1000",
        "Application / Crash",
        false,
        None,
        "程式因例外終止，記錄含故障模組",
        "Application exception terminated the process with a faulting module record",
        CRASH
    ),
    row!(
        EventLog,
        "AppHang 1002",
        "Application Hang 1002",
        "Application / Hang",
        false,
        None,
        "應用程式無回應",
        "Application stopped responding",
        HANG
    ),
];
