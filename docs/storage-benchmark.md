# 表面掃描與磁碟速度測試

## Windows 實機操作

在解壓後的 `pc-diag` 目錄開啟系統管理員 PowerShell。先核對型號、實體磁碟編號和分區。重新插拔磁碟後應再查一次。開啟頁面、列出分區或擷取快照都不會自動執行測速。

```powershell
.\diag-cli.exe storage list --format table
Get-Partition -DriveLetter C | Select-Object DiskNumber, DriveLetter, Size
.\diag-cli.exe storage bench --help
```

### 僅讀取

以下範例測試 PhysicalDrive0。第一行使用預設四項各五輪，每輪 1 GiB，共讀取 20 GiB。第二行適合先作小量測試。第三行輸出 RealWorld 的兩項結果。三行指令各自獨立。

```powershell
.\diag-cli.exe storage bench --drive 0 --mode ro
.\diag-cli.exe storage bench --drive 0 --mode ro --size-mib 256 --passes 1 --profile seq1mq8t1
.\diag-cli.exe storage bench --drive 0 --mode ro --preset realworld --passes 1 --format json
```

CLI 預設 `ro`。測試從實體碟起點讀取指定大小範圍，隨機項在範圍內抽取 4 KiB 對齊位置。沒有臨時檔，不發出測試寫入。寫入欄顯示「—」，JSON 省略 `write`。裝置欠缺權限、尺寸不符或不支援無緩衝 I/O 時會回報錯誤。

### 標準讀寫

**以下指令會產生實際寫入負載。** 只在已備份、狀態正常的分區上執行。先核對 `C:\` 的 DiskNumber。下例自動使用查到的編號。

```powershell
$n = (Get-Partition -DriveLetter C -ErrorAction Stop).DiskNumber
.\diag-cli.exe storage bench --drive $n --mode rw --volume C:\ --size-mib 256 --passes 3
```

只有 `C:\` 屬於 PhysicalDrive0 時，才可直接使用以下固定編號的範例。與上一個指令擇一執行。

```powershell
.\diag-cli.exe storage bench --drive 0 --mode rw --volume C:\ --size-mib 256 --passes 3
```

- 模式 `rw` 要求已掛載、單一實體範圍的分區。以 Windows 掛載清單和 `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS` 核對，保留已驗證的磁碟區 GUID。配錯磁碟時顯示 `Bench:VolumeDriveMismatch`。
- 可用空間必須至少為測試容量加 512 MiB。256 MiB 測試需要 768 MiB。空間不足時錯誤訊息列出可用、所需、測試及預留的確實位元組數。
- 只在該分區根目錄新建 `.pc-diag-bench-<pid>.tmp`。同名檔已存在時拒絕覆蓋。使用 `FILE_FLAG_DELETE_ON_CLOSE`，最後一個相關控制代碼關閉後由 Windows 清理。取消時停止派發，要求取消尚未完成的 I/O，收齊完成通知並等待全部工作執行緒結束。驅動延遲回應時，停止操作亦會延後。
- 寫入量按「測試容量 ×（預填一次 ＋ 項目數 × 輪次）」估算。四項各三輪、每輪 256 MiB，合共寫入 3.25 GiB。四項各五輪、每輪 1 GiB，合共寫入 21 GiB。這是程式發出的邏輯資料量，檔案系統和裝置內部另有開銷。
- 預設 `--pattern random` 先以 1 MiB 區塊完整寫滿偽隨機資料。可選 `--pattern zero` 作全零對照，裝置壓縮及零資料最佳化可能影響結果。預填不列入成績。
- 按「停止」或 Ctrl+C 可取消。進度送至 stderr，完整報告送至 stdout。中斷的結果不取代上次已完成報告。

## 成績與條件

| 測試 | 類型 | 每次 I/O | 每執行緒佇列深度 | 目標執行緒 | CLI 單列 |
|---|---|---:|---:|---:|---|
| SEQ1M Q8T1 | Default | 1 MiB | 8 | 1 | `--profile seq1mq8t1` |
| SEQ128K Q32T1 | Default | 128 KiB | 32 | 1 | `--profile seq128kq32t1` |
| RND4K Q32T16 | Default | 4 KiB | 32 | 16 | `--profile rnd4kq32t16` |
| RND4K Q1T1 | 兩者 | 4 KiB | 1 | 1 | `--profile rnd4kq1t1` |
| SEQ1M Q1T1 | RealWorld | 1 MiB | 1 | 1 | `--preset realworld --profile seq1mq1t1` |

每輪總量由所有執行緒分攤。實際執行緒數受系統可用平行度限制，見 `actual_threads`。每個執行緒各自使用 IOCP、固定位置的 OVERLAPPED 和 4096 對齊的緩衝區。檔案讀寫採用無緩衝、寫穿及非同步旗標。控制器快取、資料位置、溫度、背景負載及測試時長仍會影響成績。這裏採用指定的 CDM8 工作負載，與其他工具比較前應核對測試條件。

每項讀、寫獨立取完整輪次中 MB/s 最高的一輪，同速時取平均延遲較低的一輪。IOPS、平均延遲和抽樣 P99 均來自同一輪。MB/s 以 1,000,000 bytes 為基準，GiB 以 1,073,741,824 bytes 為基準。每輪前及長輪次約每兩秒查詢 SMART 溫度。達到 `[storage]` 設定上限時暫停，降至上限減 5°C 或等候滿 30 秒後繼續。無可用感測值時顯示「—」，無法據溫度暫停。

在桌面版測試完成後，可匯出 JSON 或 Markdown。快照的 `last_benchmark` 只記錄最近一次完整執行的項目。多次單列點測可在同一畫面保留相同磁碟和參數的其他成績，複製時會標明合併。比較兩份快照會列出設定及共同測項的實際執行緒、讀寫 MB/s、RND4K Q1T1 平均及 P99 延遲的變化。未測的數值留空。

## UI 驗收清單

1. 在「儲存裝置 → 健康與掃描」載入現有 .bin，或於測試碟啟動唯讀掃描。核對 GB / TB、溫度及 P50 / P95。掃描中 ETA 取近五秒覆蓋速度，暫停或零速時顯示「—」。只有執行中的掃描會更新速度。
2. 全盤視圖切換 S / M / L。懸停檢查區間、最差等級、峰值及異常數。單一壞格應同時保留在全盤和縮略條。成功讀取低於 NVMe 5 ms、SATA SSD 10 ms、HDD 30 ms 時，最多只降至良好。舊檔只有在保留實際計時資料時才能修正顯示。
3. 按聚合格進入 1:1，核對原格 LBA，拖曳縮略條並手動捲動。確認自動跟隨暫停，按「回到掃描頭」可恢復。多選圖例，其他格會變暗。按右方異常列應跳到原格並閃爍 1.5 秒。清單最多列 500 格，標題顯示全部異常數。
4. 掃描期間切至「速度測試」，確認整組及單列按鈕均停用。停止後先選「僅讀取」，按其中一列，核對進度、輪次與空白寫入欄。測速期間同碟掃描亦受阻擋，另一個程序會收到 `Storage:DriveBusy`。
5. 核對分區與預計寫入量。無分區或有 MediaHealth 警告時應預選僅讀取。手動選擇僅讀取後更新快照，同一裝置應保留選擇。已選分區消失時，不會自動改寫其他分區。
6. 在已確認的測試分區才選「標準讀寫」。檢查 Random 預填、溫度、PCIe、單列與全部測試。切換四個單位不會重跑。分別驗證停止和自然結束後的臨時檔清理，核對複製結果和匯出報告。

## 開發驗證

從工作區根目錄執行。繪圖測試使用模擬資料，無須執行實碟掃描或測速。

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release --workspace
cargo build --profile render-qa -p diag-ui
.\target\render-qa\diag-ui.exe --allow-unelevated --verify-map
.\target\render-qa\diag-ui.exe --allow-unelevated --verify-map --raw-grid
```

本機於 150% 縮放、120,000 格及每模式 300 個計時影格下，全盤平均 144.07 FPS，P95 幀間隔 7.365 ms。1:1 跟隨平均 144.11 FPS，P95 為 7.282 ms。此數據只量度介面繪圖。IOCP 讀寫驗證另用系統暫存目錄內的 16 MiB 檔案。
