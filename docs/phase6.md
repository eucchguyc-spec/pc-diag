# Phase 6　時間軸、代碼與就緒檢查

## Windows 實機驗證

解壓縮後在兩個執行檔所在資料夾開啟 PowerShell。CLI 預設使用目前權限。時間採用 UTC。下列查詢直接輸出至終端機，不建立報告檔。

```powershell
.\diag-cli.exe timeline --days 14
.\diag-cli.exe lookup 0x141
.\diag-cli.exe lookup KP41
.\diag-cli.exe lookup VAN9003
.\diag-cli.exe lookup "VAN: RESTRICTION: 5"
.\diag-cli.exe valorant
```

| 操作 | 預期結果 |
| --- | --- |
| `timeline --days 14` | Timestamp、Delta、Lane、Source、Summary。未指定錨點時 Delta 顯示「—」。 |
| `lookup 0x141` | LKE 0x141，VIDEO_ENGINE_TIMEOUT_DETECTED。 |
| `lookup KP41` | 異常重啟規格。沒有事件參數時保留通用定義。 |
| `lookup VAN9003` | Secure Boot 規格、常見成因及檢查位置。 |
| `valorant` | 十項平台預檢、參考碼、Vanguard 服務、遊戲程序與 PawnIO 驅動快照。可用 `--watch` 記錄變化。 |

### 錨點與篩選

在系統事件展開事故後選「時間軸定位 T0」，以原生頻道與記錄號優先定位，再使用同一事故 ID 的關聯資料。切換快照時自動取消舊定位。時間軸搜尋只移動視窗與選取列，保留既有 T0 及前後其他記錄。搜尋 `#6947` 不會誤中 `#69470`，多個頻道有相同記錄號時可加上頻道。按 T0 時間可重新顯示曾被篩選隱藏的錨點。

「快照比較」的 JSON 會在兩邊都有事件報告時附上 `event_scope`。原有 `new_incidents` 仍按事故 ID 去重，表示只在 B 看見的記錄。介面與文字報告會標示時間早於或等於 A 擷取時間的歷史事故。比較摘要會指出資料覆蓋不足、時間範圍不同或 B 較早的情況。

```powershell
$t = .\diag-cli.exe timeline --days 14 --format json | Out-String | ConvertFrom-Json
$t.channel_warnings
$t.lane_counts
$point = $t.entries | Where-Object source -eq 'User32 1074' | Select-Object -Last 1
if (-not $point) { $point = $t.entries | Select-Object -Last 1 }
if ($point) {
    .\diag-cli.exe timeline --days 14 --anchor $point.id --lanes boot,update,driver
    .\diag-cli.exe timeline --days 14 --anchor $point.id --errors-only --format md
}
.\diag-cli.exe timeline --days 30 --lanes boot,update,driver,bsod,gpu,storage,whea,app,usb --format json
```

- `--anchor` 採用同一資料區間的 `entries[].id`。先定位 T0，再篩選泳道。錨點在可見範圍外仍保留時差。記錄已輪替或超出查詢區間時回報錯誤。
- `--errors-only` 保留 Error 與 Warning。JSON 在指定錨點時另列 `anchor_id` 和以 ID 為鍵的 `deltas`。CLI 按 UTC 由舊至新排列，重新統計篩選後的泳道及群集。
- `System`、`Setup`、`Application` 及 `Microsoft-Windows-Kernel-PnP/Configuration` 分別查詢。權限不足或頻道停用時檢視 `channel_warnings`，零筆記錄須連同來源狀態判讀。
- `User32 1074` 依可執行檔檔名及指定原因碼分類。保留原始程序、原因、關機類型及使用者。語系不影響分類。更新重開與程式閃退即使位於同一群集，仍須分別核對事件證據。
- 同一已識別磁碟在 5 秒內超過 10 筆 `disk 153` 警告時，保留首尾、`BurstCount` 與起迄時間。原始清單保留於完整快照的 `events`。密集標記僅合併畫面像素。明細表可逐項選取其餘記錄。

### 原生跳轉與 EVTX 驗證

時間軸的「開啟 #編號」對應該行的頻道及 Windows 記錄編號，會同步更新右側詳情並保留 T0。來源旁的事件識別碼（Event ID）表示種類。記錄編號（EventRecordID）用來定位該頻道中的一筆記錄。時間軸按 UTC 排序，桌面版預設顯示本機時間，左下角可切換 UTC。香港時區的 `04:12:43.643 UTC` 對應 `12:12:43.643 +08:00`。若 Windows 清單只顯示整秒，可在「詳細資料 → XML 檢視」核對 `TimeCreated` 的 `SystemTime`。切換時區不會改動 T0、記錄編號或匯出值。兩筆時間接近的事件未必有相鄰的記錄編號。

原生記錄明細並排列出兩種時間，所選時區排在前面。「複製記錄號」會複製 Windows EventRecordID，右鍵可選擇複製程式內部的時間軸 ID。若要精確對照，先確認頻道及記錄編號，再查看 XML 內的 UTC 時戳。

缺少更具體證據的 Kernel-Power 41 會顯示「非正常關機」。快照沿用 `SuddenPowerLoss` 分類，該名稱無法證實供電中斷。

| 操作 | 開啟內容 |
| --- | --- |
| 時間軸右側「只看這筆」，或右鍵選單的單筆選項 | 只含指定記錄的 EVTX。適合要核對某一條事件時使用。 |
| 「開啟 #編號」或「事件檢視器」 | 同頻道內 RecordID 前後各 5 號，最多 11 筆。Windows 自行選取初始列。 |
| 右鍵開啟即時頻道 | 複製記錄編號，開啟完整頻道。 |
| 從具體事件按代碼 | 查詢面板保留該筆記錄的位置。Ctrl+K 全域查詢只提供可確定的頻道。 |
| 檔案、裝置與服務 | 定位本機 DMP 或 Report.wer、開啟指定裝置內容或 Vanguard 異常項目的服務主控台。 |

以下範例使用本機最近一筆 System 記錄。第一個命令只輸出已驗證的檔案，第二個命令開啟單筆，第三個開啟即時頻道。

```powershell
$e = Get-WinEvent -LogName System -MaxEvents 1
.\diag-cli.exe open-event --channel System --record-id $e.RecordId --context 0 --export-only
.\diag-cli.exe open-event --channel System --record-id $e.RecordId --context 0
.\diag-cli.exe open-event --channel System
```

程式以 EvtExportLog 擷取記錄，再透過 EvtQuery 在檔案中核對指定編號。讀取失敗或記錄已輪替時，開啟即時頻道並顯示 `fallback_used=true`。指定 `--export-only` 後不會啟動任何視窗，失敗時會回傳錯誤。舊快照沒有原生位置欄位時不提供精準跳轉。

EVTX 只寫入程式目錄下的 `data/tmp_views`。寫入前清理已超過 24 小時及超出最近 20 個的程式暫存檔。若原檔被佔用，改用帶有 `.view1` 等後綴的暫存檔，已鎖定檔案留待下一次清理。事件可能包含個人或裝置資料，分享前請先核對。

### 離線參數

```powershell
.\diag-cli.exe lookup KP41 --p1 0 --p2 0 --p3 0
.\diag-cli.exe lookup 0x124 --p1 4 --format json
.\diag-cli.exe lookup "User32 1074" --p1 80020003
.\diag-cli.exe lookup "NVMe CriticalWarning" --p1 0x5
.\diag-cli.exe lookup "NVML ThrottleReasons" --p1 0xC --english
.\diag-cli.exe valorant --format json
```

`--p1` 至 `--p4` 均採十六進位。KP41 的前三個參數依次對應 BugcheckCode、PowerButtonTimestamp、SleepInProgress。上列為測試輸入。[雙語字典、數值解釋及查證來源](phase6-catalog.md)

## VALORANT 啟動觀察

平台評分沿用十項檢查。兩個 Vanguard 服務均未安裝時維持 Info，啟動證據會另行顯示未能驗證。只有確認兩者正在運行且啟動設定可讀、未停用時，服務項才會顯示 PASS。按需啟動的服務尚未運行可以是正常待命。服務缺失、查詢權限不足、暫停及狀態轉換中會分開顯示。平台欄的 VAN 代碼只供查閱，並非讀取自遊戲。

1. 如已安裝遊戲，先關閉 pc-diag 內的核心感測器，記下開關狀態。用 `diag-cli valorant --watch 60` 開始觀察，按平常方式啟動遊戲，記下能否進入主選單和實際錯誤訊息。
2. 正常退出遊戲，待主程序消失。開啟感測器，確認溫度等讀數持續更新，再以相同條件重複。需要保存結果時可執行 `diag-cli valorant --watch 60 --format json > sensors-on.json`，另一次使用不同的檔名。
3. 這組對照只改變 pc-diag 有沒有取樣。系統版 `PawnIO` 驅動可在兩輪均為 Running。不要為了測試停止、移除或修改 Vanguard 或其他安全服務。

程式只讀取 Windows 公開服務狀態及程序清單中的三個指定檔名，不開啟遊戲程序。每秒取樣一次，極短的轉換可能未被記錄。Riot Client、`VALORANT.exe` 啟動器及 `VALORANT-Win64-Shipping.exe` 主程序各自記錄。相同時間觀察到遊戲、Vanguard 和 PawnIO 只能說明它們當時同時存在。程序消失也可能是使用者正常退出。

JSON 的 `overall` 保持既有平台計分語意，`launch_observation` 對應初次觀察。連續觀察期間的轉換在 `watch.changes`，`incomplete_samples` 記錄資料不完整的樣本數。未觀察到的項目不代表測試通過。舊快照缺少新欄位時保留未知。

若 Riot 顯示 [VAN: INCOMPATIBLE SOFTWARE](https://support.riotgames.com/en-us/riot/performance/error-van-incompatible-software)，以訊息指名的檔案與路徑追查。若顯示 [VAN: RESTRICTION: 5](https://support.riotgames.com/en-us/riot/penalties/error-van-restriction-5/)，請另查記憶體完整性。電腦上裝有 PawnIO 或 HVCI 處於關閉狀態，都不能單獨證明驅動衝突。

## 設定與快照

既有 `config.toml` 缺少以下節時自動採用預設值。更新免安裝版時保留現有設定和 `data`。

```toml
[timeline]
include_app_crashes = true
include_usb_churn = true
cluster_gap_secs = 300
```

- 前兩項分別控制 Application 1000 / 1002 及 USB/PnP 變動。裝置配置與啟動仍屬驅動事件。相鄰事件相隔超過 300 秒才分群，等於門檻時保持同群。
- JSON 新增 `timeline` 與 `platform.valorant_readiness`。Markdown 含最近 100 筆時間軸、來源警告、就緒狀態表及異常項檢查位置。原始欄位可能包含帳戶、裝置識別碼、路徑和程序名稱。對外提供前須檢視。
- `diff` 只比較兩份快照同時具有的模組。就緒項目以穩定 ID 配對。時間軸比較前次擷取後的成功更新、套件安裝、驅動配置與新服務。排除 Staged、Absent、DeviceUpdated=false、僅啟動裝置及失敗記錄。擴大回溯日數不會把舊事件列為新增。
- 就緒條件依專案規則計分。未安裝 Vanguard 僅列 Info。Windows 11 的 HVCI 關閉列 Warn。若 Vanguard 要求記憶體完整性，但無法驗證其運行，參閱 [VAN: RESTRICTION: 5](https://support.riotgames.com/zh-tw/riot/penalties/error-van-restriction-5/)。[VAN9005](https://support.riotgames.com/zh-tw/riot/client/error-van-9005/) 涉及 VBS 所需的 TPM 2.0 及 UEFI。程式只在 VBS 已設定但未運行且有相關韌體條件缺失時，才在 HVCI 列提示後者。這些連結不代表已發生遊戲錯誤。
- 在總覽或平台頁展開「HVCI 診斷證據」。CLI `valorant --format json` 的 `hvci` 與快照的 `platform.valorant_readiness.hvci` 共用相同資料。設定明確關閉（`OffBySetting`）、已設為開啟但尚未運行（`ConfiguredNotRunning`）及只確認未運行（`Off`）分開顯示。另有 `Running`、`AuditMode`、`ConflictingEvidence` 和 `Unknown`。機碼時間以 UTC 顯示，涵蓋整個機碼。跨版本比較保留可比的運行值，忽略舊說明文字和錯誤碼更正。
- HVCI 事件查詢涵蓋 CodeIntegrity/Operational 保留的 3087、3111、3074，獨立於時間軸日數。計數不等於不相容驅動數目。僅顯示最多八個相關驅動檔名。頻道停用、讀取不完整或權限不足時另列警告。
- [原生介面及相容性覆核](phase6-review.md)涵蓋查詢權限、降級、TBS、SCM、DMA Guard 與 Phase 5 舊快照。就緒檢查沒有安裝、修復或變更 Vanguard 服務的功能。

## UI 操作驗收

- [ ] 開啟 `diag-ui.exe`。按 Windows UAC 原則處理提升要求，確認頂部權限徽章及圖形視窗。切換繁中與英文。
- [ ] 總覽核對就緒摘要。展開全部檢查，切到平台頁確認同一批數值、PASS / WARN / FAIL / INFO、檢查位置及服務啟動類型。
- [ ] 開啟統一時間軸。切換 1h / 24h / 7d / 14d / 30d。超出現有擷取區間時等候重新擷取。確認 9 條泳道、圖例、UTC 軸與筆數。
- [ ] 滾輪在指標位置縮放，拖曳平移。按節點設定 T0，核對垂直線與正負時差。按明細列切換右欄，核對原始欄位。按 T0 時間返回錨點或清除 T0。
- [ ] 切換完整記錄與僅錯誤，隱藏個別泳道。按上一群、下一群核對群集編號和明細範圍。空範圍與端點按鈕須正確停用。
- [ ] 在系統事件、儲存、顯卡、平台與時間軸檢查可用代碼。停留顯示簡短說明，按下查看成因、位置及現場解碼。Ctrl+K 查 `141`、`VAN9003`、`43`，更改查詢後不得沿用舊參數。Esc 關閉。
- [ ] 匯出 JSON 及 Markdown。快照比較載入兩份 Phase 5 JSON，再比較 Phase 6 快照。核對就緒變更、更新及驅動記錄。只有一方具有的模組不列差異。

## FPS 視窗選擇器驗收

1. 開啟兩個屬於同一程序的視窗，確認預設清單只列較大的一個。以標題、不同大小寫的 exe、部分 PID 分別搜尋。勾選「顯示所有背景進程」後檢查背景程序，再切回視窗模式。
2. 用「點選視窗」預覽另一個應用程式，按 Esc 或右鍵取消，原有目標應保留。再次啟動，左鍵點選後檢查標題、exe 與 PID。
3. 按「3s 鎖定前景」後切換至遊戲。倒數結束後切回診斷程式，目標應保持鎖定。若視窗由 `ApplicationFrameHost.exe` 託管，核對顯示的 PID 屬於內容程序。找不到內容程序時略過該視窗。
4. 讀取舊錄製時缺少 `target_window_title` 應視為空值。以「自動 · 前景視窗」或背景程序重新選擇時，舊標題應清除。

下列第一個命令在本機檢查可見視窗、去重排序及前景倒數，只輸出統計與驗證結果。後兩個除錯版命令使用模擬視窗資料，在 `target/debug/data/qa` 儲存程式畫面，不會擷取桌面或啟動錄製。

```powershell
cargo run --offline -p diag-session --example window_picker_check -- --countdown
cargo build -p diag-ui
.\target\debug\diag-ui.exe --allow-unelevated --verify-ui --verify-picker
.\target\debug\diag-ui.exe --allow-unelevated --verify-ui --verify-picker --verify-small
```

## 工程驗收

```powershell
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --workspace
.\scripts\package.ps1
```

加入[儲存裝置升級](storage-benchmark.md)、[統一硬體監控](kernel-sensors.md)、[CPU 縮缸檢測](cpu-diagnostics.md)、[裝置與驅動程式](devices-drivers.md)及 [FPS 視窗選擇器](windows-qa.md#fps-視窗選擇器)後，0.3.0 工作區共 733 項測試，全部通過，無略過。Clippy 全目標零警告。Windows x64 Release 編譯成功。封裝腳本檢查 PE 子系統、內嵌 Manifest、離線解碼、檔案清單及解壓後的雜湊。

除錯版繪圖測試採用 30 日、九泳道、120,000 筆模擬記錄。略過 30 幀暖機，統計 300 幀。此模式不採集硬件、不儲存視窗設定。

```powershell
cargo build -p diag-ui
.\target\debug\diag-ui.exe --allow-unelevated --verify-timeline
```

本機 Windows x64、150% 顯示比例，兩輪除錯版平均 96.26 及 91.40 FPS。第二輪幀間隔中位數 10.636 ms，第 95 百分位 13.351 ms。數值反映本次硬件與負載。已在 1320 × 860 繁中及 960 × 580 英文視窗檢查主要頁面、T0 與快查視窗。一般權限實機測試不涵蓋提升後的 EFI 交叉讀取、UAC 同意畫面或遊戲登入。
