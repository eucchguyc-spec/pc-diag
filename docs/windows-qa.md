# pc-diag 0.9.1 · Windows 實機驗收

這是可重複執行的驗收清單。每一項都要在對應環境另記結果。未執行、硬件不具備、存取被拒和通過要分開記錄。離線測試成功只證明相關邏輯在測試輸入下成立。

新版儲存頁另見 [表面掃描與測速驗收](storage-benchmark.md)，包括可重現的繪圖測試與寫入量說明。

裝置頁另見 [USB 熱插拔及風暴測試](devices-drivers.md#實機熱插拔驗收)。核對事件請參考 [記錄編號與時間](phase6.md#原生跳轉與-evtx-驗證)。

## 準備與紀錄

- 分別準備 Windows 10 和 11 x64，記錄 OS 組建、介面語言、螢幕型號、縮放率、更新率、GPU 與驅動版本、連接方式、儲存控制器及磁區大小。先在一般使用者權杖測試，再於使用者同意後測試 Admin。
- 用全新、受信任、可寫入且含中文與空格的本機目錄解壓縮。保留原件，只在獨立副本試驗壞檔或重啟。開啟 UAC 前確認程式來源及 SHA-256。以同一帳戶、同一顯示拓撲、同一事件天數作對照。
- 每次測試記下項目編號、時間與時區、執行檔雜湊、權限、實際操作、預期與實測差異、系統錯誤碼、輸出位置及結果。報告可能含序號、使用者路徑、事件 XML、進程名稱和 PID，僅在本機保留原件。
- 增加磁碟負載、短自檢、拔插或強制結束前，先由設備擁有人確認目標、工作負載和時段。使用有備份的測試碟。不要拔除正在存取的儲存裝置或刻意製造過熱、斷電、TDR 及媒體故障。

## 自動測試覆蓋與未驗證範圍

| 範圍 | 已有自動測試及代表檔案 | 留給實機或後續測試的缺口 |
| --- | --- | --- |
| `diag-model` | `tests/{snapshot,hardware,storage,full_diff}.rs` 會比較舊版缺欄、序號替換、顯示卡身份、權限不全和 128 位元計數 | 混合不同機器的舊快照、韌體提供重複序號、超大檔載入耗用 |
| `diag-events` | `src/artifacts/tests.rs`、`src/correlation/tests.rs`、`tests/*.rs` 覆蓋 dump/邏輯時間窗、WER、來源過濾、去重、惡意與截斷 XML | 真實不同語系樣板、跨多日事件暴增、事件寫入延遲與頻繁輪替 |
| `diag-storage` | `src/native/tests.rs`、`src/scan/tests.rs`、`src/reader.rs`、`src/checkpoint` 覆蓋截短 SMART、逾時、取消、複驗、CRC、續掃及普通檔案上的 Win32 非同步讀取。`src/health/tests.rs` 保留五組 `verify_acceptance_*` | 真實 USB 橋接器、兩款 NVMe 的 OACS/06h、ATA 權限、硬件回報差異及驅動拒絕撤銷 I/O |
| `diag-gpu` | `src/display`、`src/nvapi`、`src/adapters` 測試 EDID、VRR 矛盾、溫度來源、LUID 配對和廠商 API 失敗 | 實際切換線材、多卡、睡眠喚醒、廠商驅動及舊 OpenGL 環境 |
| `diag-platform` | `src/smbios/tests.rs`、`src/system` 測試逐個位元組截斷、擴充欄位、容量溢位、裝置問題碼與按實例統計 PnP | 真實 BIOS 表格、只含內顯、日誌停用、插拔後的非同步裝置變更 |
| `diag-session` | `src/etw`、`src/pdh`、`src/rules/tests.rs` 測試遲到事件、進程消失、採集上限、尖峰、模擬停止失敗和資源釋放 | 需要 Admin 的實際 ETW 啟停、長時間高負載、不同遊戲呈現方式及強制終止 |
| `diag-core` | `tests/replay.rs`、`src/{security,preferences,surface,controller}.rs` 測試多卡與磁碟關聯、可攜輸出、引號、設定保護及熱力圖更新 | 跨權杖重新啟動、原生選檔器、慢速磁碟、顯示器改變和視窗關閉次序 |
| `diag-cli` | `src/tests.rs`、`src/storage/tests.rs`、`src/paths.rs` 測試命令列、JSON 編碼、輸出與路徑 | 互動終端的 UAC、Ctrl+C、完整檔案寫入與後台自動化 |
| `diag-ui` | `src/{shell,views,charts}` 的 egui 測試覆蓋中英文、窄窗、導覽、缺資料、12 萬格和長波形 | 實際字型、DPI、拖曳、螢幕呈現速度、系統同意畫面與無黑窗啟動 |

本次 Audit C 新增的 `crates/diag-events/tests/evidence_boundaries.rs` 逐個 UTF-8 字元邊界截斷，檢查錯誤實體、CDATA、系統記錄識別、跨年不同時區的前 60 秒與後 10 秒邊界，並檢查剛好超出 100 ns 的事件，亦將 4,096 個同時到達的 disk 153 各複製一次後驗證去重。`crates/diag-storage/src/checkpoint/tests/timing_files.rs` 另驗證錯配或遺失的時間檔、CRC 正確但數據不可能的檔案、重試區間、未對齊磁區的幾何資料及接近 `u64::MAX` 的模擬容量。這些是可重現的定向變異測試。本輪未執行長時間覆蓋率導向的模糊測試或驅動故障注入。

## A　啟動、權限與可攜性

| 編號 | 操作 | 驗收條件 |
| --- | --- | --- |
| A1 | 在標準 UAC 原則、未提升的檔案總管雙擊發行版 `diag-ui.exe`，第一次取消，第二次同意或由獲授權帳戶輸入憑證 | 取消後不開啟診斷視窗，沒有重複提示。獲准後只有一個主視窗，顯示 Admin，無額外黑底主控台。已提升父程序或企業原則可能改變提示，另記環境 |
| A2 | 在原始碼根目錄先 `cargo build -p diag-ui`，從未提升的互動終端執行 `.\target\debug\diag-ui.exe --allow-unelevated` | 顯示黃色 Limited，不彈 UAC。可存取來源仍有值。敏感項目若被拒，狀態或警告保留失敗原因。已提升權杖加此參數仍是 Admin |
| A3 | 在同一未提升、非 CI 終端執行 `.\target\debug\diag-ui.exe`，分別拒絕和同意 | 執行期保險只嘗試一次 `runas`，拒絕後退出，接受後由新程序顯示 Admin。Debug 的終端不計入 A1 |
| A4 | 在解壓目錄執行 `.\diag-cli.exe --no-elevate snapshot --save`，再於互動終端執行 `.\diag-cli.exe --elevate snapshot --save` | 首次以現有權杖執行。第二次如尚未提升，經 Windows 同意後在獨立程序執行。核對新 JSON，父程序成功啟動子程序不能證明採集成功 |
| A5 | 在未提升的終端執行 `.\diag-cli.exe --elevate snapshot \| Out-String`，再執行 `.\diag-cli.exe --elevate --no-elevate snapshot`。從原始碼目錄執行 `cargo test --workspace` | 重導向時出現 `Elevation=NonInteractive` 並失敗，互斥參數被拒，普通 Cargo 測試全程無 UAC。CI 不要以啟動發行版 GUI 作無人值守測試 |
| A6 | 在獨立空資料夾只放發行版 GUI，移動視窗、切換語言、匯出檔案、關閉及重開。另用既有 `config.toml` 副本重試 | 毋須安裝，偏好和資料寫入執行檔旁的 `config.toml` 及 `data`。先前事件天數和自訂設定值保留。以檔案及登錄活動記錄確認未自行在 AppData 或 Registry 保存設定，區分系統殼層和驅動自行維護的快取 |
| A7 | 在測試副本分別提供損壞 TOML、超過 1 MiB 的設定及不可寫入的輸出位置 | 壞 TOML 和過大設定有錯誤，內容不被偏好覆蓋。儲存失敗要可辨識，原有有效結果保留，沒有轉存到其他位置 |

發行版的 `requireAdministrator` 由 Windows 在 `main` 前處理，`--allow-unelevated` 無法跳過系統提示。Limited 對照使用 `asInvoker` 的 Debug 版本。可用 [Microsoft 應用程式資訊清單文件](https://learn.microsoft.com/en-us/windows/win32/sbscs/application-manifests) 核對執行層級和 DPI。靜態驗證要從最終 EXE 取出資源 #1，檢查 `uiAccess="false"`、`PerMonitorV2`、x64 及 Windows GUI 子系統，另做 A1 的視覺驗證。

## B　畫面、來源與比較

| 編號 | 操作 | 驗收條件 |
| --- | --- | --- |
| B1 | 繁中和英文系統各跑一次，切換兩種 UI 語言，逐頁拖動至 960 × 560、一般大小和最大化，再跨 100%、150%、200% 顯示器拖曳 | 十二頁均可捲動、點擊及讀取。繁中字形、等寬時間與代碼、單位、長型號及滑鼠提示未錯位。切換主副屏和拔除副屏後重開，主視窗可操作 |
| B2 | 在總覽點四個模組卡、硬體監控、CPU 結果、裝置問題及活躍標籤。刷新後匯出 JSON 和 Markdown，使用複製路徑與開啟資料夾 | 切換到正確頁面及項目。時間、事件範圍及狀態與報告相符。匯出落在 `data\snapshots`，檔案可讀，兩種格式不互相覆蓋 |
| B2a | F1 搜尋 USB、VRR、幀率。用方向鍵和 Enter 選取，Alt+← 返回，Alt+→ 前進。按 Esc 關閉搜尋。 | 返回時位置正確。搜尋不會啟動測試。長按 Ctrl+S 不連續寫入多份報告。 |
| B2b | 在時間軸選中一筆有記錄編號的事件，切換本機時間與 UTC，再選「只看這筆」。 | 日期與時區按當時的偏移換算。T0、時差、頻道、記錄編號及 XML 保持一致。 |
| B3 | Events 分別選 7、14、30 日，輪流點分類與事故，對照事件檢視器 System、WER 和既有 dump | 新至舊排列，原始 XML 可展開及複製。事故的關聯列表不重複使用證據。驅動、裝置、檔案、代碼及 dump 參數和來源一致。沒有事件或無權限時仍可使用其餘頁面 |
| B4 | 在 RTX 4060 Ti 與 Dell、BenQ 組合上逐一核對連接卡、主副屏、解析度、目前及最高 Hz、HDR、VRR、MPO。另在純內顯及多 GPU 機器測試 | 核心與 Hotspot 有同步觀測才核對溫差。缺值查 `hotspot_probe`。VRR 支援與目前模式可用分開檢查，失敗或矛盾時不把未知當成否定。缺少獨顯不應憑空顯示獨顯資料 |
| B5 | 比對 BIOS、RAM 插槽與裝置管理員的問題碼。記下 24 小時 PnP 原始事件及裝置實例 ID，拔插一個閒置、非儲存 USB 周邊後刷新 | 對照同一實例的適用事件和時戳，按事件筆數統計。正常啟動或日誌不可用時可能不增長。逐筆核對 Kernel-PnP 411、420、配對的 410 和 USBHUB3 警告或錯誤。單獨的 219 不增加斷連數。同一實例達 5 筆才標記 `UsbPnpChurn`，不合併同型號不同實例 |
| B5a | 於裝置頁搜尋 `219`。若有開機時序證據，分別開啟原警告及 UMDF 10118 | 核對 System 編號、UTC 先後、相同 ProcessID 與 ThreadID。缺少 10118、裝置有問題碼或讀不到現況時，保留警告。 |
| B6 | 先用空的 `data\snapshots` 和 `data\sessions`，再匯出兩次資料。Diff 試相同檔案、兩張快照、交換 A/B、手動瀏覽和取消選檔 | 無檔案可讀時有空狀態。相同輸入無差異。交換後計數增減反向，新增與移除對調。對照 CLI `diff` 的身份配對，僅比較雙方都有的硬件與錄製模組 |
| B7 | 在副本測試 UTF-8 BOM、UTF-16LE BOM、殘缺 UTF-16、無效 JSON、不支援 schema、遺失模組及超過 128 MiB 的檔案 | 合法資料可比較。損壞或過大的輸入被拒，不顯示前一次差異作為本次結果。更換有效輸入後可再次比較 |

## 系統記憶體測試

依 [RAM 三組對照指令](ram-test.md) 比對 Auto、FlushAll、Off、SMBIOS、Checkpoint、報表和匯入結果。使用 `--allow-unelevated --verify-ui --verify-ram` 可在 render-qa 建置中檢查模擬設定、進度、錯位、外部 XML 及自訂模式畫面。加上 `--verify-small` 測試英文小視窗。此繪圖模式不配置測試緩衝區、不啟用核心服務。

## FPS 視窗選擇器

1. 開啟瀏覽器空白頁、檔案總管、記事本及遊戲或 UWP 程式，將其中一個視窗最小化。開啟「FPS 錄製 → 選擇目標視窗」。比對視窗順序、最小化及 UWP 徽章。UWP 卡片懸停可核對宿主 PID。測試過程無需錄製。
2. 連按 Tab、Shift+Tab 及四個方向鍵，移到未滿的最後一列。Enter 應選定亮框項目。重新打開，切換選項後按 Esc，原選擇須保留。搜尋 PID 或程式名稱，確認清單無結果時 Enter 不改動目標。
3. 在預覽未完成時連續按「重新擷取縮圖」，確認畫面沒有錯配。最小化及全黑預覽須保留圖示或佔位。測試結束後再查看工作管理員的 GDI、USER、控制代碼和記憶體變化。

在原始碼根目錄可重跑下列驗證。第一項只對子程序自建視窗讀取像素，額外記錄桌面上其他視窗類別計數及自然 Z 順序。第三及第四項只使用程式生成的示範卡片。

```powershell
cargo run --offline --profile render-qa -p diag-platform --example window_preview_check -- --include-apps
cargo build --offline --profile render-qa -p diag-ui
.\target\render-qa\diag-ui.exe --allow-unelevated --verify-ui --verify-picker
.\target\render-qa\diag-ui.exe --allow-unelevated --verify-ui --verify-picker-cycles
```

如需驗證實際應用程式，向 `window_preview_check.exe` 傳入 `--new-apps pc-diag-preview-qa`。等候 READY，再於 15 秒內開啟上述空白視窗、名為 pc-diag-preview-qa 的測試資料夾及小算盤。只會擷取符合測試條件的應用程式，畫面不會存檔。若系統重用記事本分頁，請先開啟專用空白檔 pc-diag-preview-qa.txt，另加 `--existing-test-note`。請保持測試視窗可見且內容不變。

## C　儲存與唯讀掃描

先執行 `.\diag-cli.exe --no-elevate storage list --format json`，記錄每一顆碟的型號、序號、容量、媒體、磁區大小和 `device_index`。以 `$n` 代表已核實的索引。`.\diag-cli.exe storage selftest --drive $n` 只查詢狀態。點擊「啟動短自檢」才會要求裝置開始測試，可能更新韌體內部記錄。

| 編號 | 操作 | 驗收條件 |
| --- | --- | --- |
| C1 | 兩顆 NVMe 在 Limited、Admin 分別讀取 SMART、自檢狀態及 PCIe 資料，逐顆記錄 `nvme_oacs`、`supported`、`log_readable`、`source`、`error` | 有效 OACS 位元 4 為零才認定 `Unsupported`。能力未知、日誌不可讀、可讀但無記錄分開呈現。無 NVMe 的機器仍能讀取其他磁碟 |
| C2 | SATA SSD 與 HDD 分別在兩種權杖執行 `.\diag-cli.exe storage smart --drive $n --format json` 與狀態查詢，對照 GUI | 屬性、門檻及自檢日誌分開記錄來源。05、C5、C6、0A、C7 缺失和實際零值分開，權限錯誤保留。C7 單獨存在不扣 HDD 媒體分 |
| C3 | 僅在已獲准、可辨識、支援且閒置的測試碟按一次短自檢，再按讀取狀態 | 發送一次，輪詢不重啟。核對實際進度和最終日誌。若裝置拒絕或不提供日誌，保留原因。關閉視窗不能證明韌體已停止自檢 |
| C4 | 測試碟分別選 Full 和 Allocated only。等待至少一個已完成區塊，按 Pause、Resume、Stop，再以同一裝置和模式按 Resume | 界面仍可操作，暫停生效後讀取停止。停止保留已提交區塊，重啟從存檔繼續，不把取消算成讀取失敗。完成時覆核已處理量、實讀量、跳過、待複驗、誤報和 P50/P95。更換模式或裝置不能沿用舊進度 |
| C5 | 用已備妥的 NTFS、多分區、BitLocker、ReFS 或無掛載分區測試 Allocated only | 可讀點陣圖按區間跳過。無法取得或安全映射時核對 `BitmapFallback` 等原因及可能增加的讀取量。記錄區段首尾和實讀位元組。無需改動分區或解鎖來源 |
| C6 | 在 `data\scans` 複製一對 `.bin` 與 `.bin.timings`，使用 Load .bin。另試舊版單檔、錯配時間檔、CRC 壞檔、截短檔、無原碟和同序號情形 | 載入只讀檔案。有效時間檔才提供逐格峰值，缺失保留空值。無可靠磁區大小時以位元組表示區間。壞主檔有錯誤。不能唯一配對時避免把圖套到其他裝置。載入外部檔與續掃本機存檔分開驗證 |
| C7 | 用 120,000 格測試檔檢查圖首、尾、換行邊界及留空位置。連續移動滑鼠 30 秒，記錄 GPU、解析度、更新率、幀間隔中位數及 P95 | 比對格號、首尾 LBA、Grade 及最大延遲。圖外不選中鄰格。60 Hz 環境下 60 FPS 的每幀預算約 16.67 ms，記錄實測與掉幀。不要把靜止視窗的按需重繪頻率或 CPU 測試耗時當成畫面 FPS |
| C8 | 利用離線模擬器或既有測試重播過熱、讀取逾時、覆核範圍變化及中途停止。在安全測試碟觀察正常溫度和暫停後的反應 | Cooling 期間不再讀取，取消可結束等待。首次逾時或慢讀只入待驗。無足夠證據時不標記 Damaged。真機沒出現過熱時該項記為未觀察 |

## D　高負載、取消與 ETW 殘留

先在**另一個已提升權限的 PowerShell** 記錄基線，再於錄製中和結束後重跑以下查詢。使用 [Microsoft 說明的 `logman query -ets`](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/logman-query) 直接列出追蹤工作階段。權限不足或查詢失敗時要保留錯誤，不能記成「沒有殘留」。

```powershell
Get-Process -Name 'diag-ui','diag-cli' -ErrorAction SilentlyContinue |
    Select-Object Id, ProcessName, StartTime
$traceList = logman.exe query -ets
if ($LASTEXITCODE -ne 0) {
    throw "logman query failed ($LASTEXITCODE)"
}
$traceList | Select-String -Pattern 'pc-diag-(present|dpc)-[0-9]+'
```

| 編號 | 操作 | 驗收條件 |
| --- | --- | --- |
| D1 | Limited 及 Admin 各錄 30 秒，先關閉 ETW 再開啟，選擇前景自動追蹤 | 關閉或無權建立追蹤時不新增追蹤，檢查 `degraded_reasons`、PDH 可用性與缺值。Admin 仍須查看 `etw_present_active`、`etw_dpc_active`。有成功建立才可驗收相應清理 |
| D2 | 在已獲准的正常高負載 3D 應用上指定 PID，依次使用 30 秒 / 500 ms、60 秒 / 200 ms 和 120 秒 / 100 ms。切頁、縮小、還原、移動滑鼠，另測進程中途離開 | 波形與提示值對應時間，尖峰和 `trigger_metrics` 可檢查。指定目標離開後標記 `target_missing`。對照 `data\sessions` 的最終樣本、摘要、事件數及尖峰，記錄 CPU、記憶體峰值和 UI 停頓。即時預覽可略過更新，最終結果以背景完成報告為準 |
| D3 | 在 Admin 終端執行 `.\diag-cli.exe --no-elevate session record --duration 120 --interval-ms 100 --save`。確認有樣本及追蹤名稱後按一次 Ctrl+C，等命令返回 | 核對部分報告 `cancelled=true`，記錄本次 PID 的 `pc-diag-present-<PID>` 和 `pc-diag-dpc-<PID>`。完成後兩個名稱都應消失，原先其他追蹤不受影響 |
| D4 | GUI 錄製分別測自然完成、按 Stop、按右上角關閉和 Alt+F4，每次重新查詢。再連做十次開始與停止 | 程序在正常關閉時等待採樣與儲存完成。每輪結束後無本次 PID 的殘留追蹤，有已採樣資料時可核對檔案。記錄控制代碼及記憶體走勢，調查持續上升 |
| D5 | 僅在已隔離並獲准的測試機，用工作管理員強制結束正在錄製的目標 PID，於結束後即時和 30 秒後重查 | 分別記錄程序與兩條追蹤是否仍存在。任何殘留都記入缺陷，另記未完成輸出。若錄製期間從未建立追蹤，此項不能算通過 |

一般關閉經取消與資源釋放。強制終止可能略過 Rust `Drop`，無法保證 ETW 自動停止。`crates/diag-session/src/etw/native.rs::reclaim` 只回收同一 PID 名稱且 GUID 符合的舊工作階段，新 PID 不保證回收前一次殘留。遇到殘留，保留名稱、PID、時間、查詢輸出並交測試機管理員核對，避免干擾其他進程的追蹤。參考 [Microsoft 的 ETW 控制與權限說明](https://learn.microsoft.com/en-us/windows/win32/etw/controlling-event-tracing-sessions)。
