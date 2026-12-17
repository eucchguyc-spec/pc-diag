# Phase 5 安全與資源審查

這是全倉編譯後的獨立源碼審查。範圍包括 7 個函式庫和 2 個應用程式，聚焦工作區自有 Rust 程式碼的 unsafe 邊界、錯誤返回、背景工作和檔案輸入。下表用模組及函式定位，路徑由各套件的 src 目錄起算。原始發現與其後複核的修正分開列出，整體測試結果另見交付紀錄。

## 具體發現

| 優先級 | 位置 | 觸發條件與影響 | 驗證重點 |
|---|---|---|---|
| 高 | diag-storage 的 reader.rs · PhysicalDriveReader::read、scan.rs · Session::cell、diag-core 的 config.rs · AppConfig::validate | 原本單次等待整個 block_timeout_ms，最大可接近 49.7 天。UI 發出停止請求後，驅動尚未完成的讀取會延遲關閉。 | 分段等待並檢查取消旗標。取消時保留最後已完成格，複驗中斷須保留原重試證據，不可當作壞區。 |
| 高 | diag-core 的 desktop.rs · start_self_test、controller.rs · start_surface_scan、diag-ui 的 app.rs · Desktop::event | 開始短測試有同一裝置控制代碼的身分檢查。查詢自檢和啟動表面掃描原本只按磁碟編號定位，熱插拔後可能把替換裝置的讀數歸到舊快照。 | 換成容量相同但序號不同的裝置，必須拒絕回填和重新綁定。 |
| 中 | diag-core 的 preferences.rs · read、config.rs · AppConfig::load、diag-cli 的 main.rs · read_snapshot | 原本 TOML 和 CLI 的 UTF-16LE 快照可以無上限讀進記憶體。過大的輸入可能令程序在解析前就耗盡記憶體。 | 為開檔後的實際讀取設上限，並保留損壞設定原檔。 |
| 中 | diag-ui 的 views/overview.rs · drive、charts/storage.rs · drive_list、scan_panel | 儲存頁會在忙碌時鎖住選盤，總覽另有切換選取盤的入口。若選盤和活動工作失去同步，暫停鍵仍會控制原工作。 | 掃描 A 時從總覽點 B，再確認標籤、熱力圖與控制目標相同。 |

## 修正複核

| 位置 | 修正後的行為 |
|---|---|
| diag-storage · reader.rs · wait_pending、scan.rs · ScanControl | GUI 和 CLI 的掃描路徑共用取消旗標。每次等待最多 50 ms，停止後呼叫 CancelIoEx 並等待確認，額外的取消等待仍可達 3 秒。未獲確認的要求保留底層資源。等待期間停止、等待結果分類、未完成格及複驗中止共四個針對性測試通過。 |
| diag-storage · api.rs · verify_drive、short_test_status、scan_selected | GUI 傳入原先選取的裝置，重新檢查編號、序號、型號、媒體種類、容量和磁區大小。若兩個裝置都缺少唯一序號且其餘欄位相同，僅靠上述資料仍無法區分。 |
| diag-core · config.rs · read_config、diag-cli · main.rs · read_snapshot | 應用及 UI 設定共用 1 MiB 讀取上限。CLI 的 UTF-8 與 UTF-16LE 快照有 128 MiB 上限，另檢查檔案類型及實際讀取量。 |
| diag-ui · views/overview.rs · drive、charts/storage.rs · show | 忙碌時，總覽上的磁碟連結和標籤不再更改選取盤。儲存頁也在閒置時才按標籤切換。 |

## Win32 與第三方 ABI 覆蓋

| 套件與定位 | 審查觀察及殘餘限制 |
|---|---|
| diag-events · eventlog/native.rs · Handle、render、visit_channel_xml | 查詢及每批事件在原執行緒由 EvtClose 釋放。整批接管後才逐一解析。EvtRender 按位元組探長，使用對齊的 u16，檢查偶數、16 MiB 單筆上限、結尾 NUL 和代理對。EvtNext 每批等待參數為 10 秒，沒有整批記錄總量上限。 |
| diag-storage · native/enumerate.rs · Interfaces::disk、native/device.rs · Device::open、query | SetupAPI 的可變長結構有欄位偏移及對齊斷言，輸出長度和 NUL 均受限。Interfaces 和 Device 分別擁有裝置集與檔案控制代碼。同步的 DeviceIoControl 以獨立已初始化緩衝區收發固定命令，檢查返回長度。 |
| diag-storage · reader.rs · Operation、PhysicalDriveReader::read、retire、reap、Drop | 每個待完成要求持有獨立事件、固定位置的 OVERLAPPED 和按磁區對齊的緩衝區。CancelIoEx 返回不等於完成。未能確認完成時以 ManuallyDrop 保留記憶體，禁止重用，最多兩個未完成要求便停止重開。若驅動永不回應，釋放會延至程序結束，此限制以單次掃描計。 |
| diag-storage · reader/allocation.rs · query、Bitmap::open、bind_volumes、interrupt.rs · ConsoleStop | 同步卷查詢依返回長度切片，分區和 extent 做加法溢位及對齊檢查。搜尋結束由 FindVolumeClose 釋放。控制台 callback 只操作靜態原子值，Drop 移除註冊。 |
| diag-gpu · adapters.rs、adapters/session.rs、adapters/driver.rs、adapters/pci.rs | DXGI 及 DXCore 介面由 Rust 包裝持有，KMT 有專用 Drop。多卡關聯檢查 LUID 和 PCI 位址，Session 重新開啟後重核 LUID。裝置 MULTI_SZ 逐段檢查 NUL，再交給 CfgMgr32。 |
| diag-gpu · adapters/library.rs、adapters/adl.rs、adapters/nvml.rs、nvapi/mod.rs | DLL 用固定檔名與系統提供的絕對路徑，限制相依程式庫搜尋目錄。初始化前解析釋放入口，ADL Context、NVML Reader、NVAPI Session 在卸載 DLL 前釋放。ADL 按有界卡數配置，查詢使用具 C 配置的封包。 |
| diag-gpu · nvapi/thermal.rs · read_pair、read、nvapi/vrr.rs | 逐一檢查函式指標、回傳碼、封包版本、遮罩、通道索引和顯示 ID。私有溫度通道 ABI 有結構大小及偏移斷言，仍依賴驅動實作，靜態檢查無法保證所有版本相容。 |
| diag-gpu · display.rs · active_paths、source_mode、display/capabilities.rs、display/edid.rs | QueryDisplayConfig 數量有上限，拓撲改變可重試。讀 union 前核對類型與識別碼。EDID 裝置 ID 排除內嵌 NUL，登錄機碼以查詢權限開啟，讀後關閉，資料按 128 位元組分塊及驗證校驗和。 |
| diag-platform · smbios.rs、system.rs · active_scheme、friendly_name、system/churn.rs | 韌體及本地化字串先取得長度。電源配置 GUID 複製後 LocalFree，查詢頻道設定後 EvtClose，登錄資料指定回傳型別及大小。 |
| diag-platform · system/guard.rs · runtime_status、hvci_running | COM 成功初始化由同執行緒的 Apartment 配對 CoUninitialize，已有不同 apartment 時不解除呼叫端的 COM。介面及 VARIANT 先釋放，SAFEARRAY 核對種類、維度、元素大小及上下界。同步 WMI 仍會影響關閉時間。 |
| diag-platform · system/devices.rs、system/devices/bar.rs · largest_window、decode | PnP 熱插拔時可重查清單大小。邏輯設定及資源描述符分別有 Drop，packed MEM_DES 先核對長度再 read_unaligned，範圍用 checked 算術。 |
| diag-session · pdh.rs、pdh/query.rs · Buffer::visit、pdh/activity.rs | PDH 查詢由 Owned 持有並管理所屬計數器。英文計數器路徑避免依賴系統顯示語言。陣列用 u64 儲存，檢查長度、數量、名稱指標界限、偶數偏移與 NUL。Toolhelp 快照有獨立擁有者。 |
| diag-session · etw/native.rs · Trace::open、finish_inner、Drop、reclaim、etw/events.rs · callback | 成功 StartTraceW 即保存控制代碼，失敗路徑也會停止。Stop 失敗先 CloseTrace 喚醒消費者，Drop 重試。回呼以 Arc 支撐的 Context 存活至 join，資料只在回呼內按長度借用，解析包於 catch_unwind。停止及 join 時沒有持有時間線鎖。 |
| diag-core · volumes.rs、security.rs、desktop.rs · processes、pick | 卷查詢只接受單一 extent。程序權杖及程序清單由 Owned 管理，ShellExecuteW 回傳狀態碼。命令列按 Windows 引號規則編碼。選檔過濾器有雙 NUL，輸出以 WCHAR 計數並檢查結尾。對話框在獨立工作緒，使用者未關閉對話框時，主程式可能仍需等待。 |

## 執行緒、資料大小與降級

| 位置 | 觀察及限制 |
|---|---|
| diag-core · controller.rs · TaskHandle、start_session_record、start_surface_scan | 工作者可先傳送最終結果再結束，無須等待接收端。通道本身為 unbounded，採樣預覽以佇列長度 256 節流，掃描圖和進度另設門檻，階段切換與最終結果例外。這些屬於發送策略，並非通道的硬性容量。 |
| diag-core · capture.rs · collect、diag-session · runtime.rs · capture、etw.rs · finish | 快照使用 scoped workers，取消在階段間檢查，無法即時打斷同步系統呼叫。採樣等待每段最多 15 ms，結束後仍需停止 ETW、讀取事件及分析。ETW 限制幀數、待處理峰值及模組數，完整報告的樣本數仍隨錄製時長增長。 |
| diag-ui · app.rs · poll、window、event、charts/surface.rs | 以 try_iter 取訊息，確認執行緒完成且訊息已清空才移除控制代碼。關閉視窗時送取消並等候背景工作。熱力圖按版本更新，極長錄製的 SessionReport 複製及大量事件排序仍可能耗時。 |
| diag-core · paths.rs · ensure_directory、publish、preferences.rs、diag-storage · checkpoint.rs、checkpoint/codec.rs、checkpoint/timings.rs | 輸出父目錄逐層正規化，寫入同目錄暫存檔再改名。設定無效時停用自動儲存。主檢查點限制 360,000 位元組、131,072 格及 CRC，附屬計時檔另核對長度及雙重 CRC。附檔缺失可退回讀取舊格式。CRC 只能偵測損壞。 |
| diag-model · session.rs · SessionConfig::validate、diag-cli · main.rs、unified.rs、diag-ui · build.rs、main.rs | 模型與兩個應用入口未發現自有 unsafe 呼叫。CLI 的提權途徑檢查互動式終端與 CI。Release UI 在 main 前由 Windows 處理 requireAdministrator，除錯版 asInvoker 才能直接測試 --allow-unelevated。內顯、無 NVMe、無計數器和空快照目錄應保留可用項目及原因。字型回退依賴本機有可用的中文字型。 |

### 核證邊界

此次為原始碼審查，未執行真實磁碟讀取、控制命令、UAC、驅動故障注入或跨語言硬件矩陣。針對 FFI 的檢查涵蓋自有程式碼的呼叫點與主要生命週期，未逐行驗證第三方程式庫、Windows 核心及供應商二進位。強制終止程序不會執行 Rust Drop。ETW 回收只接管符合本程序名稱與 GUID 的工作階段，不能把正常關閉路徑的結果推論成不同 PID 強制終止後也必然沒有殘留。
