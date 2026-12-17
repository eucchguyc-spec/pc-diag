# 裝置與驅動程式

## 查看裝置與異常

在主導覽列選「裝置與驅動」。桌面版預設監聽 Windows 裝置介面變動。關閉「即時熱插拔監聽」會解除訂閱，仍可按「重新掃描」。這些操作只查詢裝置、驅動資料及事件，不會移除硬件、重設連接埠、安裝驅動或啟動 PawnIO。

- **問題裝置**對應 Windows PnP 目前回報的問題碼。Code 22 單列為已停用。讀不到狀態時顯示未知，避免將權限不足或枚舉中途拔除當成故障。
- **USB 異常／斷連**顯示有描述元問題、已確認降速、關聯錯誤或斷連風暴的裝置，並保留近期風暴的記錄。單一 USB 實物可對應多個 PnP 功能，總數按裝置節點計算。
- **漏裝驅動**只按 Code 28 計算。沒有 .sys 路徑或沒有版本資料的裝置不會因此計入。
- 在搜尋框輸入裝置名稱、`VID_046D`、`Code 43`、`oem52.inf`、`USBXHCI.sys` 或服務名稱。USB 事件亦可搜尋「驅動載入失敗」、`DriverLoadFailed219`、`219` 或記錄編號（如 `#7250`）。清單優先顯示裝置名稱，懸停可查看原始類型、ID 與 UTC 時間。篩選不改變頂部全機統計。按異常列或卡片上的前後按鈕切換指引。Spec 為狀態定義，Causes 為可能成因，Check 為檢查位置。
- 「驅動程式清單」按裝置列出有驅動資料的節點。同一個驅動程式可以服務多台裝置。懸停可查看完整裝置識別碼、INF、驅動版本、服務及二進制路徑。日期為驅動程式發行日期。
- 「提供者」取自裝置驅動中繼資料。套件簽署標記只採用已安裝 INF 及 Windows 驅動套件排名中的正面簽章證據。欠缺證據時留空。未逐檔複驗磁碟上的 .sys，亦不能以提供者名稱代替憑證擁有人。參閱 [Microsoft 驅動套件簽章評分](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/signature-score--windows-vista-and-later-)。
- 「裝置內容」只接受符合格式的本機 PnP ID。原生啟動器固定使用系統目錄的 rundll32.exe，參數內的 ID 需通過字元與欄位檢查。部分合法 ACPI 處理器 ID 帶有括號，超出指定白名單時改為「複製 ID」，可在裝置管理員的「詳細資料 → 裝置執行個體路徑」核對。

## Windows 命令列

解壓縮後在程式目錄開啟 PowerShell。CLI 執行一次讀取後即結束，不會建立持續監聽器。

```powershell
.\diag-cli.exe devices --problems-only
.\diag-cli.exe devices --usb-only
.\diag-cli.exe devices --drivers
.\diag-cli.exe devices --usb-only --drivers --format json
.\diag-cli.exe devices --format json
```

篩選可以組合。摘要保留全機總數，`devices` 只列符合條件的項目。`--problems-only` 包含目前問題碼、未啟動及 USB 異常。無篩選時會列出 USB 及其他 PnP 異常事件。單次命令的 `auto_refresh_enabled` 為 false。先檢查 `inventory_complete` 和 `warnings`，如頻道被拒絕存取或讀取達到上限，不要將空白清單理解為完整七日內沒有問題。

桌面版可匯出 JSON、Markdown。新快照的 `devices_drivers` 記錄裝置、事件及最近一次變化。快照比較按不分大小寫的裝置執行個體 ID 對照問題碼、新增／移除及驅動版本等變動。舊快照缺少此欄位時略過比較。ID、路徑及事件可能包含序號，分享前請檢查。

## USB 速度及閃斷

- 連線速度以實際 USB Hub 連線資訊為準，需核對埠號、驅動索引及描述元的 VID/PID。複合裝置的子功能不會各自推算速度。只在能力與協商狀態均有證據時才標記降速。參閱 [Windows USB 連接埠能力旗標](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/usbioctl/ns-usbioctl-_usb_node_connection_information_ex_v2_flags)。
- USB 3.x Hub 可同時出現 High-Speed 與 SuperSpeed 節點。核對配對連接埠、容器或下游關係後，正常並存的 USB 2.0 部分不計作降速。無法確認另一半時顯示速度及資料不足，避免單靠 VID/PID 推斷。
- 讀取 System 和 Microsoft-Windows-Kernel-PnP/Configuration 最近七天、合計最多 500 筆相關原始記錄，保留最新 200 筆異常或摘要。400 配置與 410 啟動會合併。以這兩種事件推斷反覆列舉時，要求有可辨別的 USB VID/PID，略過複合裝置的 MI 介面及根集線器。USBHUB3 120 只代表開始重設，單次不會據此判為故障。單次正常啟動不會當成掉線。相同裝置在滾動 10 分鐘內出現最少 3 次移除、重設或反覆列舉即形成一組風暴，4 次會計作 4 次。重複事件及風暴摘要不會再加一次。
- 即時監聽以最近兩次完整清單為基準。相同 USB 父裝置 60 秒內完成 3 次移除及重連，即使日誌尚未寫入也會標記。優先使用相同執行個體 ID，換埠後只在 VID/PID 一對一且無歧義時配對。與日誌同一時段的觀測會盡量合併。手動停用監聽期間的變化不作即時風暴證據。
- 到達／移除訊號由 Windows 原生回呼喚醒。最後一次訊號後靜止 300 ms 執行一次掃描，連續訊號最多等待 1,000 ms。閒置時阻塞等待，不會定時重掃。同一次防抖期間內完整移除又接回，若前後清單相同而 Windows 沒有記錄事件，無法從兩份清單還原該次拔插。
- USB 分頁底部同時列出 PnP 異常。219 表示當時載入驅動失敗，411 表示裝置啟動出現問題。請對照目前裝置狀態與同一時段的記錄。Windows 啟動期間的 WUDFRd 警告可伴隨後續成功載入，參閱 [Microsoft 對 219 及 10118 的說明](https://learn.microsoft.com/en-us/troubleshoot/windows-client/setup-upgrade-and-drivers/event-id-219-when-device-plugged-in-windows-system)。
- 「事件檢視器」按來源頻道及 EventRecordID 定位，與事件類型編號不同。沒有精確記錄時，可由卡片打開 PnP 頻道。只有現場觀測的 Live 記錄不會捏造 EventRecordID。

## Kernel-PnP 219 與 UMDF 10118

219 表示當時一次載入失敗。若 `FailureName` 為 `\Driver\WUDFRd`，該次失敗涉及 Windows 的 UMDF 反射程式。原始 `DriverName` 欄位可以是裝置執行個體路徑。狀態碼 `3221226341` 即 [0xC0000365 STATUS_FAILED_DRIVER_ENTRY](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-erref/596a1078-e883-4972-9bbc-49e60bebca55)，無法單憑該值判定第三方驅動有缺陷。

只有同時符合下列條件，才會附上 `umdf_boot` 證據。這些時間界限是程式的保守篩選條件。

1. System 有 Kernel-General 12，警告在開機後 60 秒內，中間無另一次開機或關機記錄。
2. 相同 System 頻道內有 DriverFrameworks-UserMode 10118，時間在警告之前或同時，相差不超過 1 秒。兩筆 XML 的 System/Execution ProcessID 及 ThreadID 相同且非零，每筆 10118 最多匹配一次。
3. 219 來自 Kernel-PnP，能辨識裝置 ID，驅動為 WUDFRd，狀態為 0xC0000365。原始警告、原始欄位及跳轉編號保留。

裝置頁另比對相同執行個體的採樣狀態，確認已啟動才會將該筆標為「疑似開機時序」並從 USB 錯誤計數排除。其他 219、411、問題碼及斷連證據獨立保留。10118 只表示會重試，未證明每一次重試成功。時間軸保留原警告等級，並在「驅動 / 服務」列出 10118。若事件在開機後持續出現，應核對同一裝置的問題碼、後續 411 或實際輸出異常。

```powershell
.\diag-cli.exe devices --drivers --format json
.\diag-cli.exe timeline --days 30 --lanes driver --format json
.\diag-cli.exe lookup "UMDF 10118"
.\diag-cli.exe lookup 3221226341
```

虛擬顯示裝置即使名稱含 USB，仍可能位於 ROOT 匯流排。桌面版的 USB 分頁兼列 PnP 歷史。CLI 的 `--usb-only` 則只保留 USB 關聯資料，要查看 ROOT 顯示裝置請用完整清單或 `--drivers`。

## 實機熱插拔驗收

1. 使用可安全拔除的備用 USB 滑鼠或鍵盤，保留另一個操作輸入裝置。不要用正在傳輸資料的儲存裝置。
2. 在「裝置與驅動 → USB 裝置與異常」確認顯示「監聽中」，記下目前裝置數及目標 VID/PID。
3. 拔除一次，等介面顯示移除後再插回同一埠。確認新增提示及清單更新。複合裝置可能一次變動多個節點。
4. 若要檢查即時風暴，在 60 秒內完成三次明確的移除與重連，每次均等到清單更新。核對斷連計數、異常置頂卡及 Live 記錄。這是人工驗收產生的事件。
5. 關閉監聽，拔除後確認清單未自動重掃，按「重新掃描」驗證手動刷新。重新啟用後核對清單及監聽狀態。
6. 按合法裝置的「裝置內容」核對型號。點選有 RecordID 的事件，於事件檢視器「詳細資料 → XML」核對 Channel、EventRecordID 及 UTC 時間。退出程式後監聽器由程序釋放。
