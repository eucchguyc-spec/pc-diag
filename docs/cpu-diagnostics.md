# CPU 縮缸檢測與穩定性記錄

## 結果的用途

這項檢測用指定核心執行可重現的計算，記錄校驗錯位、工作程序例外及同一時段的 WHEA 19 / 18。報告中的核心表示工作綁定位置或事件來源。共享快取、記憶體、供電、韌體、超頻、軟件錯誤等因素也可能影響結果。單次失敗無法證明 CPU 已永久退化，通過亦無法排除間歇故障。程式不量測 Vmin 曲線，不改 BIOS、電壓、倍頻、風扇或功耗設定。

**開始前先儲存工作。** 不穩定系統可能凍結、重新啟動或藍畫面。獨立工作程序可隔離使用者模式例外，無法阻止核心層致命錯誤。詳見 [Microsoft WHEA 錯誤處理](https://learn.microsoft.com/en-us/windows-hardware/drivers/whea/error-processing)。如已頻繁當機，優先查看既有 WHEA 記錄及韌體版本。

## 唯讀檢查

在解壓後的執行檔目錄開啟 PowerShell。以下兩行只列出計劃。指定預設或單項時，請保留 `--dry-run` 以免啟動計時負載。

```powershell
.\diag-cli.exe cpu-diag --preset quick --cores favored --dry-run
.\diag-cli.exe cpu-diag --preset standard --cores p-cores --dry-run --format json
```

- `Core` 及 `--cores 0,1,2` 使用全機實體核心序號，從 0 開始。介面 P0、E0 分別表示同類中的第一個，點選或懸停時注意實體編號。邏輯處理器編號須配合同列 Group 解讀。APIC ID 來自綁定後的 CPUID，不按邏輯編號推算。無資料或重複時顯示問號，不作唯一歸因。
- P / E 分類取 Windows 核心效率類別。只有單一類別時全列為 P 類。星號只表示 P 類中可分辨的最高排程優先級，不保證實際達到特定 Turbo 倍頻。沒有可核實的特挑核心時，選 `favored` 不會自動擴至全體。
- 微碼顯示 Windows 的運行中修訂版本，開機後 OS 亦可能更新。只在已識別的第 13 / 14 代桌面 06-B7-01 分支使用 0x129 門檻，低於門檻加上 `OutdatedCpuMicrocode`。第 12 代及採其他修訂序列的 06-BF 不適用。未能識別時保留未知。判斷依據見 [Intel 微碼版本記錄](https://github.com/intel/Intel-Linux-Processor-Microcode-Data-Files/releases)。
- `Mitigated` 表示通過指定的 0x129 門檻。Intel 對涉及 Vmin 問題的桌面型號建議使用含 0x12F 或更新微碼的最新 BIOS 及 Intel 預設設定。請按主板的準確型號核對。[Intel 官方說明](https://www.intel.com/content/www/us/en/support/articles/000102331/processors.html)

## 桌面操作

1. 開啟「CPU 縮缸檢測」只查詢拓撲與微碼。選取僅特挑 P-Core、全部 P-Core、全部 E-Core、混合或逐一按核心。
2. 選 Quick、Standard、Deep 或 Custom。在設定表可停用個別項目。時間為 0 亦會略過。單核輪詢按每粒核心計秒，其餘每輪計一次。
3. 預設每粒實體核心一個工作執行緒。百分比按已選實體核心數向上取整，再套用上下限和可用核心數。開啟 SMT 只允許使用額外同核執行緒。要確實用到 SMT，可指定超過實體核心數的固定數量。排程先分配不同核心。
4. 按「開始檢測」後看目前輪次、工作項目、核心矩陣及異常。按「停止檢測」保留已完成的觀測。結果頁的 WHEA 列可按頻道與 EventRecordID 跳轉事件檢視器。匯出 JSON 或 Markdown 及快照比較可保留最新報告。舊快照缺少 `last_cpu_degradation` 仍可載入。
5. CPU 負載與磁碟表面掃描、測速和 FPS 錄製互斥。已交由磁碟韌體運行的自檢不受軟件工作鎖控制。程式不會自動關閉其他軟件。

| 負載 | Quick | Standard | Deep | 每組預設分配 |
|---|---:|---:|---:|---|
| 單核 Boost 輪詢 | 每核 8 s | 每核 15 s | 每核 25 s | 每次 1T |
| 遊戲著色器 | 25 s | 25 s | 25 s | 50%，2 至 6T |
| 解壓縮 | 20 s | 20 s | 20 s | 75%，3 至 8T |
| 並行編譯 | 20 s | 20 s | 20 s | 100%，1 至 32T |
| 影音混合編碼 | 20 s | 20 s | 20 s | 50%，2 至 4T |
| JIT / TLS 突發 | 15 s | 15 s | 15 s | 25%，1 至 2T |
| 模擬安裝 Windows 部署 | 25 s | 25 s | 25 s | 50%，2 至 4T |
| 輪次 | 2 | 4 | 8 | 可設 1 至 50 或持續 |

預估秒數為輪次乘以「已選核心數 × 單核秒數 ＋ 其他啟用項目的秒數總和」。例如兩核 Quick 282 秒，八核 Quick 378 秒、Standard 980 秒、Deep 2,600 秒。實際時間還包括程序啟動、查詢及事件收尾。持續模式沒有總時長，JSON 中的預估秒數為 0。

## 6. 模擬安裝 Windows 部署

`WindowsSetupSimulation` 用記憶體內的合成資料模擬映像還原和「準備裝置」。不讀取真實 install.wim、ESD 或 INF，不安裝驅動，不掛載映像或變更系統檔案及登錄檔。程式的拓撲預檢仍會唯讀查詢 Windows 微碼版本。作業系統本身的分頁和事件記錄由 Windows 管理。

- 每個工作程序預配置 32 MiB 壓縮映像、32 MiB 歷史字典、256 KiB 還原區及 B-tree 頁面。每個映像有 512 個獨立的 64 KiB 壓縮塊。Huffman 碼、近期距離表及最長 32 MiB 的回溯匹配將每塊還原為 256 KiB，逐塊比對 CRC64。整幅映像還原量為 128 MiB。
- 每批把 4,096 個模擬鍵值插入預配置 B-tree，按依賴順序處理 256 個合成裝置節點，核對父套件、版本更新及交易結果。映像及交易都通過才會增加已校驗區塊數。
- 預設運算約 35 ms 後短暫休眠，抖動範圍 1,000 至 5,000 μs。取消抖動可調整固定閒置時間，預設 3 ms。Windows 排程和完成一批資料所需的時間均會影響實際節奏。程式不直接控制或量測瞬態壓降。
- 預設使用已選實體核心的 50%，向上取整並限制為 2 至 4 個工作程序，單核心複測時為 1 個。每粒核心只使用一個邏輯處理器。下一輪會輪換至其餘已選核心。若只測此項且輪次不足以覆蓋全部已選核心，報告會保留未測標記。8 粒 P-Core 用預設 4T 跑兩輪即可覆蓋。
- Quick、Standard、Deep 分別增加 50、100、200 秒。舊快照保留原有階段及時長。舊版設定檔若明確列出自訂階段，新增一個未勾選的部署項目以保留原負載。使用新版預設或指定 `--only win-setup` 可以啟用。

以下第一行只查閱計劃。第二行啟動隔離程序，驗證單個資料塊及寫入計數，不跑計時輪次。

```powershell
.\diag-cli.exe cpu-diag --only win-setup --dry-run --format json
.\diag-cli.exe cpu-diag --only win-setup --check-workers
```

## Windows 計時測試

**下列指令會施加 CPU 負載。** 分開執行。CLI 不會連接 PawnIO，沒有封裝溫度熔斷。需要程式按溫度停止時，在桌面版先啟用 PawnIO，確認封裝溫度有讀數再開始。

```powershell
.\diag-cli.exe cpu-diag --only win-setup --preset quick --cores p-cores
.\diag-cli.exe cpu-diag --preset quick --cores favored
.\diag-cli.exe cpu-diag --preset standard --cores p-cores
.\diag-cli.exe cpu-diag --preset custom --cores 4 --stage boost --seconds 8 --loops 1 --format json
.\diag-cli.exe cpu-diag --preset custom --cores 4,5 --stage build --threads 2 --loops 1 --policy map-all
```

核心編號按本機 `--dry-run` 核對。選擇可用 `favored`、`p-cores`、`e-cores`、`all` 或數字清單。單項使用 `--only boost|shader|archive|build|video|jit|win-setup`。舊參數 `--stage` 仍適用。指定非單核項目時另可加 `--threads N --allow-smt`。持續循環用 `--loops continuous`，Ctrl+C 取消。進度送往 stderr，結果送往 stdout。JSON 的 `overall_passed`、`stop_reason`、`warnings` 和 `anomalies` 是判讀依據。輸出成功仍可能是未完成或發現錯誤的報告。

```toml
[cpu_diag]
preset = "Quick"
loops = 2
core_selection = "AllPCores"
failure_policy = "StopOnFirstError"
pkg_temp_limit_c = 100
```

桌面初始設定、CLI 的 `--preset custom` 和未指定預設檔的 `--only` 讀取這些設定。持續循環需於 UI 或 CLI 明確選取。封裝溫度上限接受 1 至 100°C，只有已啟用且取得有效封裝溫度才生效。已取得讀數後若失去溫度訊號，本輪會中止。CLI 未取得溫度會記錄 `PackageTemperature:Unavailable`。

## 判讀及限制

- 每約 250 ms 取樣 PDH 效能及有效頻率，單核的峰值只累計該核心參與負載期間的取樣。啟用 PawnIO 時可額外取得支援型號的 Intel 倍頻和熱降頻旗標。瞬時峰值可能落在取樣間隔之間。
- 已連接 PawnIO 時，CPU 監控等待一次讀數的上限為 200 ms，包含排隊時間。逾時會以 `CpuTelemetryTimeout` 停止，監控來源中斷則記錄 `CpuTelemetryUnavailable`。時間上限約束監控端的等待，無法強制中斷正在處理的系統呼叫。未啟用 PawnIO 時仍可使用原有純使用者模式讀數。
- Windows System 頻道以原生訂閱每約 500 ms 讀取新 WHEA-Logger 19 / 18，核對 UTC、記錄編號、ApicId 與 ErrorType。延遲至收尾後才寫入的事件可能未計入。沒有可識別 APIC 時，事件保留而不猜測出錯核心。訂閱失敗或中斷會標示 WHEA 不可用，不會給出完整通過結論。
- `stop-first` 在首次校驗錯位、工作例外或 WHEA 事件時停止。`map-all` 完成本輪，必要時補測尚未覆蓋的已選核心，然後停止。使用者取消、溫度上限、監控中斷或初始化失敗優先。報告最多記錄 4,096 個異常，超限停止。
- 工作程序由同一執行檔啟動。逐一綁核成功後才釋放起跑訊號，採用共享原子資料及 Windows Job Object。執行負載時的存取違規或非法指令按工作程序的 NTSTATUS 記錄。啟動、綁定及資源失敗列為未完成。程序長時間收不到監控心跳時會自行停止。這些設計不能避免致命硬件錯誤引起的藍畫面。
- 單核輪詢及六組環境負載均為可重現的模擬。包括整數與浮點、LZ77 和 Huffman、AST 及矩陣、原子符號表及拓撲排序、像素殘差與整數 DCT、自適應算術編碼、ChaCha20 和 AES-GCM 固定向量、巢狀 JSON 及 Windows 部署流程。未執行第三方遊戲、編譯器、瀏覽器代碼或網絡連接。AVX2 / FMA 按可用指令集選擇，其他機型使用標量路徑。

## 開發驗證

`cpu-diag --check-workers` 在一個已選目標上以隔離程序逐項核對單一資料塊，沒有計時輪次或穩定性判定。工作區測試使用固定 CRC64 參考值、模擬位元錯誤、合成 WHEA XML 及混合核心拓撲。可另執行 `cargo test --release -p diag-cpu-diag` 核對最佳化版本。

封裝時會以 `scripts/verify-setup-memory.rs` 獨立編譯正式的部署運算模組，只允許 `core` 和 `alloc`，禁止 unsafe 程式碼。隔離自檢在初始化前和釋放後比較該工作程序的寫入次數和位元組數。測試會實際翻轉一個壓縮資料位元，確認錯誤可追溯至原本的工作項目、實體核心及 APIC ID。
