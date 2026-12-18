# RAM 測試與外部 UEFI 報告

## 先看測試範圍

pc-diag 只會讀寫本次程序自行配置的記憶體。Windows 保留區、其他程序的頁面、實體記憶體位址、DRAM 列與 DIMM 之間的映射均不在此測試的可見範圍內。測試不會安裝驅動，不會下載、封裝或執行 MemTest86。使用中的 PawnIO 工作階段可提供額外溫度，但沒有它也能測試。

先儲存其他工作。測試會佔用記憶體及 CPU，原本已不穩定的系統可能失去回應或重新啟動。先選小範圍短測，再按需要調整。啟動 RAM 測試時會取得與 CPU 測試共用的獨佔工作鎖，與 FPS 錄製、磁碟測速、掃描或更新替換互斥。

## 三組實機對照

在程式旁開啟 PowerShell。每次只跑一組，同一組用相同容量、輪數和執行緒，方便比較。相對輸出路徑以 EXE 目錄為準。第一行只顯示計劃，不會配置測試緩衝區。

```powershell
.\diag-cli.exe ram-test --mib 16 --suite standard --passes 1 --threads 2 --dry-run
.\diag-cli.exe ram-test --mib 16 --suite standard --passes 1 --threads 2 --cache-bypass auto --checkpoint data/ram/auto.json --export-html data/ram/auto.html --export-xml data/ram/auto.xml
.\diag-cli.exe ram-test --mib 16 --suite standard --passes 1 --threads 2 --cache-bypass flush-all --checkpoint data/ram/strict.json
.\diag-cli.exe ram-test --mib 16 --suite standard --passes 1 --threads 2 --cache-bypass off --checkpoint data/ram/off.json
```

如要驗證全部 15 項，以下命令明確啟用預設關閉的虛擬位址模擬。把 Bit Fade 靜置時間設為零只適合驗收流程，無法測量長時間資料保持能力。

```powershell
.\diag-cli.exe ram-test --mib 16 --suite extended --passes 1 --threads 2 --bit-fade-wait 0 --enable-row-hammer --cache-bypass auto --checkpoint data/ram/all.json --format json
```

可用 `--p-cores-only` 替代 `--threads 2`，或使用 `--no-large-pages` 強制普通分頁。Ctrl+C 或桌面「停止測試」會請求安全停止，保留已收集的結果。未完整執行的模式不會計為已完成。CLI 非 PASS 結果傳回非零退出碼，便於批次檢查。

## 方案

| 選項 | 項數 | 內容 |
| --- | ---: | --- |
| Quick | 5 | 位址資料、Walking Ones/Zeros、反相棋盤格、局部寫入、非對齊跨線 |
| Standard | 10 | Quick 加區塊搬移、Xorshift64、快取一致性、非連續置換、讀寫換向 |
| Extended | 14 | Standard 加 64 位和 128 位隨機序列、Modulo 20、Bit Fade |
| 自訂 | 1–15 | 在桌面勾選獨立項目。第 15 項須明確啟用 |

預設 Standard、3 輪、Auto。可選 1 至 999 輪。Walking Ones/Zeros 逐一移動 64 個位元並核對兩種極性，大容量時耗時較長。Bit Fade 的全零、全一、棋盤格、反相 PRNG 各靜置一次，每次預設 30 秒。讀寫換向以 16 KiB 短脈衝執行寫、讀、反相寫及再讀，無法直接量度或控制記憶體時序暫存器。

## 分頁、排程與快取

- 上限取要求容量、可用實體容量的 80%、可用實體容量減 2,048 MiB，以及提交餘額減 1,024 MiB 的最小值。自動容量略過第一項。分配前會再檢查實際餘額。
- 以最多 64 MiB 一塊配置。大頁面須有現成權限且符合 2 MiB 對齊要求。普通分頁嘗試 VirtualLock。請看報告的實際配置及鎖定量。未鎖定的頁面仍可能被 Windows 換出。多 NUMA 節點採用偏好節點，實際放置由系統決定。
- 自動多核排程先選各實體核心，再選 SMT 同胞。保留部分排程空間，只有一個可用邏輯處理器時仍可測試。沒有固定 16 核限制。混核判斷依 CPU Set 的 EfficiencyClass，找不到不同類別時 P-Core 模式回退至全核自動。核心以處理器群組及組內編號表示。
- Auto 優先使用 AVX 256 或 SSE2 128 位非暫存寫入。散佈寫入使用 MOVNTI，局部遮罩及跨線區段各自使用合適的儲存指令。寫入階段排空寫入緩衝區，依 CPUID 行長批次清除，結束後執行 SFENCE 和 MFENCE，然後以 volatile 回讀。FlushAll 在適用寫入後增加清除。此建置的穩定 Rust 不支援 CLFLUSHOPT intrinsic，使用 CLFLUSH。
- Off 停用一般模式的非暫存寫入和清除。錯位複驗及主動勾選的虛擬探測仍按各自要求清除。CacheCoherencyContention 始終標記 **Kept Cached (By Design)**，單執行緒只能作快取對照。
- RowHammerBestEffort 只對本次配置區進行有限的虛擬頁面採樣。**Best-effort virtual-address simulation (non-bare-metal)**。無法證實實體列相鄰、記憶體銀行衝突、所有讀取都直接由 DRAM 提供，或具備裸機測試的覆蓋率。
- GB/s 按已執行的測試讀寫位元組除以經過時間計算，不把清除快取當成額外傳輸。Flush 為執行緒時間總和，可高於經過時間。它不是記憶體匯流排硬件計數器。

## 結果與錯誤判讀

- PASS 代表所選測試已完成且沒有觀察到錯位。DDR5 On-Die ECC 可在晶片內修正錯誤而不通知作業系統。不能用零錯誤推斷內部沒有弱點。
- FAIL 代表有不同於預期的讀值。第一次讀錯時會保留現場並重讀。回復預期值標為 TransientOrReadError，與初讀相同標為 PersistentOrWriteError，三值不同標為 UnstableMultipleValues。這些屬於線索，無法單獨定位故障 DIMM。
- Bits in Error Mask 是各次預期值和初讀值 XOR 結果的聯集。極性和 Byte Lane 計算翻轉位元數，一次錯位可影響多個位元。位移以本次配置區起點為基準。偏移差為相鄰樣本的絕對距離。
- 首次及每 100 次錯位會執行同一核心的 32 KiB 整數快檢。快檢失敗或同時段 WHEA 19 增加會提示 CPU／IMC 可能參與。WHEA 的來源亦可能是其他組件，不直接增加 RAM 錯誤。不可讀時保留未知。最多保留 100 個樣本，預設累計達 10,000 次錯位便停止。
- 溫度警告不計入 RAM 錯誤。優先逐條 DIMM 監控，缺少 DIMM 讀數時可使用明確標示的 CPU／主板最高值。預設 95 °C 觸發、低於 92 °C 重新武裝。這是程式的告警閾值，並非所有記憶體型號的額定上限。
- ABORTED_WATCHDOG 代表測試未完整執行。每 500 ms 檢查可用實體記憶體及提交量，低於 1,024 MiB 實體可用量或 512 MiB 提交餘額時中止。亦檢查持續提交突升、過高的系統分頁讀取率和工作進度停滯。Page Reads/sec 是系統層面的換頁代理指標，其他程式亦可能引起尖峰。
- CANCELLED 表示收到停止要求。取消或中止都應另外檢查已有的錯位、警告和已完成項目。

## 保存及匯入

啟用 Checkpoint 後，每個模式完成及測試結束時都會刷新 JSON 摘要。程式會在目標旁建立新暫存檔，同步後改名替換，保留最近的溫度及進度。若儲存裝置失效，完整報告仍保留於本次工作階段。異常重開後可查看最後成功保存的摘要，無法由此重建已釋放的測試內容。

原生 XML 根節點是 RamTestReport。HTML 可以離線開啟及列印。匯出前請檢查報告是否含有不希望分享的硬件資料。外部 UEFI 測試與本機測試在快照中獨立保存。

```powershell
.\diag-cli.exe ram-import docs/ram-import-example.xml --format table
.\diag-cli.exe ram-import data/ram/memtest86.xml --format json
```

第一個檔案是手工建立的**模擬失敗案例**，不代表本機故障。第二個路徑可替換為自行取得的 [MemTest86 XML 報告](https://www.memtest86.com/userguide/reports.html)。匯入器按常見 TestResult 結構、屬性及欄位別名讀取，缺少的數值不會推定為零。拒絕超過 32 MiB、含 DTD、外部實體或不完整的 XML。相容性依實際匯出版本與欄位而定。
