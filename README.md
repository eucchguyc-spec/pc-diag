# pc-diag · 0.15.0

Windows 10 / 11 x64 免安裝診斷工具。解壓縮到受信任、可寫入的本機資料夾，雙擊 `diag-ui.exe` 開啟桌面版。兩個執行檔可獨立使用，無須安裝驅動或外部命令列工具。桌面版使用系統字型及 OpenGL 顯示驅動。顯卡讀數按需載入系統已有的廠商 DLL。

## 下載與核心感測器

- **完整版** `*-windows-x64-full.zip` 內有未修改的 [PawnIO Setup 2.2.0](https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0)、六個微模組及相應文件。沒有獨立的 SYS 或 DLL。安裝程式採用上游專有授權，只在按下安裝按鈕後才會執行。
- **純程式版** `*-windows-x64.zip` 只含兩個 EXE、README 和 LICENSE。適用於舊版更新器或自行管理感測器檔案的用戶。
- **第三方授權**　pc-diag 使用 [PawnIO.Modules 0.2.12](https://github.com/namazso/PawnIO.Modules/tree/0.2.12)。模組及其使用受 LGPL 2.1 或以後版本保障。完整版的 `drivers/pawnio/` 內有完整條款 `COPYING-Modules.txt`、版權及免責聲明 `THIRD_PARTY_NOTICES.md`、對應原始碼及建置檔 `PawnIO.Modules-0.2.12-source.zip`。pc-diag 自用修改及偵錯權限見根目錄 LICENSE。
- 桌面版保留 Windows 管理員啟動要求。全新設定會自動嘗試連接可用的 PawnIO。若只想使用一般監控，可在啟動前將 `[kernel_sensors]` 下的 `auto_enable` 設為 `false`。偵測到防外掛會顯示提示，使用感測器仍可能影響遊戲啟動或遭系統攔截。

## 已知錯誤規則庫

程式先使用內建規則，有較新的有效簽章快取時會自動載入。桌面版預設延遲 4 秒檢查一次，之後每 6 小時檢查。按右上角版本號可查看規則庫版本、切換「自動更新規則庫」或「立即檢查」。已驗證的新規則會直接套用，毋須重開。網絡中斷時仍可使用現有規則。

規則由 GitHub Pages 獨立發佈，主程式更新仍使用 GitHub Releases。[規則維護、首次部署及離線驗證](https://github.com/eucchguyc-spec/pc-diag/blob/main/docs/known-errors.md)

## 軟件更新

桌面版顯示首幀後約 1.5 秒開始在背景檢查一次穩定版。收到已驗簽的新版時，閒置中會顯示提示，診斷或錄製期間只會亮起版本徽章。未有新版或連線失敗時不彈窗。CLI 只有明確執行更新指令才會檢查。

- 「立即更新並重開」會重新驗簽，核對大小及 SHA-256，完成替換後重開。安裝目錄唯讀或不符合最低升級版本時，可前往 GitHub Releases 下載。
- 「稍後提醒」或 Esc 只關閉本次提示，保留更新徽章，下次啟動仍會提醒。
- 「跳過此版本」只略過指定版本。目錄唯讀時只在本次執行生效。按右上角版本號可手動重新檢查、重設已跳過版本或切換「啟動時自動檢查更新」。規則庫開關獨立運作。

更新保留 `config.toml`、`reports/`、`snapshots/`、`logs/`、`data/`、既有本機驅動和自訂模組。v0.9.1 舊更新器首次升級下載純程式版。支援完整版的更新器會在簽章、版本及雜湊符合時選用完整版。更新只儲存安裝程式，安裝需另行確認。唯讀位置請另行下載及解壓。

```powershell
.\diag-cli.exe update check --format json
.\diag-cli.exe update apply
```

本機版的預設更新來源是 `eucchguyc-spec/pc-diag`。公開穩定版及兩份簽署資料發佈後，客戶端才能取得更新。首次安裝請使用可信來源提供的完整發行檔。在 `config.toml` 的 `[update]` 設定 `enabled = false` 可停用檢查，設定 `check_on_startup = false` 可只保留手動檢查。

桌面啟動時的主程式檢查只執行一輪，網絡時限 6 秒。手動檢查及規則庫更新每輪亦限 6 秒，只有 DNS 查詢逾時才會等待 2 秒再試一輪，總計最多約 14 秒。需要排查連線時，可在 PowerShell 暫時開啟診斷。診斷行寫到標準錯誤，記錄請求類別、嘗試次數、HTTP 狀態或錯誤分類、等到回應標頭的時間及本輪剩餘時間（毫秒）。不記錄網址、下載憑證或 IP 地址。

```powershell
$previous = $env:PC_DIAG_UPDATE_TRACE
try {
    $env:PC_DIAG_UPDATE_TRACE = '1'
    .\diag-cli.exe update check --format json
    .\diag-cli.exe rules check --format json
} finally {
    $env:PC_DIAG_UPDATE_TRACE = $previous
}
```

## 快速操作

總覽的狀態卡可直接開啟對應報告。按左上角標誌或 **F1** 搜尋 12 個分頁，輸入 `RAM`、`USB`、`WHEA`、`VRR` 或 `幀率` 即可定位。切換頁面期間，底部保留執行中任務的進度、返回及停止操作。開啟分頁不會啟動壓力測試。

| 快捷鍵 | 操作 |
| --- | --- |
| F1 或 Ctrl+P | 搜尋分頁及查看快捷鍵。用 ↑ / ↓ 選擇、Enter 開啟、Esc 關閉 |
| Alt+← / Alt+→ | 返回上一頁或前進 |
| Ctrl+K | 離線查詢錯誤碼 |
| Ctrl+F | 在時間軸、系統事件、硬體監控、裝置與驅動或快照比較結果中搜尋。Esc 清除 |
| F5 | 更新快照 |
| Ctrl+S / Ctrl+Shift+S | 分別匯出 JSON / Markdown |

左下角可切換「本機時間」及 UTC。舊設定預設沿用 Windows 時區，可在 `config.toml` 的 `[ui]` 設定 `local_time = false`。時間軸、事件及錄製尖峰顯示保留毫秒，原始 XML、快照與報告的 UTC 時戳不變。

### 測試完成提醒

右上角鈴鐺可分別設定完成彈窗、背景工作列閃爍和系統提示音。前兩項預設開啟，提示音預設關閉。偏好保存在程式旁的 `config.toml` 的 `[ui]` 區段，唯讀位置只在本次執行生效。

記憶體、CPU 縮缸、Local AI 顯卡、儲存表面掃描和速度測試結束時會顯示結果與本機完成時間。按「查看詳情」回到測試頁，按 Esc 或 Enter 關閉摘要。WARN 表示有警告，例如溫度監測不可用，請參閱報告判讀。ABORTED 表示自動保護中止。手動停止、更新快照、感測器輪詢、背景更新和 CLI 均不會觸發提醒。

### 由事故追查時間軸

1. 在「系統事件」輸入來源、代碼或裝置名稱。多個字詞以空格分隔。已知 Windows 記錄號時可輸入 `System #6947` 精確比對頻道與記錄編號。
2. 展開事故後按「時間軸定位 T0」。程式優先選擇對應頻道與記錄號，顯示約十分鐘的上下文。時間軸右側的「查看關聯事故」可返回該宗事故。
3. 在時間軸搜尋時，其他記錄仍然可見。按 Enter 或 Shift+Enter 前後移動。開啟「隱藏空泳道」只會收起整份記錄內沒有相符資料的泳道，不會因縮放而上下跳動。

### 比較快照

「最近兩份快照」按檔案修改時間填入 A、B，略過錄製檔。比較前可對調順序。結果顯示兩次擷取時間、查詢日數及事件資料是否完整。擷取日數不同時，較早的事故可能是 B 才看見的歷史記錄。點選變更列可查閱和複製完整原值及新值。

### 讀數與安全提示

- 總覽的核心感測器取樣時間與整份快照的擷取時間分開顯示。暫停或資料延遲時，畫面會標出上次讀數。CPU 結果的 WHEA 數量以「—」表示未知，「+」表示最少已記錄數量。只完成部分測試的核心會標示已取樣。
- 遇到 NVMe 重大警告、備用容量低於裝置門檻、媒體異常或 SMART 資料不完整，程式不會顯示樂觀評級，亦會停止推算 SSD 剩餘壽命。讀寫測速要求可用空間足以容納測試檔並另留 512 MiB。
- VRR 硬件支援與目前模式可用性分開判讀。複製顯示模式下，不會以共用來源的更新率單獨判定某一部螢幕設定錯誤。
- 完成官方 PawnIO 安裝後，請關閉 PawnIO Setup 主視窗，pc-diag 會重新核對裝置。若取消，本次不會再自動提示，可手動重試。
- 匯出時請使用 `data/` 的報告資料夾或其他可寫入的程式內相對路徑。程式會保護執行檔、設定、授權、安裝器、微模組、更新暫存及規則庫快取。若設定有誤，請依畫面提示的鍵名或行列位置檢查 `config.toml`，修正後重開。

## 裝置與驅動程式

按「裝置與驅動」查看目前的 PnP 裝置、Code 28 等問題碼、USB 連線速度及驅動版本。選「USB 裝置與異常」會同時顯示最近七天的 USB／PnP 事件。按「即時熱插拔監聽」可暫停或恢復事件驅動更新。手動重新掃描不會重設裝置。

在「USB 裝置與異常」搜尋 `219` 或 `10118`，可對照開機時序證據及目前裝置狀態。`UMDF 10118` 按鈕開啟服務控制管理員尚未就緒的記錄，「事件檢視器」仍開啟原本的 219。Ctrl+K 可查 `0xC0000365` 或原始十進位值 `3221226341`。

```powershell
.\diag-cli.exe devices --problems-only
.\diag-cli.exe devices --usb-only
.\diag-cli.exe devices --drivers --format json
```

[裝置狀態判讀、熱插拔測試及安全限制](docs/devices-drivers.md)

## 網絡與藍牙

「網絡與藍牙體檢」整合有線 LAN、Wi-Fi 及藍牙，按實體控制器判讀，分開顯示射頻、網絡連線、藍牙周邊及已中斷的隱藏裝置。Wi-Fi 未連上網絡、藍牙未連接周邊，都可以同時是正常在線的控制器。未配備某項硬體的電腦，請先核對設備規格。USB 裝置描述失敗是線索，不能單憑廠牌判斷藍牙模組損壞。

```powershell
.\diag-cli.exe wireless inspect
.\diag-cli.exe network inspect --days 14 --format json
.\diag-cli.exe network ping --duration-secs 10 --interval-ms 200
.\diag-cli.exe rules validate rules/known-errors.json
```

CLI 可選 1 至 365 日。介面預設檢視 14 日，在事件列按時間可定位本次快照的統一時間軸。缺少相同紀錄時，只顯示相隔不超過 30 秒的鄰近事件並標明時差。按「事件檢視器」可查看原生紀錄。遇到日誌存取限制時，請留意資料缺口提示。

電源體檢列出當前計劃的 PCIe ASPM、USB 選擇性暫停、裝置關閉省電、快速啟動及藍牙支援服務。AC 代表外接電源，DC 代表電池。裝置省電按驅動的 `PnPCapabilities` 推估，未提供讀數會保留 Unknown。警告是排查線索，程式不會修改設定。

「失聯哨兵」只在按下「開始監聽」後運作，可切至其他分頁。使用 PnP 和 WLAN 通知，約每 350 ms 審視有線鏈路，另每 10 秒重新枚舉。LAN 瞬斷、協商掉速和控制器失聯會觸發現場快照。一般 Wi-Fi 中斷或藍牙周邊離線只記錄於事件流。控制器消失、出現問題碼或新增未知 USB Code 43 時會建立現場快照。按異常列查看當時狀態及最近 10 秒內可用的溫度。失聯彈窗和背景閃爍與鈴鐺選單共用偏好。

要驗證監聽，先確認有替代輸入裝置及網絡連線。在本機拔出可移除的 USB 藍牙接收器，或短暫停用再啟用測試用無線網卡。請勿中斷遠端操作所依賴的連線。等待 30 秒再按「匯出現場快照」。提前停止會標記時間窗不完整。體檢和現場快照均會在程式旁的 `reports/` 產生同名 Markdown 和 JSON，內含裝置識別碼，分享前請核對內容。

「跳 Ping 測試」可作一分鐘、三分鐘或背景側錄，同步比對閘道、公網和選填的遊戲目標。內建延遲圖、丟包及尖峰歸因。詳見 [操作、數據解讀及普通用戶版建置](docs/network-ping.md)。

## RMA 工具 · 系統複製與遷移

可選正在使用的 C:、其他離線 Windows 分區或現成 WIM，支援外置 USB、內置遷移及僅封裝母檔。先以 `diag-cli rma disks` 盤點，再使用 `rma clone --dry-run` 檢查容量與保護條件。**實際部署會清空目標實體磁碟的所有分區，取消無法還原已清除的資料。** 請先閱讀[操作流程、安全邊界與唯讀範例](docs/rma-clone.md)。

## Local AI 顯卡測試

「效能與壓力測試」內的 Local AI 顯卡測試提供 DX12 單卡、多卡獨立運算、接力、同步爆發及 PCIe 矩陣。先用 `diag-cli ai-gpu list` 查看 LUID 與感測器，再用 `diag-cli ai-gpu pcie-matrix` 測量傳輸。使用者端毋須 CUDA、模型檔或額外驅動。從原始碼編譯需要 Windows SDK 內的 dxc 和 fxc。

啟動負載前請儲存工作，確認溫度及瓦數讀數。軟件熔斷依賴取樣，只能停止後續工作，無法限制電源瞬間電流。詳見 [實機驗證、保護設定與報告解讀](docs/ai-gpu.md)。

## 系統記憶體測試

在「記憶體測試」選擇快速、標準、深度或自訂模式。先儲存其他工作，選定測試容量與輪數，再按「開始測試」。自動容量會預留至少 2 GiB，並限制在可用實體記憶體的 80% 以內。若只想查看測試清單，可使用 `--dry-run`。第一次驗證建議先用小容量。

```powershell
.\diag-cli.exe ram-test --suite standard --dry-run
.\diag-cli.exe ram-test --mib 16 --suite quick --passes 1 --threads 2 --checkpoint data/ram/checkpoint.json --export-html data/ram/quick.html --export-xml data/ram/quick.xml
.\diag-cli.exe ram-import data/ram/memtest86.xml --format json
```

本程式只測試本次取得的使用者模式虛擬記憶體。PASS 只代表本次範圍沒有觀察到錯位，無法證明整機記憶體穩定。DDR5 On-Die ECC 可能在顆粒內部修正錯誤。外部 MemTest86 XML 為獨立、唯讀的資料來源。沒有附帶或下載 PassMark 軟件、映像或驅動。

[RAM 測試項目、快取路徑、錯誤判讀及三組實測指令](docs/ram-test.md)

## CPU 縮缸檢測

按「CPU 縮缸檢測」查看實體核心、Windows 排程優先級、APIC ID、微碼及時間估算。只有按「開始檢測」才會施加計時負載。可在 PowerShell 先檢查核心選擇。

```powershell
.\diag-cli.exe cpu-diag --preset quick --cores favored --dry-run
.\diag-cli.exe cpu-diag --preset standard --cores p-cores --dry-run
```

不穩定系統可能當機。未取得 CPU 封裝溫度時無溫度熔斷。測試結果只代表本次觀測，不能單憑結果判定 CPU 已永久退化。詳見 [CPU 檢測手冊、結果與實機驗收](docs/cpu-diagnostics.md)。

新增「6. 模擬安裝 Windows 部署」。每輪預設 25 秒，所有解壓及裝置交易均在記憶體內完成。用 `.\diag-cli.exe cpu-diag --only win-setup --dry-run` 檢查單項分配。省略 `--dry-run` 會執行計時負載。

## 硬體監控

按「硬體監控」查看主板、CPU、記憶體、顯卡及磁碟的樹狀讀數。可搜尋、摺疊、重設最低及最高值、複製報表。啟動後切換頁面或縮小視窗仍會更新，可手動暫停。一般監控不依賴 PawnIO。

```powershell
.\diag-cli.exe sensors --pawnio off
.\diag-cli.exe sensors --pawnio off --watch 5 --format json
```

[統一監控表、指令及數值判讀](docs/kernel-sensors.md)

### 選用核心感測器

1. 開啟桌面程式後，背景先檢查標準系統安裝，再檢查舊式 2.1.0 免安裝套件。成功時開關會亮起。關閉開關會儲存選擇，若資料夾無法寫入則只在本次生效。舊設定 `enable_on_startup = false` 仍會保留。
2. 若沒有驅動，完整版提供「一鍵安裝並啟用核心感測器」。按下後會重驗 SHA-256 及數位簽章，交由官方安裝程式互動安裝。請使用標準版。安裝完成後 pc-diag 會重新偵測及嘗試連接。若取消，仍可使用一般監控。
3. 純程式版可從 [PawnIO 官網](https://pawnio.eu/) 取得安裝程式，再從 [官方模組發行頁](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12) 下載 `release_0_2_12.zip`，按「匯入模組 ZIP」。
4. 自訂或新版模組會標記為 `CustomModule`。只使用來源可信且介面相容的檔案。若要限定已核實的模組，可設 `strict_module_hash_only = true`。Windows 與官方驅動各自的簽章政策維持生效。

```powershell
.\diag-cli.exe pawnio status
.\diag-cli.exe pawnio import-modules "$HOME\Downloads\release_0_2_12.zip"
.\diag-cli.exe pawnio status
```

`status` 在偵測到系統版且通過檔案驗證後短暫開啟及關閉裝置，沒有載入微模組。要離線檢查舊式本機套件可執行 `.\diag-cli.exe sensors --check-files`。詳見 [PawnIO 感測器手冊](https://github.com/eucchguyc-spec/pc-diag/blob/main/docs/kernel-sensors.md)。

## 統一時間軸、代碼快查與 Vanguard 檢查

**統一時間軸**整合四個事件頻道、Minidump、WER 與 USB/PnP 記錄。按節點設定 T0，拖曳平移，滾輪縮放，按列查看原始欄位與參數解碼。**Ctrl+K** 開啟離線查詢。總覽及平台頁列出本機就緒條件、異常數值及檢查位置。VAN 代碼僅供查閱。遊戲和反作弊服務均無需啟動。

```powershell
.\diag-cli.exe timeline --days 14
.\diag-cli.exe timeline --days 14 --errors-only --lanes boot,bsod,gpu,storage,whea
.\diag-cli.exe lookup 0x141
.\diag-cli.exe lookup KP41
.\diag-cli.exe lookup VAN9003
.\diag-cli.exe lookup "VAN: INCOMPATIBLE SOFTWARE"
.\diag-cli.exe lookup 0x124 --p1 4 --english
.\diag-cli.exe valorant
.\diag-cli.exe valorant --watch 60
.\diag-cli.exe valorant --watch 60 --format json
```

**平台預檢和啟動證據分開顯示。** 平台條件良好仍可能未安裝 Vanguard。桌面上方開關顯示本程式當下的感測器連接，預檢中的服務和遊戲狀態則是擷取快照時的觀察。關閉感測器後，已安裝的系統版 PawnIO 驅動仍可運行。

`--watch` 接受 1 至 600 秒，按秒唯讀記錄服務和程序變化，不會啟動遊戲或載入驅動。進入遊戲主選單仍須由玩家確認。若遇到錯誤，請保留 Vanguard 實際提示的錯誤碼、檔名和發生時間。[如何比較開關前後及判讀結果](docs/phase6.md#valorant-啟動觀察)

[Phase 6 操作與驗收](docs/phase6.md) · [代碼與參數](docs/phase6-catalog.md) · [唯讀介面與相容性審查](docs/phase6-review.md)

## 在 Windows 事件檢視器查看原始記錄

在時間軸按「開啟 #編號」會選取該列並開啟同一頻道前後各 5 個記錄編號內的事件，T0 維持原位。若只想看目標，按該列後在右側選「只看這筆」。事件類型（例如 6008）可出現多次，按鈕上的編號是 Windows 的 EventRecordID。時間相近的事件也可能相隔很多個編號。

右鍵選單可以開啟單筆，或開啟即時頻道並複製記錄編號。按 **Ctrl+K** 查詢事件代碼時，若能確定頻道便可直接開啟。參閱[原生跳轉與 EVTX 驗證](docs/phase6.md#原生跳轉與-evtx-驗證)。

## 桌面操作

1. Windows 會依照系統 UAC 原則處理管理員要求。獲准後，頂部徽章顯示實際權限。啟動只會擷取一次快照。按左下角可切換繁中或英文。
2. **總覽**整合硬體、事故、裝置問題與最近的檢測結果。點選診斷標記可定位相關頁面。上方可隨時更新、匯出 JSON 或 Markdown，儲存後可複製路徑及開啟資料夾。報告含事件 XML、檔案路徑、裝置及程序識別資料。
3. **系統事件**可選 7、14、30 天，點類別篩選，點記錄展開或收起 XML、Minidump 及 WER。按頻道及記錄編號可核對 Windows 事件。**顯卡與螢幕**可展開輸出路徑與 VRR 來源。**平台與韌體**列出記憶體插槽、系統開關和非零裝置問題碼，亦包含已停用的裝置。
4. **儲存裝置**按左側型號選盤。讀取狀態只查詢日誌。啟動短自檢會發出裝置命令，離開頁面不會終止韌體內的測試。表面掃描為唯讀，分全部磁區及已分配區域，可暫停、繼續或停止。停止保留已完成格。重新開始會更新該盤原有檢查點。
5. **FPS 錄製**預設跟隨前景視窗。選定目標後，設定時長、間隔與兩個 ETW 開關，再按「開始錄製」。滑鼠移到曲線可檢查樣本。結束後完整 JSON 存在 `data/sessions`，頂部匯出會將最近錄製連同當前快照存到 `data/snapshots`。**快照比較**支援從這兩個資料夾選擇 JSON 或手動瀏覽其他檔案。點選變更列查看完整值。

掃描結果存於 `data/scans`。`.bin` 保留 v1 格式，`.bin.timings` 另存邏輯磁區大小及每格成功讀取的最大耗時。移動檔案時一併保留兩者。載入舊檔、附檔缺失或校驗不符時，缺少的數值顯示「—」。無法確定磁區大小時以位元組顯示位置。載入外部檔案只用於檢視。繼續掃描使用本機同盤、同模式的檢查點。

視窗位置、大小、最大化狀態和語言寫入執行檔旁的 `config.toml`。設定檔上限 1 MiB，無效設定不會被自動覆寫。儲存偏好會重新序列化 TOML，保留其他設定值，排版及註解可能改變。兩個介面讀取的比較檔上限均為 128 MiB。

## 選擇 FPS 目標視窗

- 在 **FPS 錄製** 按「選擇目標視窗」或「更換視窗」。卡片依 Windows 頂層視窗的 Z 順序排列，最近的合資格視窗排在前面。相同程序的不同主視窗可分開選擇。桌面切換器可能另有群組或最近使用排序，兩者次序不保證完全相同。
- 輸入視窗標題、執行檔名稱或 PID 搜尋。單擊卡片或按 **Enter** 選定。**Tab / Shift+Tab** 循環切換，方向鍵按卡片位置移動。**Esc** 取消並保留原目標。這些按鍵只用於開啟中的選擇器。Windows 的 Alt+Tab 仍由系統處理。
- **自動 · 前景視窗** 隨切換視窗改變目標。若要指定沒有視窗的程式，可在底部勾選「顯示所有背景進程」。來源為 ApplicationFrameHost 時，網格會尋找實際 CoreWindow 子程序，錄製綁定其 PID。
- **點選視窗**會預覽游標下的視窗。左鍵確認，Esc 或右鍵取消。左鍵會照常傳給該視窗。選擇器每 30 毫秒唯讀輪詢，沒有全域掛鈎或 DLL 注入。
- **3 秒後鎖定並錄製** 適合已開啟的遊戲。按下後切回實際遊戲畫面。倒數完結時由背景工作鎖定當時的前景 PID 並開始計時，即使診斷視窗最小化亦可開始。若切換途中前景短暫消失，會額外等候最多 1.5 秒。Esc 可取消倒數，滑鼠右鍵不會中斷倒數。遊戲重新啟動或由啟動器轉入另一個程序後請重新選取。
- **3s 只選前景** 只更新選取的視窗，仍需按「開始錄製」。想在切走遊戲後繼續量度同一程序，請選定目標或使用倒數錄製。「自動」會跟隨前景切換。

- 新開遊戲可按「重新擷取縮圖」。清單、圖示及單幀預覽分批更新。最小化視窗保留圖示卡，不要求應用程式還原。受保護、全黑或無法擷取的畫面顯示「無預覽」，仍可依標題選擇。其他虛擬桌面、無標題及一般工具窗會被略過。

開啟或重新整理時，預覽會顯示其他應用程式當下的畫面。如正在分享螢幕，請留意私隱。縮圖上限 320 × 180，圖示上限 48 × 48，均只在記憶體使用。關閉會捨棄卡片紋理，只保留目前目標的一個小圖示。切換批次後遲到的預覽會被忽略。

指定視窗後，錄製依 PID 取樣。如能讀取執行檔名稱，開始前與取樣期間均會核對名稱。若 PID 已交給其他名稱的程式，會顯示目標遺失。讀不到名稱時只能按 PID 綁定。同名程式重新使用相同 PID 時仍無法藉此區分。視窗標題只作顯示，會隨錄製寫入 JSON 的 `session.config.target_window_title`。分享前請檢查標題有沒有文件名、分頁名稱等私人資料。

### 遊戲內監測 HUD 與背景存檔

桌面版錄製期間預設開啟 HUD，可在開始前關閉或選擇四角位置。使用視窗或無邊框全螢幕時，浮層會跟隨目標的前景視窗，終止錄製或切走目標時隱藏。獨佔全螢幕及部分遊戲可能遮蔽浮層。可在 `config.toml` 的 `[ui]` 設定 `fps_hud`，以及 `fps_hud_corner`（0 左上、1 右上、2 左下、3 右下）。

在「FPS 錄製」的 HUD 位置旁選擇「波形」即可顯示最近 5、10 或 30 秒，亦可選「純數字」。設定會記在 `[ui].fps_hud_graph_secs`，預設為 10，0 代表純數字。視窗太矮時會暫時收起波形。

- 四條曲線共用時間軸，右側是最新樣本。FPS 越高表示提交畫面的頻率越高，P99 幀時間的尖峰可協助辨認短暫卡頓。兩者左方顯示當前刻度。全機 CPU 及目標程序 GPU 3D 使用率固定為 0–100%。
- 波形按取樣間隔更新，只畫實際讀數。漏樣、失去目標和未有 ETW 幀資料處留空。遲到的幀會回填原來時間點，切換到另一個程序時重新開始繪圖。

- 紅點 REC 及計時表示正在取樣。FPS 與 P99 來自同一程序的最近有效幀間隔，另列全機 CPU 使用率、目標程序 GPU 3D 使用率、顯卡溫度及全卡專用顯存用量。
- WAITING 表示等候幀資料。ETW OFF 表示沒有可用的 Present 追蹤，其他可用的數據仍會錄製。延遲送達的幀會更新原來的時間點，切換 PID 或失去目標時不沿用上個視窗的 FPS。
- 從第一個樣本開始，背景工作會在 `data/sessions` 以原子替換方式定期保存進度（約每五秒）。未完成的 JSON 帶有 `Session:Incomplete`，結束或手動停止時以完整重播結果覆蓋同一個檔案。可按「開啟錄製資料夾」查看。寫入失敗會保留記憶體內的結果並提示錯誤。

## 權限與命令列

在解壓縮後的資料夾開啟 PowerShell。CLI 預設沿用目前的權杖。指定 `--no-elevate` 可明確停用提權。互動式終端指定 `--elevate` 時，如需要提權，會經 Windows 同意後另開程序。原程序的成功狀態只代表已提出並成功啟動，結果以新程序輸出的檔案為準。重導向及常見 CI 環境不會經 CLI 請求 UAC。

```powershell
.\diag-cli.exe --no-elevate snapshot --save
.\diag-cli.exe --elevate snapshot --save
```

Release GUI 的 `requireAdministrator` 由 Windows 在執行主程式前處理。要測試 Limited 模式，可在原始碼根目錄執行以下命令。已提升的終端機仍會使用管理員權杖。

```powershell
cargo build -p diag-ui
.\target\debug\diag-ui.exe --allow-unelevated
```

[Phase 5 交付記錄](docs/phase5-audit.md) · [Phase 5 測試](docs/phase5-tests.md) · [資源與安全審查](docs/audit-safety.md) · [待拍板提案及判定規則](docs/audit-diagnostics.md) · [Windows 實機驗收](docs/windows-qa.md)

## 完整快照與錄製

```powershell
.\diag-cli.exe snapshot --save
.\diag-cli.exe snapshot --days 14 --format md --out data\snapshots\inventory.md
.\diag-cli.exe session record --duration 30 --save
.\diag-cli.exe session record --duration 60 --interval-ms 200 --target-exe cs2.exe --format json --compact --save
.\diag-cli.exe session record --duration 30 --interval-ms 100 --no-etw
```

- `snapshot` 並行讀取事件、軟件活動、SMART、PCIe、顯卡、螢幕、平台與就緒狀態，不執行磁碟自檢或表面掃描。單一來源失敗時，其他結果仍保留。全機快照不會自動開始效能錄製。
- `--save` 另存完整 JSON，檔名採用 UTC。快照放在 `data/snapshots/snapshot-*.json`，錄製放在 `data/sessions/session-*.json`。兩者使用相同的 `SystemSnapshot` 格式，錄製結果位於 `session` 欄位。保存路徑會輸出至 stderr。`snapshot --out` 另外指定表格、JSON 或 Markdown 的輸出檔。
- `session record` 預設錄製 60 秒，每 200 ms 採樣一次，支援 100 至 500 ms。可用 `--target-exe` 或 `--target-pid` 指定目標，省略時按前景視窗選擇。無前景 PID 時，ETW 取該時段 Present 次數最多的串流。指定目標無法解析時 `target_missing=true`，不會改錄另一個程序的幀時間。
- 表格列出摘要與每個尖峰。`--format json` 包含全部樣本，`--compact` 只清空標準輸出的 `samples`，不影響 `--save`。每個尖峰可以有多個標籤，`spike_count` 是命中條件的時間點數目。
- 按 **Ctrl+C** 可提早停止並輸出已有樣本，標記 `cancelled=true`。正常完成後最多再等 2 秒收集延後寫入的事件，取消時縮短這個時間窗。處理中的 Windows 查詢須先返回。
- 報告可能包含裝置序號、事件欄位、路徑、PID 和進程名稱。程式只在本機處理資料。

### 比較兩份快照

```powershell
.\diag-cli.exe snapshot --format json --out data\snapshots\before.json
.\diag-cli.exe snapshot --format json --out data\snapshots\after.json
.\diag-cli.exe diff data\snapshots\before.json data\snapshots\after.json --format table
```

`diff` 支援 `table`、`json`（預設）與 `md`。兩個路徑也可以是兩份錄製 JSON。硬件、就緒檢查、時間軸及錄製只比較雙方都有的模組。舊快照缺失的模組不產生新增記錄。比較頁可按模組篩選。事件報告缺失時，介面及 CLI 表格標明缺少的一方，避免將未採集解讀為事故已消失。SMART 計數、PCIe、標籤、顯示設定、韌體版本、錄製摘要與關聯計數各有變更欄位。錄製比較不逐項比對時間序列。

`correlations` 以硬碟路徑、卷區所在實體磁碟或 PCI VEN/DEV 配對。相同晶片存在多個候選裝置、跨磁碟卷區或只有 RaidPort 編號時，保留原始事件，不強行指定磁碟。KP41 是查詢區間內的全機計數，SMART Unsafe Shutdowns 是裝置累計數。

### 採樣來源與限制

- 錄製使用 Windows 計數器及事件追蹤。HUD 使用獨立的透明 Win32 視窗，滑鼠點擊會穿透，不搶焦點，不掛接或注入遊戲，亦不需要 PawnIO。未針對個別遊戲的防外掛版本驗證相容性。
- 非提升權限、`--no-etw` 或 ETW 啟動失敗時，記錄 `degraded_reasons` 及 PDH 的 DPC 和 Interrupt 百分比。缺少 Present 時 FPS 保留空值。提升權限的終端機仍須視乎系統原則及事件來源。CLI 原有權限不會在錄製中途改變。
- ETW 採集 DXGI 或 DxgKrnl 的 Present 間隔，可反映應用程式提交節奏。實際顯示幀數可因合成、丟幀或多個交換鏈而異。1% Low 為最慢 1% 有效間隔（向上取整）的平均毫秒數取倒數乘 1000。切換進程時分開計算尖峰基準。ETW 使用命名即時追蹤，完成、取消或 Rust 展開堆疊時執行 STOP。強制終止程序時無法保證執行清理。啟動前只會回收同 PID 名稱且 GUID 相符的殘留追蹤。
- `gpu_vram_usage_bytes` 與 `gpu_vram_budget_bytes` 來自 DXGI，範圍是診斷程式本身。`gpu_adapter_dedicated_bytes` 是以 LUID 配對的全卡專用顯存用量，與同卡容量比較。兩種比例各自計算。多卡系統優先讀取首張獨顯的溫度及顯存。3D/Copy 按目標 PID 彙總。Hotspot 有同時採樣的精確數據時，溫差於取整前計算。
- PDH 使用英文計數器。`cpu_available`、`paging_available` 及背景進程的可用性旗標為 false 時對應數值無效。CPU 效能下降以之前 2 秒的有效正值為基準。`Page Reads/sec` 是每秒分頁讀取次數。靜態 `RamBaseClock` 只於首個樣本標記一次，與實測分頁峰值分開辨認。
- 錄製前讀取基線，結束後查詢起止時間前後各 2 秒內新增的 Display 4101、LiveKernelEvent 141/117、stornvme 129 及 disk 153。每個事件僅對齊最近的一個樣本。時間相近只代表同時出現。
- `config.toml` 跟隨執行檔。範例所列的 `[session]` 參數與各項閾值可調整，`[storage].block_timeout_ms` 預設每次區塊讀取 3000 ms。既有的頂層 `days`、`format` 及舊溫度參數仍可使用。

### 程式介面

`diag_core::DiagController` 的 `start_snapshot`、`start_surface_scan`、`start_session_record` 返回獨立的 `TaskHandle`。從 `events` 接收 `DiagEvent`。錄製時依 `offset_ms` 更新即時尖峰，最後以 `Session` 的重播結果為準，包含延後送達的 ETW 和事件記錄。呼叫 `cancel()` 發出停止訊號，`join()` 等待資源釋放。捨棄未完成的 handle 也會取消並等待。

## 顯卡、螢幕與平台

```powershell
.\diag-cli.exe gpu
.\diag-cli.exe platform
.\diag-cli.exe platform --include-disabled
.\diag-cli.exe platform --with-gpu
```

`gpu` 顯示實體顯卡及啟用中的輸出路徑。`platform` 顯示 BIOS、主機板、每個記憶體插槽、平台開關、問題裝置及最近 24 小時的 PnP 記錄。兩個命令都只讀取資料，預設輸出表格到終端機。`--with-gpu` 同時採集兩組資料。表格的 `-` 和 JSON 的 `null` 代表缺少讀數，感測器回報的零值與缺失分開記錄。若整個來源無法讀取，查看 `*_complete`、`smbios_available`、`log_accessible`、`warnings` 和 `permission_warnings`。

### 保存快照及比較

```powershell
.\diag-cli.exe gpu --format json --out data\snapshots\gpu.json
.\diag-cli.exe platform --format table --out data\snapshots\platform.txt
.\diag-cli.exe platform --with-gpu --format json --out data\snapshots\before.json
# 第二次採集時使用另一個檔名
.\diag-cli.exe platform --with-gpu --format json --out data\snapshots\after.json
.\diag-cli.exe diff data\snapshots\before.json data\snapshots\after.json
```

- 路徑以執行檔目錄為基準。`--out` 寫入 UTF-8，同名檔案在成功寫入後替換。JSON 是 schema 1 的 `SystemSnapshot`，包含 `gpu`、`platform` 或兩者。快照可包含 PnP 執行個體 ID、螢幕路徑和零件編號。
- `diff` 的 `gpu_changes`、`display_changes`、`platform_changes` 每筆列出 `target`、`field`、`old`、`new`。兩份快照都有同一模組時才比較，空陣列代表沒有差異。標籤以單項增減記錄。裝置問題按執行個體識別，`problem_code` 由空值變成代碼表示新增，反向表示不再列出。
- 顯卡優先用 PnP 身份配對，螢幕優先用裝置路徑。重新開機導致 LUID 改變、單純改變排序、溫度或功耗波動均不會單獨構成配置差異。比較包含驅動、PCIe、主畫面接駁、解析度、更新率、HDR、BIOS、RAM、開關、電源計劃和問題碼。未完成的裝置清單不會被當成全數移除。

### 顯卡與螢幕讀數

| 欄位 | 讀取及判定方式 |
| --- | --- |
| 顯卡身份 | DXGI 排除軟件轉譯器。以 PCI 裝置路徑核對間接顯示驅動，同一張卡的其他識別碼保存在 `alias_luids`。透過 DXCore、KMT 及 PCIe 屬性區分內顯與獨顯。WDDM 來自 GDI32 的 KMT 驅動模型查詢。 |
| VRAM | [DXGI 本機記憶體區段](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/ns-dxgi1_4-dxgi_query_video_memory_info) 的 `ProcessUsage/Budget` 是本次診斷程序的使用量和預算，範圍不包括其他程序。預算大於 0 且比率達 95% 時標示 `VramSpillover`。 |
| PCIe | Current / Max 是裝置端 CfgMgr32 回傳的世代及通道數。另列 NVIDIA NVML 即時樣本 `telemetry.nvml_pcie_link` 供交叉核對。兩個來源的採樣時刻和最大值定義可以不同，標籤以 CfgMgr32 為準。任一項下降會記錄 `is_downgraded`。世代下降另記 `speed_downgraded`，只有通道數少於上限才標示 `InterfaceLink`。 |
| 溫度及風扇 | NVIDIA 使用 NVML，AMD 可用時讀取 ADL2 PMLog 的晶片功率與感測器。無法取得時回退到 `DxgiOnly`。核心和熱點同時有效且相差至少 20°C 才標示 `ThermalDeltaHigh`。核心達 75°C 且風扇 RPM 或百分比為零時標示 `FanStall`。`GpuIdle` 和 `ApplicationsClocksSetting` 本身不觸發 `ThrottleActive`。 |
| 螢幕 | 每條啟用路徑各列一行。Current 保留分數更新率，Max 是目前解析度下 GDI 模式清單的最高整數 Hz。Max 高出至少 5 Hz 才標示 `RefreshRateMismatch`。同時存在獨顯而主畫面連到已識別的內顯時標示 `OutputOnIgpu`。 |
| HDR、VRR、MPO | HDR 依次顯示支援和啟用狀態。VRR 的 Supported / AtMode 分別表示螢幕支援、目前模式可用。MPO 為 DXGI 輸出能力，`MPORegistryDisabled` 獨立記錄 DWM 的 `OverlayTestMode` 是否為 5。 |

### NVIDIA 熱點及 VRR 資料來源

`gpu --format json` 和 `platform --with-gpu --format json` 均保留以下證據。驅動查詢狀態碼 0 代表成功，空值代表沒有該項回傳。NVML 和 NVAPI 採用不同的錯誤碼。

- **熱點**　優先讀取 NVML 的 `NVML_TEMPERATURE_GPU_MAX`。這個感測器代碼在 [NVML v615](https://docs.nvidia.com/deploy/nvml-api/620/change-log.html) 加入。較舊驅動可能對代碼 1 回傳 `NVML_ERROR_INVALID_ARGUMENT`（2）。當核心讀數有效，而熱點介面缺失、參數不獲接受或驅動回報不支援時，程式會嘗試 NVAPI 唯讀溫度通道。權限失敗不會觸發這條後備路徑。
- **通道核對**　`telemetry.hotspot_source` 為 `NvapiThermalChannels` 時，程式使用與 [LACT 的熱感測通道](https://github.com/ilya-zlobintsev/LACT/blob/master/lact-daemon/src/server/gpu_controller/nvidia/nvapi.rs#L452-L537) 相同的未公開 V2 介面。僅接受唯一對應顯卡 LUID、有效的核心與熱點通道類型、索引及遮罩。通道無法核對時保留 `null`，不以固定通道編號或估算溫差填補。
- **溫度精度**　`telemetry.hotspot_probe` 保存各次查詢狀態碼、NVML 原始核心溫度和可用的 NVAPI 通道編號。同一批次的 `core_q8`、`hotspot_q8` 除以 256 即為攝氏溫度。表格顯示至小數點後兩位，溫差判定使用未取整的配對樣本。為兼容舊版，JSON 的 `core_temp_c`、`hotspot_temp_c` 仍為整數，`thermal_delta_c` 為兩整數之差。
- **VRR**　`displays[].vrr_supported` 表示驅動在當前連接偵測到的螢幕能力。有效的 [NVIDIA 通用螢幕能力](https://docs.nvidia.com/nvapi/struct__NV__MONITOR__CAPS__GENERIC.html) 回傳可確認支援或不支援。`vrr.currently_capable` 表示在目前顯示設定下可用，與遊戲是否正在使用 VRR 分開。原始能力及[運行狀態](https://docs.nvidia.com/nvapi/struct__NV__GET__VRR__INFO__V1.html) 分別保存在 `vrr.capabilities_flags` 和 `vrr.state_flags`。
- **缺少 VRR 證據**　`vrr.edid=false` 只表示校驗通過的 EDID 沒有已識別的 VRR 宣告。缺少能力封包時，EDID 的明確宣告或驅動的正面運行證據仍可確認支援。單憑 60 Hz、狀態位元全零、查詢失敗或互相矛盾的證據，都不會輸出不支援。

### 平台讀數

- BIOS、主機板及 RAM 來自 SMBIOS Type 0、2、17。只有單條已安裝且有至少兩個插槽時標示 `SingleChannel`，這是插槽數量判定。已裝模組之間有已知容量、料號或額定速度差異時標示 `DimmMismatch`。DDR4 運行速度 ≤ 2400、DDR5 ≤ 4800 MT/s，且額定速度高於運行速度時標示 `RamBaseClock`。未從料號推算 XMP 速率。
- ReBAR 是從獨顯獲分配的最大連續 64 位元記憶體窗口推斷，達 2 GiB 或該顯卡 VRAM 的一半為真。沒有獨顯或證據不足時保留空值。VBS 與記憶體完整性（HVCI）分別判定。平台讀不到運行資料時，單獨的設定值會標為 `HVCI:ConfigurationOnly`。展開「HVCI 診斷證據」可核對 Device Guard、核心旗標、設定、機碼時間和保留的 CodeIntegrity 事件，分辨已關閉或已設定啟用但未運行。Vanguard 對記憶體完整性的限制參閱 `VAN: RESTRICTION: 5`。`VAN9005` 涉及 VBS 所需的 TPM 2.0 及 UEFI。詳見[就緒檢查](docs/phase6.md)。Fast Startup 讀取 `HiberbootEnabled`，電源計劃顯示系統提供的本地化名稱和 GUID。
- 問題裝置只統計現存而有非零問題碼者。`--include-disabled` 加入 Code 22，單獨停用不觸發 `DeviceProblemCode`。
- `UsbPnpChurn` 匯總 Kernel-PnP 411、420、同一裝置相連的重新啟動 410 及 USBHUB3 警告或錯誤。單次正常啟動 410 不計。System 219 保留於裝置歷史及驅動時間軸，單獨的載入警告不計作斷連。前十個裝置按事件數排序，單一裝置達 5 筆時標示。單位是事件筆數，無法直接換算實體拔插次數。部分日誌無法存取時保留可取得的記錄，並設 `log_accessible=false`。

## 離線互動報告

執行以下命令讀取目前的裝置資料，產生一個獨立 HTML 檔案。查詢不會啟動自檢或表面掃描。

```powershell
.\diag-cli.exe storage report
```

開啟 `data\snapshots\storage.html`。點選磁碟或以左右方向鍵切換，查看健康分數、溫度、使用量、SMART 屬性、介面速率及自檢結果。右上角可列印已選裝置。這是產生當時的快照，更新資料需重新執行命令。若要保留舊報告，使用 `--out data\snapshots\storage-02.html` 指定另一個檔名。

亦可直接將現有的掃描存檔轉成區塊圖，毋須連接原磁碟。以下範例自動選用最近更新的本機存檔。

```powershell
$scan = Get-ChildItem -LiteralPath .\data\scans -Filter '*.bin' -File |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if ($scan) {
    .\diag-cli.exe storage report --checkpoint $scan.FullName
}
```

開啟 `data\snapshots\surface.html`。區塊圖顯示每格等級，可按等級篩選、切換上一格或下一格、輸入格號，或在圖上用方向鍵移動。下方色帶放大所選範圍。格號由 1 起算，偏移由 0 起算，首尾位元組均包括在內。區間代表整格範圍，無法從中推斷單一失敗磁區。主掃描 100% 時仍可能有區塊等待複驗。

報告用瀏覽器內建 JavaScript 顯示，毋須網絡、伺服器或外部資源。HTML 省略裝置序號和來源檔案路徑，仍包含型號、韌體或使用統計。JSON 和二進制掃描檔保留原有識別資料。輸出路徑必須在執行檔目錄內，副檔名為 `.html`，同名報告會在成功寫入後替換。

## 磁碟清單及 SMART

```powershell
.\diag-cli.exe storage list --format table
.\diag-cli.exe storage list --format json
$n = Read-Host 'PhysicalDrive index'
.\diag-cli.exe storage smart --drive $n --format json
.\diag-cli.exe storage selftest --drive $n
```

`Drive` 對應 Windows 的 `PhysicalDriveN` 編號。清單是 JSON 陣列，`smart` 和 `scan` 各輸出一個 `DriveStorageReport`。表格的 `-` 及 JSON 的 `null` 表示未能取得數值。`warnings` 保留個別來源的權限及格式錯誤。NVMe 讀取健康日誌、最近最多八筆錯誤描述、累計錯誤筆數及 PCIe 目前和最高連線規格。ATA 保留原始屬性，另列可取得的門檻值。F1 按每單位 512 bytes 換算，E7 / E9 採用正規化剩餘壽命的假設，有推算時附上標記。

### 自檢能力與日誌

`storage list` 的 SelfTest 欄優先顯示進行中的測試。`storage selftest` 不加 `--start` 時只查詢狀態。在 JSON 中，`supported` 表示已確認裝置支援自檢，`log_readable` 表示本次能否讀到歷史日誌，`null` 表示未查詢。`source` 記錄資料來源，`error` 保留失敗階段及可取得的 Win32 錯誤碼。

自檢期間 `progress_pct` 只顯示有效的裝置回報進度。NVMe 使用 06h 日誌的完成百分比，ATA 根據剩餘比例以 10% 為單位換算。閒置、剛發出要求或無法確認時為 `null`。ATA 屬性表同時列出六位元組原始值、正規化目前值、最差值及門檻值。原始值的單位可能因裝置而異。

| 狀態 | 意義 |
| --- | --- |
| `NoResult` | 日誌可讀，沒有可用的歷史結果，無法據此判定自檢通過。 |
| `Unsupported` | 裝置回傳的能力位元明確顯示不支援。 |
| `CapabilityUnknown` | 無法取得有效的能力資料，`supported=false` 表示尚未確認。 |
| `LogUnavailable` | 裝置支援自檢，但未能讀到有效日誌。ATA 如果另有明確的執行錯誤碼，會保留該錯誤碼。 |
| `UnsupportedBus` | 此匯流排未有可用的自檢查詢途徑。 |

NVMe 使用 [Identify Controller 的 OACS 第 4 位元](https://learn.microsoft.com/en-us/windows/win32/api/nvme/ns-nvme-nvme_identify_controller_data) 確認支援，`nvme_oacs` 保留原值。讀取 [06h 自檢日誌](https://learn.microsoft.com/en-us/windows/win32/api/nvme/ns-nvme-nvme_device_self_test_log) 時要求完整 564 bytes。裝置端查詢失敗時，再嘗試控制器端查詢。

ATA 優先透過 `SMART_RCV_DRIVE_DATA_EX` 讀取屬性、門檻及自檢日誌，使用同一個無資料讀寫權的查詢 handle。個別讀取失敗時才嘗試 [ATA pass-through](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntddscsi/ni-ntddscsi-ioctl_ata_pass_through)。僅屬性可再透過 `IOCTL_STORAGE_PREDICT_FAILURE` 取得。`ata_smart.source` 和 `ata_smart.threshold_source` 分別記錄兩者的來源。即使可以讀取日誌，啟動短自檢仍可能需要系統管理員權限。

## 磁碟速度測試

在「儲存裝置 → 速度測試」選擇實體磁碟、模式和輪次。可測全部或按左方單列測試，按 MB/s、GB/s、IOPS、μs 即時切換。開始前先看預計寫入量。一般已掛載磁碟預選標準讀寫。帶 MediaHealth 警告或無可用分區的磁碟預選僅讀取。

命令列預設僅讀取。標準讀寫需明確指定同碟掛載點，僅使用新建的臨時檔。兩種模式均與同一磁碟的表面掃描互斥。測試指令、預計寫入量、限制及驗收見 [磁碟速度測試與掃描圖](docs/storage-benchmark.md)。

## 唯讀表面掃描

全盤大方格和上方導覽條均按區間中最差的一格着色。按格展開 1:1 原始格，拖曳導覽條可定位。右方圖例可多選，按異常清單的格號會跳至原格。成功讀取耗時低於 NVMe 5 ms、SATA SSD 10 ms、HDD 30 ms 時，相對基準只會將等級調至優異或良好。讀取失敗仍需複驗。

以具有實體磁碟讀取權限的 PowerShell 執行，通常需要系統管理員權限。以下命令各自獨立，使用上一步選定的 `$n`。

| 動作 | PowerShell |
| --- | --- |
| 掃描已配置區域 | `.\diag-cli.exe storage scan --drive $n --mode allocated --format table` |
| 接續已配置區域掃描 | `.\diag-cli.exe storage scan --drive $n --mode allocated --resume --format json` |
| 全盤順序掃描 | `.\diag-cli.exe storage scan --drive $n --mode full --format json` |
| 指定溫度上限 | `.\diag-cli.exe storage scan --drive $n --mode allocated --temp-limit 60` |

- 掃描器只以 `GENERIC_READ` 開啟實體磁碟。讀取預設為 1 MiB，單次逾時 3 秒，緩衝區至少對齊 4096 bytes。若無法以無緩衝模式開啟，會嘗試緩衝模式並記錄 `BufferedFallback`。
- `allocated` 分頁讀取檔案系統配置點陣圖。未掛載、無權取圖或無法線性對應的分區改為讀取該區間，記錄 `BitmapFallback:起點-終點`。無法取得分區配置時可能退回全盤讀取。已掛載分區的配置可在掃描期間變動。
- 進度、平均 MiB/s、尚待複驗格數及溫度送往 stderr，結果送往 stdout。主掃描進度包含跳過區間，`bytes_scanned` 只計入主掃描實際嘗試讀取的位元組，不重複計入複驗。完整掃描摘要在 JSON 的 `scan` 欄位。
- 每 5 秒取溫度。預設 NVMe 70°C、SATA SSD 60°C、HDD 及未知介質 55°C，透過 `config.toml` 的 `[storage]` 設定。命令列 `--temp-limit` 優先。超溫暫停至低於或等於上限減 5°C，最長 30 秒。讀不到溫度時記錄 `TemperatureUnavailable` 並繼續。
- 首次失敗、逾時或 Severe 只進入待複驗名單。主掃描完結後每個待驗區間按 64 KiB 細分，各讀兩次。複驗在同一段首次失敗範圍再失敗，或同一細區塊兩次都失敗，才記錄 Damaged。單次未能重現的複驗錯誤記作 Severe 及 `VerificationTransientError`。已配置範圍的指紋不符時，保留待驗格、標記 `VerificationCoverageChanged` 並中斷，避免將不同位置的成功讀取當成複驗通過。
- 掃描後會重新讀取相同裝置的 SMART。未能核對身分或重新讀取時，保留之前的資料並標記 `SmartSource:BeforeScan`。讀取逾時後若無法唯一識別原磁碟，不自動重新開啟。

### 中斷及存檔

按 **Ctrl+C** 可中斷並保留最近完整格。約每 5 秒、進入複驗、中斷或完成時，程式會在執行檔旁的 `data/scans/<serial>.bin` 更新檢查點。重新執行相同模式並加上 `--resume`。已完成的檢查點會直接回傳結果，不加 `--resume` 則重新掃描並替換同一檔案。缺少序號或偵測到同序號裝置時，掃描檔改用裝置編號區分並停用續掃。無法從序號識別未同時連線且序號和容量相同的複製裝置。

版本 1 使用小端序，固定 76 bytes 的 `PCDIAGSC` 標頭，接 UTF-8 序號及每格一個 byte。編碼 0 至 7 依次為未掃描、Excellent、Good、Normal、Poor、Severe、Damaged、SkippedUnallocated。已處理位置內的 0 表示待複驗。尾段 `RS01` 保存抽樣、基準線及計數，最後四個 bytes 為 CRC32。寫入同目錄暫存檔並同步後才替換原檔。掃描期間使用獨立的 `.bin.lock` 防止另一個程序同時覆寫相同檢查點，關閉檔案時自動釋放。

首格完成前中斷不會覆寫舊檔。掃描有未完成的複驗時，存檔可在 CRC32 前附加 `RV01`，最多保存 512 格的已讀區間指紋及每格第一次失敗的讀取範圍。120,000 格、完整抽樣、基準線及 512 筆複驗資料的測試檔為 213,437 bytes。新版可讀舊版存檔。舊檔或超出上限的待驗格欠缺原始範圍，標記 `VerificationHistoryUnavailable`，只會在同一 64 KiB 細區塊連續兩次失敗時確認損壞。

### 裝置短自檢

不帶 `--start` 只讀狀態。以下命令會明確要求控制器啟動短自檢，並每 5 秒輪詢一次。啟動前會在同一控制 handle 比對裝置序號、型號、容量、介質及磁區大小。缺少序號或比對失敗時停止。Ctrl+C 只停止輪詢。支援情況由裝置、驅動及存取權限決定。

```powershell
.\diag-cli.exe storage selftest --drive $n --start --poll --format json
```

Windows 對 ATA pass-through 與 NVMe 自檢控制碼要求讀寫存取權。程式以獨立封裝的控制 handle 傳送固定 SMART 資料讀取或短自檢指令，沒有原始磁碟寫入、格式化、修復或任意傳輸命令。自檢可由硬體更新內部測試記錄。原始讀取取消後若驅動仍未確認完成，會關閉該 handle，保留未完成的緩衝區及事件直至完成或程序退出，兩個請求持續未完成即停止該次掃描。

### 分級與計數

- SMART 關鍵資料不足時附上 `Health:IncompleteSmart` 並省略 Good 或 Excellent 分數。所有已知介質都要有溫度。NVMe 另需耗用百分比、備援及其門檻，ATA 另需 05 / C5 / C6，HDD 還需 0A，SATA SSD 還需耗損資料。已確認的損壞、較差評級及獨立異常標籤仍會保留。未完成的掃描只採用已確認失敗，不採用局部延遲作為整碟表現。
- `InterfaceLink` 對應 C7、PCIe 降速／縮窄或已綁定的 WHEA 17。`MediaHealth` 對應 NVMe critical warning、媒體錯誤、可用備援低於門檻、SSD 耗用達 80%、ATA 05 / C5 / C6 或複驗確認損壞。SSD 另以 `StorageResetError` 提示掉盤／逾時等穩定度事件。三項可同時亮起。
- SSD 綜合分數由 SMART 基準減去實測掃描扣分和事件扣分，最低為 0。基準沿用 P3L-Strict 的耗損、完整性權重及乘數，未掃描時保留掃描項的 20 分，不把未量度的延遲當成缺陷。NVMe 嚴重警告、備援低於裝置門檻或耗用達 80% 時，基準最高為 39。這是工具的風險分級，並非剩餘壽命百分比。SMART 資料不足時請先看 `smart_score_available`，避免把未知讀數當成零分。
- 只對已綁定至該碟的事件扣分。首次 stornvme 129 扣 15、disk 7 扣 20、disk 11 / 51 各扣 10、disk 153 及同一事故的 KP41 各扣 5，同類每多一次再扣 5。只見全機 KP41 或無法識別磁碟的 RaidPort 不扣分。SMART 完整且未觸發硬體異常時，純事件合計最多扣 35 分，已確認的掃描損壞仍然計分。請在「儲存裝置」或完整快照檢視事件扣分，獨立 SMART 查詢沒有 Windows 事件資料。
- P3L-Strict 的原始量測欄位仍會保留。若沒有可用的 1 MiB 樣本，亦沒有確認失敗，原始掃描分採用預設值 65。使用最近 128 個正常格的中位數作比較，1 MiB 樣本最多保留 10,000 筆。慢樣本比例為耗時大於三倍 P50 的比例。慢格計數為 Poor 及 Severe。
- 原版 `VerifyAcceptance()` 第 2 組的參考值為 69，容差為 1。按原式 `41.25 × 0.40 + 100 × 0.40 + 65 × 0.20 = 69.5` 取整得 70（Caution）。測試同時核對原版容差和精確計算結果。
- HDD 分數由 100 開始，05、C5、C6、0A、確認壞格首次分別扣 10、30、55、10、60。計數每翻倍再扣 5，上限分別為 40、60、90、40、100。高於 55°C 每度扣 2，最多扣 20。Good、Caution、Warning 的下限分別為 95、75、50，低於 50 為 Danger。C7 不扣媒體健康分。

## 事件採集

```powershell
.\diag-cli.exe events --days 14 --format table
.\diag-cli.exe events --days 14 --format json --out data\snapshots\old.json
.\diag-cli.exe events --days 14 --format md --out data\scans\events.md
```

下一次採集時，另存一份 JSON 並比較。

```powershell
.\diag-cli.exe events --days 14 --format json --include-raw-xml --out data\snapshots\new.json
.\diag-cli.exe diff data\snapshots\old.json data\snapshots\new.json
```

- 所有 `events` 指令都會掃描 System、Minidump、LiveKernelReports 的 WATCHDOG 子樹及 WER ReportArchive。表格及 Markdown 只列事故。JSON 另含原始記錄、未配對檔案及採集狀態。
- 預設輸出至標準輸出。相對路徑從執行檔所在目錄起算。`--out` 僅寫入該目錄及其子目錄，不寫入 AppData，也不覆蓋程式的 `config.toml`。目錄可自動建立，同名輸出會於成功寫完後替換。
- 同目錄的 `config.toml` 的 `[events]` 可設定 `lookback_days = 14` 和 `format = "table"`。命令列參數優先。若無設定檔，預設為 14 日及表格。原始 XML 只在明確指定 `--include-raw-xml` 時寫入 JSON。
- `diff` 以事故 ID 比對兩份 schema 1 快照，列出前後摘要、新減舊的計數差及新增事故。若缺少事件報告，JSON 相容欄位仍以零代入並保留摘要的 null，應先檢查兩側摘要是否齊全。`--out` 使用 UTF-8。`diff` 亦接受帶 BOM 的 UTF-8 及 UTF-16LE JSON。

### 列出所有 WATCHDOG 檔案

下列命令同時讀取已合併及未配對的檔案，無須另外掃描。

```powershell
$r = (Get-Content -LiteralPath .\data\snapshots\old.json -Raw -Encoding UTF8 | ConvertFrom-Json).events
$dumps = @($r.ungrouped_dumps) + @($r.incidents | ForEach-Object { $_.related_dumps })
$dumps | Where-Object { $_.file_path -like '*\WATCHDOG\*' } |
    Select-Object timestamp_utc, file_name, file_size_bytes, bugcheck_code, bugcheck_name, parse_error
$r.summary.permission_warnings
$r.collection_errors
```

## 計數及資料範圍

- 採集時間以 UTC 記錄。System 透過 wevtapi 的結構化 XPath 限制時間、來源、ID 及指定等級。User32 1074 只計入正常關機，未配對的 EventLog 6008 保留在 `ungrouped_events`。
- 每筆證據最多使用一次。依次處理 Kernel-Power 41、BugCheck 1001、LiveKernelEvent 141 / 117 / 193、WHEA 18。時間窗包含錨點前 60 秒及後 10 秒的邊界，同類錨點重疊時選時間最近的一個。相關記錄不延長時間窗。
- 各次 Kernel-Power 41 分開計數。藍畫面證據優先於電源按鈕，其次是斷電前的 GPU 或 WHEA 17、WHEA 18，最後是突然斷電。只有 Minidump 或 BlueScreen WER、沒有錨點時，保留於 `ungrouped_dumps` 或 `ungrouped_wer`。
- 表格頂部按標籤計數，一宗 `ForcedPowerOff` 可同時帶有 `GpuTdr`。JSON 的 `summary.by_category` 每宗事故只計一次。權限不足的來源列入 `summary.permission_warnings`，其餘採集錯誤列入 `collection_errors`。
- System 事件以原始記錄編號、來源、事件 ID 及時間識別。若缺少記錄編號，改用等級及排序後欄位的固定雜湊值。切換原始 XML 選項不影響事故 ID。由 WER 觸發的 GPU 事故會優先顯示相符的 WATCHDOG 檔名。
- Minidump 只讀取 `%SystemRoot%\Minidump\*.dmp`，WATCHDOG 從 `%SystemRoot%\LiveKernelReports\WATCHDOG` 遞迴讀取。掃描不跟隨重新分析點。每份 dump 最多讀取前 4016 bytes。依 Windows SDK 10.0.26100.0 的 `um/mindumpdef.h` 核對 x64 `DUMP_HEADER64`，簽名為 `PAGEDU64`，代碼位於 `0x38`，四個 64 位元參數位於 `0x40`、`0x48`、`0x50`、`0x58`，時間位於 `0xFA8`。其他格式保留檔案資訊及 `parse_error`。WATCHDOG 可從檔名的完整代碼補充資料。
- `%ProgramData%\Microsoft\Windows\WER\ReportArchive` 只讀取資料夾名稱含 LiveKernelEvent 或 BlueScreen 的 `Report.wer`，支援 UTF-16LE BOM 及 UTF-8。單檔上限 4 MiB，超出會記錄 `WerTooLarge`。Dump 及 WER 優先採用內嵌時間，缺少或年份超出 1970 至 9999 時使用最後修改時間。

## 從原始碼建置

在工作區根目錄以 x64 MSVC Rust 工具鏈執行。建置時靜態連結 C 執行階段，輸出為 `target\release\diag-ui.exe` 和 `target\release\diag-cli.exe`。

```powershell
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo build --release --workspace
```

在 PowerShell 執行 `.\scripts\package.ps1` 可完成格式檢查、測試、Clippy、Release 建置、PE 子系統及版本檢查、打包與解壓雜湊核對。腳本比對命令列版本、兩個執行檔的 Windows 版本資源及桌面 Manifest。更新 `dist\pc-diag` 時保留已存在的 `config.toml` 和使用者資料。

| `dist` 發行檔 | 內容 |
| --- | --- |
| `pc-diag-windows-x64-user-mode.zip` | 固定由乾淨目錄建立，僅含兩個執行檔、說明書、範例設定及空白資料夾。無 SYS、DLL 或 BIN |
| `pc-diag-windows-x64.zip` | 與上列相同，保留原有檔名供既有使用者下載 |

兩份 ZIP 均有同名 `.sha256`。使用 `Get-FileHash .\pc-diag-windows-x64-user-mode.zip` 可核對檔案。若要確保程式目錄內完全沒有舊驅動，請把純使用者模式版本解壓到新資料夾。

`crates/diag-model` 不依賴 Win32，可獨立執行 `cargo test -p diag-model`。`crates/diag-events` 提供 `scan`、`parse_event_xml` 及 `correlate`。`crates/diag-storage` 負責裝置查詢、健康評分、唯讀掃描和續掃存檔。`crates/diag-gpu` 採集顯示卡及螢幕。`crates/diag-platform` 採集韌體、平台開關及裝置狀態。`apps/diag-cli` 處理參數、檔案及顯示。 `crates/diag-session` 採樣並重播時間序列。`crates/diag-core` 管理背景工作、事件關聯、偏好和匯出。`apps/diag-ui` 提供桌面介面。
