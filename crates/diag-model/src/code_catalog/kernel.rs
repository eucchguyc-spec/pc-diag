use super::*;

notes!(
    IRQL,
    ["驅動程式在高 IRQL 存取分頁記憶體", "無效指標"],
    ["Pageable access at elevated IRQL", "Invalid pointer"],
    ["Minidump 的 IRQL 與故障指令", "呼叫堆疊的驅動模組"],
    [
        "Minidump IRQL and faulting instruction",
        "Driver modules on the stack"
    ]
);
notes!(
    THREAD,
    ["核心驅動例外", "回呼狀態損毀"],
    ["Kernel driver exception", "Corrupt callback state"],
    ["Minidump 的例外記錄及堆疊", "近期安裝的驅動版本"],
    [
        "Minidump exception record and stack",
        "Recent driver versions"
    ]
);
notes!(
    MEM,
    ["DIMM 時序不穩", "核心驅動越界寫入"],
    ["Unstable DIMM timings", "Out-of-bounds kernel write"],
    [
        "Minidump 的記憶體管理子碼",
        "BIOS 記憶體頻率與時序",
        "DIMM 插槽配對"
    ],
    [
        "Dump memory management subtype",
        "Firmware memory clocks and timings",
        "DIMM slot pairing"
    ]
);
notes!(
    POOL,
    ["重複釋放記憶體", "驅動緩衝區越界"],
    ["Double free", "Driver buffer overrun"],
    ["Minidump 的 Pool Tag", "故障位址及配置堆疊"],
    ["Dump pool tag", "Fault address and allocation stack"]
);
notes!(
    FS,
    ["檔案系統中繼資料損毀", "儲存篩選驅動異常"],
    ["Corrupt file system metadata", "Storage filter failure"],
    [
        "事件檢視器 > 系統 > NTFS / disk",
        "磁碟 SMART 及檔案系統篩選器"
    ],
    [
        "Event Viewer > System > NTFS / disk",
        "Drive SMART and file system filters"
    ]
);
notes!(
    IO,
    ["分頁檔所在磁碟讀取失敗", "儲存鏈路重設"],
    ["Paging device read failure", "Storage link reset"],
    [
        "Minidump 的 I/O 狀態",
        "分頁檔所在磁碟 SMART",
        "系統記錄 > disk / stornvme"
    ],
    [
        "Dump I/O status",
        "SMART of paging drive",
        "System log > disk / stornvme"
    ]
);
notes!(
    BOOT_IO,
    ["開機儲存控制器模式改變", "系統磁碟離線", "開機驅動缺失"],
    [
        "Changed boot controller mode",
        "Offline system drive",
        "Missing boot driver"
    ],
    ["UEFI 儲存控制器及開機順序", "Windows 系統卷與控制器驅動"],
    [
        "UEFI storage controller and boot order",
        "Windows volume and controller driver"
    ]
);
notes!(
    CONFIG,
    ["登錄區損毀", "系統磁碟 I/O 異常"],
    ["Damaged registry hive", "System drive I/O error"],
    [
        "Minidump 的狀態碼",
        "系統記錄 > disk / NTFS",
        "開機設定資料"
    ],
    [
        "Dump status code",
        "System log > disk / NTFS",
        "Boot configuration data"
    ]
);
notes!(
    IRP,
    ["驅動篩選鏈錯誤", "裝置堆疊狀態失配"],
    ["Driver filter chain error", "Device stack state mismatch"],
    [
        "Minidump 的 IRP 及裝置堆疊",
        "裝置管理員 > 驅動程式詳細資料"
    ],
    [
        "Dump IRP and device stack",
        "Device Manager > Driver Details"
    ]
);
notes!(
    POWER,
    ["電源 IRP 遲滯", "裝置韌體喚醒失敗"],
    ["Stalled power IRP", "Device resume failure"],
    [
        "Minidump 的電源 IRP",
        "裝置管理員 > 電源管理",
        "系統記錄 > Kernel-Power"
    ],
    [
        "Dump power IRP",
        "Device Manager > Power Management",
        "System log > Kernel-Power"
    ]
);
notes!(
    CORE,
    ["處理器時脈或電壓不穩", "處理器散熱不足"],
    ["Unstable CPU clock or voltage", "Insufficient CPU cooling"],
    [
        "系統記錄 > WHEA-Logger",
        "BIOS > CPU 頻率與電壓",
        "CPU 散熱器"
    ],
    [
        "System log > WHEA-Logger",
        "BIOS > CPU clocks and voltages",
        "CPU cooler"
    ]
);
notes!(
    HW,
    ["處理器或記憶體硬件錯誤", "PCIe 裝置或鏈路錯誤"],
    ["CPU or memory hardware error", "PCIe device or link fault"],
    [
        "Minidump 的 WHEA_ERROR_RECORD",
        "系統記錄 > WHEA-Logger 的錯誤來源"
    ],
    [
        "Dump WHEA_ERROR_RECORD",
        "System log > WHEA-Logger error source"
    ]
);
notes!(
    CRITICAL,
    ["關鍵系統映像損毀", "系統磁碟讀取失敗"],
    ["Damaged system image", "System drive read failure"],
    [
        "Minidump 的程序名及結束碼",
        "應用程式記錄 > Application Error",
        "系統磁碟 SMART"
    ],
    [
        "Dump process name and exit status",
        "Application log > Application Error",
        "System drive SMART"
    ]
);
notes!(
    VIDEO,
    ["顯示驅動逾時", "GPU 負載下供電或溫度異常", "顯存不穩"],
    [
        "Display driver timeout",
        "GPU power or thermal instability",
        "Unstable VRAM"
    ],
    [
        "系統記錄 > Display 4101",
        "LiveKernelReports > WATCHDOG",
        "GPU 溫度、功率及 PCIe 鏈路"
    ],
    [
        "System log > Display 4101",
        "LiveKernelReports > WATCHDOG",
        "GPU temperatures, power and PCIe link"
    ]
);
notes!(
    VRAM,
    ["顯存頁面配置異常", "顯示驅動資源釋放異常"],
    [
        "VRAM page allocation fault",
        "Driver resource release fault"
    ],
    [
        "Minidump 的 VidMm 子碼",
        "DXGI 顯存用量及預算",
        "顯示驅動版本"
    ],
    [
        "Dump VidMm subtype",
        "DXGI memory usage and budget",
        "Display driver version"
    ]
);
notes!(
    BLACK,
    ["螢幕連線狀態改變", "顯示驅動停滯"],
    ["Display link change", "Stalled display driver"],
    [
        "LiveKernelReports 的顯示傾印",
        "顯示器連接埠及線材",
        "事件檢視器 > Display"
    ],
    [
        "Display live dump",
        "Monitor port and cable",
        "Event Viewer > Display"
    ]
);
notes!(
    USB,
    ["USB 控制器或韌體回應異常", "連接埠或外接裝置故障"],
    [
        "USB controller or firmware fault",
        "Port or peripheral fault"
    ],
    [
        "裝置管理員 > USB 控制器",
        "Kernel-PnP 裝置執行個體",
        "USB 連接埠及線材"
    ],
    [
        "Device Manager > USB controllers",
        "Kernel-PnP device instance",
        "USB port and cable"
    ]
);
notes!(
    LOCK,
    ["核心資源持有過久", "驅動等待鏈阻塞"],
    ["Long-held kernel resource", "Blocked driver wait chain"],
    ["核心傾印的鎖定擁有者", "等候執行緒堆疊"],
    ["Kernel dump lock owner", "Waiting thread stacks"]
);
notes!(
    ACCESS,
    ["應用程式指標無效", "模組記憶體越界"],
    ["Invalid application pointer", "Module buffer overrun"],
    ["Application Error 的故障模組及位移", "程序傾印的例外位址"],
    [
        "Application Error faulting module and offset",
        "Process dump exception address"
    ]
);
notes!(
    RES,
    ["系統提交量耗盡", "核心集區資源不足"],
    ["Commit limit reached", "Kernel pool exhaustion"],
    [
        "工作管理員 > 記憶體 > 已認可",
        "效能監視器 > Memory > Pool Bytes"
    ],
    [
        "Task Manager > Memory > Committed",
        "Performance Monitor > Memory pool counters"
    ]
);

pub(super) const STOP: &[Entry] = &[
    row!(
        BugCheck,
        "0x00000001",
        "APC_INDEX_MISMATCH",
        "Kernel / APC",
        false,
        None,
        "APC 停用計數在返回使用者模式時不一致",
        "APC disable counts differ on return to user mode",
        THREAD
    ),
    row!(
        BugCheck,
        "0x0000000A",
        "IRQL_NOT_LESS_OR_EQUAL",
        "Kernel / IRQL",
        false,
        Some("P1=Address | P2=IRQL | P3=Access | P4=Instruction"),
        "高 IRQL 存取無效或分頁位址",
        "Invalid or pageable address accessed at elevated IRQL",
        IRQL
    ),
    row!(
        BugCheck,
        "0x00000019",
        "BAD_POOL_HEADER",
        "Kernel / Pool",
        false,
        None,
        "核心集區標頭損毀",
        "Kernel pool header corruption",
        POOL
    ),
    row!(
        BugCheck,
        "0x0000001A",
        "MEMORY_MANAGEMENT",
        "Memory / MM",
        false,
        Some("P1=Subtype"),
        "記憶體管理員偵測到嚴重錯誤",
        "Fatal memory manager inconsistency",
        MEM
    ),
    row!(
        BugCheck,
        "0x0000001E",
        "KMODE_EXCEPTION_NOT_HANDLED",
        "Kernel / Exception",
        false,
        Some("P1=Exception | P2=Address"),
        "核心模式發生未處理例外",
        "Unhandled kernel-mode exception",
        THREAD
    ),
    row!(
        BugCheck,
        "0x00000023",
        "FAT_FILE_SYSTEM",
        "FAT / Storage",
        false,
        None,
        "FAT 檔案系統驅動發生錯誤",
        "Failure in the FAT file system driver",
        FS
    ),
    row!(
        BugCheck,
        "0x00000024",
        "NTFS_FILE_SYSTEM",
        "NTFS / Storage",
        false,
        None,
        "NTFS 檔案系統驅動發生錯誤",
        "Failure in the NTFS file system driver",
        FS
    ),
    row!(
        BugCheck,
        "0x0000002E",
        "DATA_BUS_ERROR",
        "Hardware / Memory",
        false,
        None,
        "資料匯流排回報記憶體奇偶檢查錯誤",
        "Memory parity fault on the data bus",
        MEM
    ),
    row!(
        BugCheck,
        "0x00000034",
        "CACHE_MANAGER",
        "Cache Manager",
        false,
        None,
        "系統快取管理員發生錯誤",
        "System cache manager failure",
        FS
    ),
    row!(
        BugCheck,
        "0x00000035",
        "NO_MORE_IRP_STACK_LOCATIONS",
        "Kernel / I/O",
        false,
        None,
        "IRP 缺少下一層驅動所需的堆疊位置",
        "No IRP stack location remains for the next driver",
        IRP
    ),
    row!(
        BugCheck,
        "0x0000003B",
        "SYSTEM_SERVICE_EXCEPTION",
        "Kernel / System service",
        false,
        Some("P1=Exception | P2=Instruction | P3=Context"),
        "系統服務轉入核心模式期間發生例外",
        "Exception during a system service transition",
        THREAD
    ),
    row!(
        BugCheck,
        "0x00000044",
        "MULTIPLE_IRP_COMPLETE_REQUESTS",
        "Kernel / I/O",
        false,
        None,
        "同一 IRP 收到多次完成要求",
        "An IRP was completed more than once",
        IRP
    ),
    row!(
        BugCheck,
        "0x0000004A",
        "IRQL_GT_ZERO_AT_SYSTEM_SERVICE",
        "Kernel / IRQL",
        false,
        None,
        "系統服務以高於被動層級的 IRQL 返回",
        "System service returned above passive IRQL",
        IRQL
    ),
    row!(
        BugCheck,
        "0x0000004E",
        "PFN_LIST_CORRUPT",
        "Memory / PFN",
        false,
        Some("P1=Subtype"),
        "實體頁框編號清單損毀",
        "Corruption in the page frame number list",
        MEM
    ),
    row!(
        BugCheck,
        "0x00000050",
        "PAGE_FAULT_IN_NONPAGED_AREA",
        "Memory / MM",
        false,
        Some("P1=Address | P2=Access | P3=Instruction | P4=Subtype"),
        "核心參照無效的非分頁記憶體",
        "Invalid nonpaged memory reference",
        MEM
    ),
    row!(
        BugCheck,
        "0x00000051",
        "REGISTRY_ERROR",
        "Configuration Manager",
        false,
        None,
        "登錄管理員發生嚴重錯誤",
        "Fatal registry manager failure",
        CONFIG
    ),
    row!(
        BugCheck,
        "0x00000074",
        "BAD_SYSTEM_CONFIG_INFO",
        "Boot / Configuration",
        false,
        None,
        "系統設定資料無效",
        "Invalid system configuration data",
        CONFIG
    ),
    row!(
        BugCheck,
        "0x00000077",
        "KERNEL_STACK_INPAGE_ERROR",
        "Memory / Paging",
        false,
        None,
        "核心堆疊頁面無法從分頁檔讀回",
        "Kernel stack page could not be read from the paging file",
        IO
    ),
    row!(
        BugCheck,
        "0x0000007A",
        "KERNEL_DATA_INPAGE_ERROR",
        "Memory / Storage",
        false,
        Some("P2=I/O status"),
        "核心資料頁面讀入失敗",
        "Kernel data page could not be read into memory",
        IO
    ),
    row!(
        BugCheck,
        "0x0000007B",
        "INACCESSIBLE_BOOT_DEVICE",
        "Boot / Storage",
        false,
        None,
        "開機程序無法存取系統卷",
        "Windows lost access to the boot volume during startup",
        BOOT_IO
    ),
    row!(
        BugCheck,
        "0x0000007E",
        "SYSTEM_THREAD_EXCEPTION_NOT_HANDLED",
        "Kernel / Thread",
        false,
        Some("P1=Exception | P2=Address | P3=Exception record | P4=Context"),
        "系統執行緒觸發未處理例外",
        "Unhandled exception on a system thread",
        THREAD
    ),
    row!(
        BugCheck,
        "0x0000007F",
        "UNEXPECTED_KERNEL_MODE_TRAP",
        "Kernel / CPU",
        false,
        Some("P1=Trap number"),
        "核心遇到未預期或無法處理的處理器陷阱",
        "Unexpected or unhandled processor trap in kernel mode",
        THREAD
    ),
    row!(
        BugCheck,
        "0x00000080",
        "NMI_HARDWARE_FAILURE",
        "Hardware / NMI",
        false,
        None,
        "系統收到不可遮罩中斷",
        "Nonmaskable interrupt reported to the system",
        HW
    ),
    row!(
        BugCheck,
        "0x0000009C",
        "MACHINE_CHECK_EXCEPTION",
        "Hardware / MCA",
        false,
        None,
        "處理器回報致命機器檢查例外",
        "Processor reported a fatal machine check exception",
        CORE
    ),
    row!(
        BugCheck,
        "0x0000009F",
        "DRIVER_POWER_STATE_FAILURE",
        "Power / PnP",
        false,
        Some("P1=Subtype"),
        "驅動未能完成電源狀態轉換",
        "Driver failed a power state transition",
        POWER
    ),
    row!(
        BugCheck,
        "0x000000BE",
        "ATTEMPTED_WRITE_TO_READONLY_MEMORY",
        "Memory / Protection",
        false,
        None,
        "驅動嘗試寫入唯讀記憶體",
        "Driver attempted a write to read-only memory",
        IRQL
    ),
    row!(
        BugCheck,
        "0x000000C2",
        "BAD_POOL_CALLER",
        "Kernel / Pool",
        false,
        Some("P1=Subtype"),
        "核心集區配置或釋放要求無效",
        "Invalid kernel pool allocation or free request",
        POOL
    ),
    row!(
        BugCheck,
        "0x000000C5",
        "DRIVER_CORRUPTED_EXPOOL",
        "Kernel / Pool",
        false,
        None,
        "驅動在高 IRQL 下參照無效的集區位址",
        "Driver accessed an invalid pool address at elevated IRQL",
        POOL
    ),
    row!(
        BugCheck,
        "0x000000D1",
        "DRIVER_IRQL_NOT_LESS_OR_EQUAL",
        "Driver / IRQL",
        false,
        Some("P1=Address | P2=IRQL | P3=Access | P4=Instruction"),
        "驅動在高 IRQL 下存取無效或分頁位址",
        "Driver accessed invalid or pageable memory at elevated IRQL",
        IRQL
    ),
    row!(
        BugCheck,
        "0x000000D8",
        "DRIVER_USED_EXCESSIVE_PTES",
        "Memory / PTE",
        false,
        None,
        "驅動消耗過多系統頁表項目",
        "Driver exhausted system page table entries",
        RES
    ),
    row!(
        BugCheck,
        "0x000000EA",
        "THREAD_STUCK_IN_DEVICE_DRIVER",
        "Display / Driver",
        false,
        None,
        "驅動執行緒持續等待硬件回應",
        "Device driver thread stalled waiting for hardware",
        VIDEO
    ),
    row!(
        BugCheck,
        "0x000000EF",
        "CRITICAL_PROCESS_DIED",
        "Kernel / Process",
        false,
        Some("P1=Process object | P2=Process or thread"),
        "關鍵系統程序或執行緒終止",
        "Critical system process or thread terminated",
        CRITICAL
    ),
    row!(
        BugCheck,
        "0x000000F4",
        "CRITICAL_OBJECT_TERMINATION",
        "Kernel / Process",
        false,
        Some("P1=Object type | P2=Terminating object"),
        "維持系統運作的物件意外終止",
        "An object essential to system operation terminated",
        CRITICAL
    ),
    row!(
        BugCheck,
        "0x00000101",
        "CLOCK_WATCHDOG_TIMEOUT",
        "CPU / Interrupt",
        false,
        Some("P1=Watchdog interval | P4=Processor index"),
        "指定處理器未在限期內收到時鐘中斷",
        "Expected clock interrupt did not arrive on a processor",
        CORE
    ),
    row!(
        BugCheck,
        "0x0000010E",
        "VIDEO_MEMORY_MANAGEMENT_INTERNAL",
        "VidMm / VRAM",
        false,
        Some("P1=Subtype"),
        "顯示記憶體管理員偵測到內部錯誤",
        "Internal video memory manager error",
        VRAM
    ),
    row!(
        BugCheck,
        "0x00000113",
        "VIDEO_DXGKRNL_FATAL_ERROR",
        "DxgKrnl / Display",
        false,
        Some("P1=Subtype"),
        "DirectX 圖形核心發生致命錯誤",
        "Fatal DirectX graphics kernel failure",
        VIDEO
    ),
    row!(
        BugCheck,
        "0x00000116",
        "VIDEO_TDR_FAILURE",
        "DxgKrnl / Display",
        false,
        Some("P1=TDR context | P2=Driver address | P3=NTSTATUS | P4=Internal context"),
        "顯示逾時後的驅動重設及復原失敗",
        "Display driver recovery failed after a timeout",
        VIDEO
    ),
    row!(
        BugCheck,
        "0x00000119",
        "VIDEO_SCHEDULER_INTERNAL_ERROR",
        "VidSch / GPU",
        false,
        Some("P1=Subtype"),
        "顯示排程器偵測到致命違規",
        "Video scheduler detected a fatal violation",
        VIDEO
    ),
    row!(
        BugCheck,
        "0x00000124",
        "WHEA_UNCORRECTABLE_ERROR",
        "Hardware / WHEA",
        false,
        Some("P1=Source type | P2=WHEA_ERROR_RECORD | P3/P4=MCi_STATUS (MCA)"),
        "Windows 硬件錯誤架構收到致命錯誤記錄",
        "WHEA received a fatal hardware error record",
        HW
    ),
    row!(
        BugCheck,
        "0x00000133",
        "DPC_WATCHDOG_VIOLATION",
        "Kernel / DPC",
        false,
        Some("P1=0 single DPC/ISR, 1 cumulative"),
        "單次 DPC 或高 IRQL 累積執行時間超限",
        "Single DPC or cumulative high-IRQL time exceeded its limit",
        LOCK
    ),
    row!(
        BugCheck,
        "0x00000139",
        "KERNEL_SECURITY_CHECK_FAILURE",
        "Kernel / Integrity",
        false,
        Some("P1=Subtype | P2=Trap frame | P3=Exception record"),
        "核心偵測到受保護資料結構損毀",
        "Kernel detected corruption of a critical data structure",
        POOL
    ),
    row!(
        BugCheck,
        "0x0000013A",
        "KERNEL_MODE_HEAP_CORRUPTION",
        "Kernel / Heap",
        false,
        Some("P1=Subtype | P2=Heap | P3=Address"),
        "核心堆積管理員偵測到結構損毀",
        "Kernel heap manager detected corruption",
        POOL
    ),
    row!(
        BugCheck,
        "0x00000154",
        "UNEXPECTED_STORE_EXCEPTION",
        "Memory / Store",
        false,
        None,
        "核心記憶體存放區收到未預期例外",
        "Unexpected exception in the kernel store component",
        IO
    ),
    row!(
        BugCheck,
        "0x0000019C",
        "WIN32K_POWER_WATCHDOG_TIMEOUT",
        "Win32k / Power",
        false,
        None,
        "顯示電源狀態轉換逾時",
        "Display power transition timed out",
        POWER
    ),
    row!(
        BugCheck,
        "0x000001D8",
        "UCMUCSI_FAILURE",
        "USB-C / UCSI",
        false,
        None,
        "UCSI 類別擴充元件回報致命錯誤",
        "Fatal failure in the UCSI class extension",
        USB
    ),
];

notes!(
    DRIVER_INIT,
    ["驅動初始化條件未滿足", "相依服務尚未就緒"],
    [
        "Driver initialization requirements were not met",
        "A required service was not ready"
    ],
    [
        "系統日誌 > Kernel-PnP 219 的 FailureName 和 Status",
        "裝置管理員 > 裝置狀態"
    ],
    [
        "System log > Kernel-PnP 219 FailureName and Status",
        "Device Manager > Device status"
    ]
);
pub(super) const STATUS: &[Entry] = &[
    row!(
        NtStatus,
        "0xC0000365",
        "STATUS_FAILED_DRIVER_ENTRY",
        "NT / Driver",
        false,
        None,
        "該次驅動初始化呼叫失敗。此狀態碼本身無法判定服務啟動時序或驅動缺陷",
        "The driver initialization call failed. This status alone cannot distinguish service timing from a driver defect",
        DRIVER_INIT
    ),
    row!(
        NtStatus,
        "0xC0000005",
        "STATUS_ACCESS_VIOLATION",
        "NT / Memory",
        false,
        Some("P1=0 read, 1 write, 8 execute | P2=Address"),
        "程序嘗試存取未獲允許的記憶體位址",
        "Memory access violated address protection",
        ACCESS
    ),
    row!(
        NtStatus,
        "0xC0000006",
        "STATUS_IN_PAGE_ERROR",
        "NT / Paging",
        false,
        None,
        "載入所需頁面時發生 I/O 例外",
        "I/O exception during a page-in operation",
        IO
    ),
    row!(
        NtStatus,
        "0xC000000E",
        "STATUS_NO_SUCH_DEVICE",
        "NT / Device",
        false,
        None,
        "要求指向不存在的裝置",
        "The requested device does not exist",
        BOOT_IO
    ),
    row!(
        NtStatus,
        "0xC0000017",
        "STATUS_NO_MEMORY",
        "NT / Memory",
        false,
        None,
        "無足夠虛擬記憶體完成配置",
        "Virtual memory allocation failed",
        RES
    ),
    row!(
        NtStatus,
        "0xC000009A",
        "STATUS_INSUFFICIENT_RESOURCES",
        "NT / Resources",
        false,
        None,
        "可用系統資源不足",
        "Insufficient system resources for the request",
        RES
    ),
    row!(
        NtStatus,
        "0xC000009C",
        "STATUS_DEVICE_DATA_ERROR",
        "NT / Storage",
        false,
        None,
        "裝置回報資料錯誤",
        "Device reported a data error",
        IO
    ),
    row!(
        NtStatus,
        "0xC000009D",
        "STATUS_DEVICE_NOT_CONNECTED",
        "NT / Device",
        false,
        None,
        "要求的裝置未連接",
        "Requested device is disconnected",
        BOOT_IO
    ),
    row!(
        NtStatus,
        "0xC0000185",
        "STATUS_IO_DEVICE_ERROR",
        "NT / Storage",
        false,
        None,
        "裝置回報 I/O 錯誤",
        "Device returned an I/O error",
        IO
    ),
    row!(
        NtStatus,
        "0xC0000374",
        "STATUS_HEAP_CORRUPTION",
        "NT / Heap",
        false,
        None,
        "程序堆積管理員偵測到記憶體損毀",
        "Process heap manager detected corruption",
        ACCESS
    ),
    row!(
        NtStatus,
        "0xC0000409",
        "STATUS_STACK_BUFFER_OVERRUN",
        "NT / Fail Fast",
        false,
        Some("P1=Fast-fail subtype"),
        "程序觸發快速失敗終止，子碼可區分原因",
        "Fast-fail termination with a reason in the exception parameters",
        ACCESS
    ),
];

pub(super) const LIVE: &[Entry] = &[
    row!(
        LiveKernelEvent,
        "LKE 0x141",
        "VIDEO_ENGINE_TIMEOUT_DETECTED",
        "DxgKrnl / Display",
        false,
        Some("P1=TDR context | P2=Driver address | P3=Bucketing key | P4=Internal context"),
        "個別 GPU 引擎在限期內未完成工作，系統擷取即時傾印",
        "GPU engine timeout captured in a live dump",
        VIDEO
    ),
    row!(
        LiveKernelEvent,
        "LKE 0x117",
        "VIDEO_TDR_TIMEOUT_DETECTED",
        "DxgKrnl / Display",
        false,
        None,
        "顯示驅動逾時觸發 TDR 即時傾印",
        "Display timeout captured during TDR",
        VIDEO
    ),
    row!(
        LiveKernelEvent,
        "LKE 0x193",
        "VIDEO_DXGKRNL_LIVEDUMP",
        "DxgKrnl / Display",
        false,
        Some("P1=Reason"),
        "DirectX 圖形核心要求即時傾印",
        "DirectX graphics kernel requested a live dump",
        VIDEO
    ),
    row!(
        LiveKernelEvent,
        "LKE 0x144",
        "BUGCODE_USB3_DRIVER",
        "USB / xHCI",
        false,
        Some("P1=Subtype"),
        "USB 3 驅動堆疊產生診斷傾印",
        "Diagnostic dump from the USB 3 driver stack",
        USB
    ),
    row!(
        LiveKernelEvent,
        "LKE 0x1A8",
        "VIDEO_DXGKRNL_BLACK_SCREEN_LIVEDUMP",
        "DxgKrnl / Display",
        false,
        None,
        "圖形核心因黑畫面診斷要求建立傾印",
        "Graphics kernel dump for black-screen diagnostics",
        BLACK
    ),
    row!(
        LiveKernelEvent,
        "LKE 0x1B8",
        "VIDEO_MINIPORT_BLACK_SCREEN_LIVEDUMP",
        "Display / Miniport",
        false,
        None,
        "顯示迷你連接埠驅動建立黑畫面傾印",
        "Display miniport dump for a black-screen report",
        BLACK
    ),
    row!(
        LiveKernelEvent,
        "LKE 0x1CC",
        "EXRESOURCE_TIMEOUT_LIVEDUMP",
        "Kernel / ERESOURCE",
        false,
        None,
        "核心執行資源等候逾時，觸發即時傾印",
        "Executive resource wait timeout captured in a live dump",
        LOCK
    ),
];
