# pc-diag Phase 5 交付及全倉審查

本次檢查七個 Rust 函式庫及兩個應用程式。測試以 Windows x64 MSVC 工具鏈執行。桌面畫面及採樣檢查使用 Limited 權杖。以下分開列出已修改的問題和仍需決定的檢測策略。

## 一　已修復及驗證的問題

| 領域與函式 | 原有風險 | 修正與驗證 |
|---|---|---|
| `apps/diag-ui/build.rs`、`src/main.rs`、`crates/diag-core/src/security.rs` | GUI 啟動時缺少權限資訊，無人值守測試可能被同意視窗阻塞 | 只有 GUI 執行檔連結 Manifest。Release 要求管理員，Debug 使用 asInvoker。從權杖查詢實際狀態。CLI 經互斥參數和終端機檢查控制提權。GUI 測試在獨立的 library target 運行。已檢查最終 PE、參數引號及 CI 拒絕分支。 |
| `diag-storage/src/reader.rs` 的 `wait_pending`、`PhysicalDriveReader::read` 與 `scan.rs` 的 `Session::cell` | 設定很長讀取逾時之後，單次等待會阻止停止，且中途取消有誤判壞區的風險 | 以最長 50 ms 分段檢查同一個取消旗標。只撤銷目前的要求，等待確認最長另計 3 秒。取消不提交半格，不抹去複驗證據。測試涵蓋等待逾時、失敗、停止、部分格和複驗。 |
| `diag-storage/src/api.rs` 的 `scan_selected`、`short_test_status`、`verify_drive` 與 `diag-ui/src/app.rs` 的 `Desktop::event` | 磁碟編號被重用，另一隻同型號裝置的結果可能覆蓋舊快照 | 執行前及回填時比對編號、序號、型號、介質、容量和磁區。保留同一控制代碼啟動自檢的核對。鎖住忙碌期間總覽的選盤入口。更新快照時移除失效熱圖。覆蓋同編號換盤與幾何改變。 |
| `diag-core/src/controller.rs` 的 `apply_scan` 及 `scan_task` | 重新讀取 SMART 後可能遺失 WHEA 關聯，重新開啟已解鎖的同名檔可能混入其他結果 | 保留事件綁定、同步 Unsafe Shutdowns 及警告，沿用原有 `health::evaluate`。在持有掃描檔鎖時直接以記憶體內的最終狀態繪圖。已測試 WHEA 17 與警告保留。 |
| `diag-storage/src/checkpoint/{codec,timings}.rs` 及 `diag-core/src/surface.rs` | 舊檔只有格級，錯配時間檔、未對齊的幾何及不可能的測量可造成虛假讀數 | 保留 v1 主檔，將最大成功讀取延遲及磁區大小寫入 `.bin.timings`。兩檔以主檔 CRC32 關聯，附檔另有獨立 CRC32，並檢查長度、磁區、重試範圍、數值及格級。截斷、錯配、超大容量與舊版檔均有測試。 |
| `diag-core/src/config.rs` 的 `read_config`、`preferences.rs` 的 `save`、CLI 和 UI 的 `read_snapshot` | 過大輸入可消耗大量記憶體，無效設定可能被偏好更新覆蓋 | TOML 限 1 MiB，兩個比較入口限制每份 JSON 128 MiB，開檔後再限制實際讀取。偏好寫入前重讀和驗證，使用同目錄暫存檔。測試包含錯誤 UTF-16、空目錄、損壞設定、過大檔案及 JSON、Markdown 匯出。 |
| `diag-core/src/controller.rs` 的 `start_session_record`、`diag-ui/src/app.rs` 的 `poll`、`primary_event` 及 `window` | 長時間縮小可累積預覽，複製報告及等待工作執行緒會拖慢視窗。失敗的預覽可能被當成完成結果 | 以通道長度控制預覽發送，最終報告直接送達。以 Arc 傳遞報告，背景執行寫檔。主視窗分批讀取，工作完成且訊息已清空才回收。主工作失敗會丟棄未完成的採樣預覽。已測試工作取消、錯誤分流及失敗後時間範圍恢復。 |
| `diag-ui/src/charts/{storage,surface,plot}.rs`、`views/graphics.rs`、`diag-session/src/pdh/activity.rs` | ATA 日誌錯誤遮蓋裝置代碼，無顯示卡配對時可能被標成內顯，桌面版可能被當成背景搶佔程序 | 分列狀態、來源、OACS、LBA 及讀取錯誤。缺少配對或解像度時保留未知。沿用診斷工具排除規則。窄窗、雙語、缺值、尖峰對齊及 12 萬格均已測試。 |

[全倉 FFI 與釋放路徑](audit-safety.md) 逐組列出 Win32 邊界。新增的 `desktop.rs::title_bar_visible` 只向 [MonitorFromRect](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-monitorfromrect) 傳入短期有效的 RECT，檢查離線螢幕造成的不可見標題列。`report_startup_error` 以有效 UTF-16 字串呼叫 [MessageBoxW](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-messageboxw)，自動測試期間停用。

### 建置與實測

| 驗證項目 | 結果 |
|---|---|
| `cargo fmt --all -- --check`、`cargo check --workspace` | 通過 |
| `cargo test --workspace` | 340 項通過，0 失敗，0 忽略。比 Phase 4 多 39 項，見[逐項名稱](phase5-tests.md) |
| `cargo clippy --workspace --all-targets -- -D warnings` | 通過，零警告 |
| `cargo build --release --workspace` | 成功。GUI **9,374,208** bytes，CLI **4,590,080** bytes |
| 最終 PE 與資源 | x64，GUI 子系統 2，CLI 子系統 3。mt.exe 提取資源 #1，確認 `requireAdministrator`、`uiAccess=false`、`PerMonitorV2`。Debug GUI 為 `asInvoker`。控制台重導向及 CI 下 CLI 的提權要求返回 `Elevation=NonInteractive`。 |
| 實際視窗 | Limited 模式下檢查 1320 × 860 及 960 × 580 邏輯尺寸，系統縮放 150%。繁中與英文可讀。七頁有實際渲染畫面，事件 XML 可見，兩份錄製 JSON 已完成比較。 |
| 實際採樣 | 4 秒測試、每 200 ms 一筆，共 20 筆。本次記錄 `ETW:DPC:NotElevated:PDH` 和 `ETW:Present:NotElevated`。無 Present 時 FPS 留空。4 秒為除錯驗收設定，桌面選單提供 30、60、120 秒。 |
| 12 萬格 CPU 檢查 | 240 幀包含 20 個版本，確實只有 20 次貼圖更新。Release 版 egui 介面與三角化耗時 P50 **0.161** ms、P95 **0.525** ms，未包含 GPU 及螢幕。 |
| 12 萬格 Windows 視窗 | 以 600 × 200 像素的最近鄰貼圖和模擬資料測試，預熱 30 幀，再量度 300 個連續更新間距。平均 **144.07** Hz，P50 **6.935** ms，P95 **7.282** ms。這是本機原生視窗的更新頻率，無法推論其他主機或真實掃盤時的呈現率。 |

可在原始碼根目錄重現繪圖測試。第二個命令只使用模擬資料，不會開始讀盤或採樣。

```powershell
cargo build -p diag-ui
.\target\debug\diag-ui.exe --allow-unelevated --verify-map
cargo test --release -p diag-ui --lib surface_240_frames -- --nocapture
```

### 驗收界線

- Release GUI 的無主控台設定已從 PE 核對。未代替使用者確認 UAC 或以管理員權限執行。系統在進入主程式前處理資訊清單，故 Limited 對照使用 Debug 的 `--allow-unelevated`。雙擊目視、管理員追蹤、真實磁碟自檢和表面掃描、USB 拔插、跨機器測試、硬終止及驅動故障注入仍須分別驗收。詳見 [27 項 Windows 驗收步驟](windows-qa.md)。
- 同步 WMI、Event Log、裝置控制呼叫及開啟的選檔視窗可能延遲關閉。讀取取消後仍無法確認完成時，不會重用或提前釋放對應緩衝區。強制終止程序不能保證執行 Drop 或清理 ETW。
- CRC 用於檔案損壞檢查，無法證明來源真偽。空白或重複的硬碟序號不能用於可靠續掃，相同序號、型號及幾何的複製裝置也可能無法區分。儲存 TOML 會保留其他設定的值，註解及排版可有變動。執行檔未附程式碼簽章。
- 測試覆蓋定向變異、惡意 XML、邊界容量及實際 Windows 普通檔案的非同步 I/O。未執行長時間模糊測試，亦未對第三方二進位進行源碼審計。

## 二　待拍板的提案

[九項提案與原生 API、情景及風險對照表](audit-diagnostics.md) 列明 P0 的 WHEA 端點、程序與顯卡配對、同盤 SMART 增量，P1 的記憶體、事件覆蓋、分區及 SMART 趨勢，P2 的處理器頻率和唯讀 TDR 設定。以上尚未加入診斷。沒有新增 DiagnosticTag、調整閾值、改動 P3LStrictHealth 權重或乘數。五組原有驗收測試全部通過。
