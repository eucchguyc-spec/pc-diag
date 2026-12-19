# 離線代碼字典

繁中及英文共用 212 個索引項目，包括 45 個停止碼、11 個 NTSTATUS、7 個 LiveKernelEvent、21 個裝置問題碼、6 個 Vanguard 錯誤碼、44 個事件項目，以及 78 個狀態和參數項目。資料編譯進程式，執行時無需連線。以下連結供人工覆核。

## 數值與查詢

| 輸入 | 解讀 |
| --- | --- |
| `141`、`0x141`、`LKE 141` | 十六進位 LiveKernelEvent 0x141 |
| `0xC0000365`、`3221226341` | STATUS_FAILED_DRIVER_ENTRY，該次驅動初始化失敗 |
| `Kernel-PnP 219`、`UMDF 10118` | 原始載入警告與服務控制管理員重試通知。參閱 [Microsoft KB 974720](https://learn.microsoft.com/en-us/troubleshoot/windows-client/setup-upgrade-and-drivers/event-id-219-when-device-plugged-in-windows-system) |
| `116`、`0x00000116`、`VIDEO_TDR_FAILURE` | 十六進位停止碼 0x116 |
| `43`、`CM_PROB 43`、`CM_PROB 0x2B` | 裝置管理員第 43 號問題 |
| `24` | 同時列出裝置問題 24 和停止碼 0x24。指定 `CM_PROB 24` 或 `0x24` 可分開查詢 |
| `WindowsUpdateClient 43` | 指定事件提供者與十進位 ID |
| `KP41`、`Kernel-Power 41` | 異常重新啟動事件 |
| `VAN: RESTRICTION: 5`、`van restriction 5` | 記憶體完整性驗證限制。單獨輸入 `5` 或 `VAN 5` 不會配對此項。 |

CLI 的 `--p1` 至 `--p4` 一律使用十六進位。原始事件中的 `BugcheckCode` 預設為十進位，例如 292 對應 0x124。命名欄位支援 `0x` 前綴。缺失或格式錯誤的欄位不會補零。

```powershell
diag-cli lookup KP41 --p1 124 --p2 0 --p3 0
diag-cli lookup 0x124 --p1 4 --english
diag-cli lookup 0x116 --p3 0xFFFFFFFFC000009A
diag-cli lookup "User32 1074" --p1 0x80020003
diag-cli lookup "Kernel-Boot 27" --p1 1
diag-cli lookup NVMe --p1 0x0A --format json
diag-cli lookup NVML --p1 0x44
diag-cli lookup "VAN: RESTRICTION: 5"
diag-cli lookup "VAN: INCOMPATIBLE SOFTWARE"
```

## 解碼依據與限制

- 停止碼、即時傾印、NTSTATUS 和裝置碼分別按 Microsoft 的[停止碼表](https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/bug-check-code-reference2)、[核心即時傾印表](https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/kernel-live-dump-code-reference)、[NTSTATUS 表](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-erref/596a1078-e883-4972-9bbc-49e60bebca55)和[裝置管理員問題碼](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/device-manager-error-messages)分類。
- [0x116](https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/bug-check-0x116---video-tdr-failure) 的 P3 可記錄最後失敗的 NTSTATUS，P4 為內部資料，無法用作逾時秒數。[0x124](https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/bug-check-0x124---whea-uncorrectable-error) 按 P1 區分機器檢查、PCIe、一般硬件與 BOOT 來源。定位元件須核對 P2 指向的 WHEA 記錄。
- [Kernel-Power 41](https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/event-id-41-restart) 表示上次關機未正常完成。停止碼和電源鍵時間同為零時，供電中斷、硬件重設、無法寫入傾印均須保留。非零停止碼優先，睡眠旗標另列。關機要求按 [Windows 關機原因碼](https://learn.microsoft.com/en-us/windows/win32/shutdown/system-shutdown-reason-codes)分拆計劃旗標、主要及次要原因。
- [NVMe 健康記錄](https://learn.microsoft.com/en-us/windows/win32/api/nvme/ns-nvme-nvme_health_info_log)解讀位元 0–4。NVIDIA 對照[舊版節流旗標](https://docs.nvidia.com/deploy/archive/R510/nvml-api/group__nvmlClocksThrottleReasons.html)、[時脈事件旗標](https://docs.nvidia.com/deploy/nvml-api/620/api/group__nvmlClocksEventReasons.html)及 [nvml.h](https://github.com/NVIDIA/go-nvml/blob/main/pkg/nvml/nvml.h) 解讀位元 0–10。未知位元獨立標示。GPU 閒置降頻屬正常活動。
- Riot 的 [VAN9001](https://support.riotgames.com/en-us/riot/client/error-van-9001) 和 [VAN9003](https://support.riotgames.com/en-us/riot/client/error-van-9003/) 分別指向 TPM 2.0 和安全開機。[VAN9005](https://support.riotgames.com/zh-tw/riot/client/error-van-9005/) 涉及 VBS 所需的 TPM 2.0 和 UEFI 環境。單一 HVCI 讀值不足以判定。
- [VAN: RESTRICTION: 5](https://support.riotgames.com/zh-tw/riot/penalties/error-van-restriction-5/) 涉及記憶體完整性（HVCI）運行驗證。[核對方法](https://support.riotgames.com/zh-tw/riot/support-tools/enable-memory-integrity/)包括確認 VBS 運行狀態，以及執行中的服務是否列出 HVCI。VBS 可在 HVCI 關閉時繼續運行。
- [限制條件](https://support.riotgames.com/zh-tw/riot/penalties/error-van-restriction/)可能因帳號而異。選用 [Vanguard Pre-Check](https://support.riotgames.com/zh-tw/riot/support-tools/vanguard-pre-check/) 時須同時滿足 VBS 和 HVCI 等要求。本機就緒檢查無法預測遊戲實際回傳的錯誤碼。
- [VAN1067](https://support.riotgames.com/en-us/riot/performance/error-van-1067) 涉及 Vanguard 啟動或系統連線檢查，[VAN -81](https://support-valorant.riotgames.com/hc/en-us/articles/360045619633-Error-Codes-in-VALORANT) 涉及必要服務啟動失敗。
