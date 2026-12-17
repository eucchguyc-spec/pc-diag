# Phase 5 獨立審查 B　診斷規則與評分

**結論**　目前最容易令讀者誤判的情況是把「同時出現」解讀為「已定位到這件硬件」。例子包括以重啟時間代替斷電時間、在雙顯卡機器將另一張卡的負載歸給遊戲，以及用一段時間內的 KP41 次數直接對比 SSD 終生計數。下表首三項提案集中處理這些證據限制。

本篇按 Phase 1–5 的原始碼、設定樣本及測試案例作靜態審查。範圍包括七個 `crates/diag-*` 函式庫、CLI 與 UI。沒有執行實體自檢、掃盤或更改任何評分、門檻及標籤。交付版的實際修復與驗證結果另列於總審查報告。以下路徑省略 `crates/` 或 `apps/`。

## 1　待拍板優化提案

**表內所有功能尚未實作。** P0 處理跨裝置誤歸因，P1 補充可比性與量測範圍，P2 補充背景資料。每項可獨立選擇。採集與規則分開核准，單獨核准數據採集不會開啟新標籤、調整評分或變動門檻。

| 優先級 | 模組 | 新增客觀依據與 Win32 API | 實戰場景及預期結果 | 風險與成本 |
|---|---|---|---|---|
| P0 · A | Events、GPU、Storage | [EvtQuery](https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtquery) 的 WHEA 17 原始欄位，包括有效的 Segment、Bus、Device、Function 及裝置路徑。以 [CM_Get_Parent](https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_get_parent) 及 [DEVPKEY_Device_LocationPaths](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/devpkey-device-locationpaths) 核對拓撲 | 兩張同型號 GPU、同款 NVMe、PCIe 橋或 Root Port。分開記錄唯一端點、共同上游及無法定位。重審只因先前 WHEA 17 而分類為 Power+GPU 的條件 | 高。橋下可有多端點，歷史拓撲可變，路徑未必含 PCI Segment。資料不全需保留未定位狀態。改分類會影響舊報告比較 |
| P0 · B | FPS Session、GPU | [PdhAddEnglishCounterW](https://learn.microsoft.com/en-us/windows/win32/api/pdh/nf-pdh-pdhaddenglishcounterw) 將 GPU Engine 實例按 PID、LUID、引擎分類，配對同卡專用記憶體。以 [GetProcessTimes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-getprocesstimes) 核對程序建立時間 | 遊戲在第二張卡執行、前景切換、PID 被重用、同一程序跨卡複製。分列每卡量測及未定位樣本，避免合併錯卡的溫度與記憶體 | 高。PDH 實例格式及可見性視驅動而定，跨卡工作未必有唯一主卡。需測量查詢成本及權限不足時的缺值 |
| P0 · C | Storage、Diff | [IOCTL_STORAGE_QUERY_PROPERTY](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_storage_query_property) 取 [STORAGE_DEVICE_ID_DESCRIPTOR](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-storage_device_id_descriptor)，比對唯一識別、兩次快照時間與同盤 SMART 計數差額，再對齊事件時間 | 換盤、重啟後磁碟編號重排、KP41 與 Unsafe Shutdowns 對照。只比較兩次量測間的增量，計數倒退、序號重複或缺值時標示不可比 | 中。USB 橋接器、虛擬磁碟可缺少或重複識別碼。須限制可攜報告暴露的識別資訊。增量一致亦無法證明因果 |
| P1 · D | FPS Session、Platform | [GetPerformanceInfo](https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-getperformanceinfo) 的 [PhysicalAvailable、PhysicalTotal、CommitTotal、CommitLimit 及 PageSize](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-performance_information)，配合 [EnumPageFilesW](https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-enumpagefilesw) 的[容量及使用頁數](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-enum_page_file_information) | 並列實體 RAM、系統提交量、分頁檔與 Page Reads/sec，區分靜態記憶體配置及當下分頁活動 | 低至中。分頁檔可動態擴充。只保留總量及枚舉成功狀態，失敗不能推論停用。避免持久化檔案路徑 |
| P1 · E | Events、Diff | [EvtGetLogInfo](https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtgetloginfo) 配合 EvtQuery 記錄最早可查時間、查詢起止時間及可用性。以裝置、Event ID、LBA、首末時間及原始筆數建立可展開群組 | 對比 7 天與 30 天、日誌輪替、跨午夜及大量 disk 153。可比較重疊時段，原始記錄與既有總數全部保留 | 中。需決定分組間隔、欠缺 LBA 的處理和舊格式兼容。展示群組不應改寫原始事故 ID |
| P1 · F | Storage | [磁碟分區表](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_disk_get_drive_layout_ex)、[卷範圍](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_volume_get_volume_disk_extents) 及 [FSCTL_GET_VOLUME_BITMAP](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_get_volume_bitmap) 的逐分區結果、實際整段讀取位元組、失敗代碼及完整 1 MiB 樣本數 | 區分已用區讀取、未配置跳過、Bitmap 失敗後退回全讀，解釋 BitLocker、ReFS、RAW、碎片化及中途中斷的覆蓋差異 | 中。要為斷點保存額外資訊，不能根據錯誤碼猜測加密狀態。只紀錄讀取範圍及結果，不改動磁碟 |
| P1 · G | Storage、Diff | 同一裝置兩次讀取的 [NVMe 健康頁](https://learn.microsoft.com/en-us/windows/win32/api/nvme/ns-nvme-nvme_health_info_log) 或 ATA D0/D1 原始值、正規化值、閾值、來源及時間 | 分開歷史 C7、近期新增 C7、05/C5/C6 變化、SMART 來源切換及廠商單位不明。保留 HDD 扣分明細及 SSD 原始公式 | 中。來源改變或計數回捲時不可直接相減。任何通用化 ATA 單位或改分方案均需另行確認 |
| P2 · H | Platform、FPS Session | [CallNtPowerInformation](https://learn.microsoft.com/en-us/windows/win32/api/powerbase/nf-powerbase-callntpowerinformation) 的 [MaxMhz、CurrentMhz、MhzLimit](https://learn.microsoft.com/en-us/windows/win32/power/processor-power-information-str) 配合同核心 PDH 效能百分比與使用率 | 分辨閒置降速、處理器負載轉移及系統回報的頻率限制。保留頻率來源及每核心資料 | 中。異構核心、處理器群組和虛擬機要分別驗證。回報值不足以證明瞬時 Boost 頻率或過熱 |
| P2 · I | GPU、Diff | [RegGetValueW](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-reggetvaluew) 唯讀查詢 [TDR 診斷設定](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/tdr-registry-keys) 的 TdrLevel、TdrDelay、TdrDdiDelay 是否存在、型別與值 | 查看驅動測試設定是否與上次快照不同，配合 4101、141、117 的時間 | 低。缺值、拒絕讀取與顯式設定必須分開。只讀取，絕不寫入或提供修改操作。設定存在本身不能判定故障 |

## 2　現行規則與證據限制

### 事件、事故與裝置綁定

- `diag-events/src/eventlog.rs::system_query` 以來源及 ID 篩選。相同數字的 `disk 153` 和 `nvlddmkm 153` 屬不同來源。`normalize_storage` 兼容具名及舊式位置欄位，原始 XML 可供覆核。
- `diag-events/src/correlation.rs::correlate`、`nearest` 使用 UTC 和包含兩端的 **[錨點前 60 秒，錨點後 10 秒]**。例子以 00:00:30 UTC 為錨點，前一天 23:59:30 至當天 00:00:40 都符合，前後再多一毫秒就超出。按 Power、BugCheck、Live、WHEA 18 的優先順序分配，再在同類尋找最近錨點。每份證據最多分配一次，已關聯記錄不會把時間窗延伸。回溯期邊界外的資料不會額外補取。
- 同時間、同來源、同事件及同 EventRecordID 的副本保留較完整版本。無 ID 時依欄位及等級比對。同一磁碟短時間內產生不同 ID 的 153 保留原始筆數。若其中幾筆落在同一事故內，事故分類計數與逐盤事件數自然不同。沒有錨點的獨立儲存事件可以形成多宗事故。
- `Group::classify` 對 KP41 先檢查停止代碼、BugCheck 或 Minidump，再查電源鍵及前置 GPU、WHEA 記錄。現行規則容許先前的 WHEA 17 產生 `PowerDropGpuTimeout`，即使未能指向特定 GPU。[Microsoft 對事件 41 的說明](https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/event-id-41-restart) 指出記錄在下次啟動時產生。長時間斷電和慢速重啟可能令實際事發證據落在時間窗外。沒有停止代碼也無法單獨證實電源供應器故障。
- `diag-core/src/correlate.rs::record_whea` 要求 GPU 或 NVMe 控制器的 VEN/DEV 唯一符合。多端點符合時不會任選一件。只有根連接埠 ID 或共用控制器時可能無法定位。`gpu_target` 優先用驅動廠商等線索，候選只包括獨顯。單一候選與多廠牌系統的匿名事件仍有歸因限制。`disk_index` 拒絕衝突路徑，不會把 RaidPort 編號當成磁碟編號。掛載點與磁碟號反映本次採集時的對應。
- `diag-model/src/lib.rs::SnapshotDiff::between` 透過事故 ID 比較。缺少 Events 模組的基準計數按零計算，硬件則只比較共有模組。資料權限、日誌保留時間、回溯天數不同都可能產生數字差異。`hardware_diff/extended.rs::storage` 優先配對型號及序號，序號空白或重複時，磁碟號與型號亦可能相同，不能保證裝置連續性。

### 儲存評分、掃描及自檢

**SSD 鎖定公式**　`diag-storage/src/health.rs::P3LStrictHealth::evaluate` 計算 `round((0.40 × wear + 0.40 × integrity + 0.20 × scan) × m)` 後限制於 0–100。乘數依不可修正錯誤、待處理磁區、已重配置、備用空間低於 50%、其他情況的優先順序，分別取 **0.28 / 0.50 / 0.62 / 0.78 / 1.00**。未取得有效掃描樣本的預設掃描分為 65。維持原權重、乘數、使用壽命推算和所有驗收值。

| 既有測試 `diag-storage/src/health/tests.rs` | 主要輸入 | 精確整數分 | 等級 |
|---|---|---:|---|
| `verify_acceptance_1` | 已用 5%，備用 100% | 91 | Good |
| `verify_acceptance_2` | 已用 50%，四捨五入前為 69.5 | 70 | Caution |
| `verify_acceptance_3` | 已用 5%，已重配置 1 | 49 | Warning |
| `verify_acceptance_4` | 已用 5%，不可修正 1 | 18 | Danger |
| `verify_acceptance_5` | 已用 20%，備用 80% | 79 | Caution |

- `complete_smart` 及 `evaluate` 在報告層把關。SMART 不完整時保留 `Health:IncompleteSmart`，不發佈 Good 或 Excellent。未知媒體不承繼任何分數。已複驗損傷在不完整掃描中仍有作用。健康分和 `MediaHealth` 分別由不同輸入決定，個別警告可單獨觸發標籤。未提供的型號額定 TBW、NAND 寫入量及隨機讀取延遲不會自行補值。
- **HDD 獨立模型**　`hdd_health` 由 100 分開始，有記錄的計數項扣除首筆分數，加每倍增 5 分並受各項上限限制。05 為 10–40、C5 為 30–60、C6 為 55–90、0A 為 10–40、複驗損傷格為 60–100。溫度高於 55°C 每度扣 2 分，最多扣 20。分數最低為 0，95、75、50 依次為 Good、Caution、Warning 下限。單獨 C7 只影響介面標籤。不同欄位可能指向同一區域，且累積值不能表示最近一週新發生的數量。未更動扣分方法。
- `native/decode.rs::nvme_smart` 保留 128 位元讀寫單位，將媒體錯誤與錯誤記錄筆數分開。`ata_smart` 保留原始六位元組、正規化及最差值，E7/E9 和 F1 的換算會附來源假設。F1 的 512 位元組單位與 E7/E9 剩餘百分比不保證適用所有廠商。ATA 的 D0、D1、D5 是不同資料，單一路徑被拒不等於裝置不支援。預測失敗介面只用於屬性資料。
- `native.rs::nvme_status` 以 [Identify Controller 的 OACS.DeviceSelfTest](https://learn.microsoft.com/en-us/windows/win32/api/nvme/ns-nvme-nvme_identify_controller_data) 位元 4 為準。有效資料且該位元清零才標示 Unsupported。無法驗證 Identify 時回報 CapabilityUnknown，確認支援但頁 06 讀不到時回報 LogUnavailable。`ata_status` 在 D5 缺失時保留 D0 已知的失敗狀態，D0 為零時不會當成已成功完成。
- `reader/allocation.rs::partition_ranges`、`extent`、`Bitmap::open`、`AllocationMap::span` 要求分區不重疊、磁區對齊、單一實體範圍與分區吻合。卷必須有掛載路徑並通過檔案系統及 Bitmap 查詢。NTFS、FAT、FAT32、exFAT 可嘗試。ReFS、RAW、未掛載、範圍無法對應或查詢失敗時退回該分區全讀，無可靠分區表時整盤全讀。中途失敗時全讀該分區**剩餘範圍**。警告為 `BitmapFallback:start-end`，尾位元組不包含在內。BitLocker 未經獨立偵測，依實際 API 結果處理，不能由降級原因反推卷已鎖定。
- `scan.rs::Session::cell` 把每次讀取限制於目前範圍，跨兩個分區的同一格可包含多段讀取。格內有一部分已讀便可能有等級。完全跳過的格才是 `SkippedUnallocated`。[卷點陣圖只代表讀取瞬間](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_get_volume_bitmap)，複驗前清除快取，如可比的覆蓋範圍已改變，保留 Suspect 及警告。完整進度代表已走過選取範圍，實讀量另看 `bytes_scanned`。
- `grading.rs::grade` 使用最近 128 筆合格基線，延遲本身最高為 Severe。首輪失敗或 Severe 形成 Suspect，複驗每段最多 64 KiB，只有重複失敗證據才形成 Damaged。大型格只保存有限重試證據，沒有舊紀錄便無法證明兩輪覆蓋完全相同。P50、P95 用最多 10,000 筆成功的完整 1 MiB 順序樣本。細碎區段可有局部讀取時間，但沒有有效全長百分位數。
- `Session::ready` 輪詢溫度，超限後等待回落或最多 30 秒，達時限後可繼續。感測器缺失會留下 `TemperatureUnavailable`。每次讀取獨立計時，暫停和冷卻不加入該次讀取延遲。熱圖峰值保留成功讀取的最高耗時，複驗後的最終等級可能已改善。舊存檔或無有效伴隨檔時，缺少的每格峰值留空。

### 顯示、平台與效能錄製

- `diag-gpu/src/adapters.rs::classify` 分開處理 PCIe 世代下降與通道收窄，後者才觸發 GPU 的介面標籤。SSD 的 PCIe 判定用自身連線狀態。這些是擷取瞬間的協商值。快照的顯存比率來自 [DXGI 查詢程序的 Usage / Budget](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/nf-dxgi1_4-idxgiadapter3-queryvideomemoryinfo)。錄製另有同 LUID 的全卡專用記憶體用量與容量比。兩個比率都可各自觸發現有門檻，不宜把診斷程序的預算當成遊戲預算。
- `nvapi/thermal.rs::read_pair` 檢查 LUID 唯一性、通道類別、有效遮罩及樣本，配對時用未取整的溫差判定。私有通道隨驅動而異，讀不到時不補算 Hotspot。`nvapi/vrr.rs::apply` 分開處理螢幕支援、目前模式能力與證據來源，證據衝突時保留未知。`display.rs::classify` 以同解像度最高更新率與現況差最少 5 Hz 作判定。主螢幕連接內顯而另有獨顯會標示 OutputOnIgpu，顯示輸出路徑本身不能證明遊戲在哪張卡運算。
- `diag-platform/src/smbios.rs::summarize` 根據至少兩個列出的插槽且只有一條記憶體推定 SingleChannel。已知容量、料號或額定速度有差異會標記 DimmMismatch。額定高於實際配置且 DDR4 不高於 2400 或 DDR5 不高於 4800 MT/s 會標記 RamBaseClock。這些條件來自韌體欄位，無法直接量測控制器交錯或 BIOS 設定。
- `system/devices/bar.rs::Apertures::add` 以單一獨顯已配置的資源視窗達 2 GiB 或該卡專用記憶體一半推斷大 BAR。`system/guard.rs::apply_runtime` 分辨執行狀態與設定來源。`system/devices.rs::collect` 可列出 Code 22，但單獨 Code 22 不觸發 DeviceProblemCode。`system/churn.rs::Counts` 以相同裝置實例統計 24 小時內異常與成對重啟，單一實例達 5 筆觸發，範圍包括 PnP 及 USB。這些記錄無法逐筆換算成實體拔插次數。
- `diag-session/src/runtime.rs::capture` 以單調時鐘排程，超時跳過過期時段。`etw.rs` 在同 PID 優先採主要 DXGI 呈現串流，最終報告會重播延後送達的 ETW 資料。`rules.rs::frame_stats` 用有效間隔平均值換算 FPS，1% Low 取最慢的 `ceil(N/100)` 筆間隔平均後再換算。切換程序或即時預覽使用近期基準，單一程序的最終分析可用整段平均。小樣本的 1% Low 可能完全由最慢一幀決定。Present 間隔不保證等於面板實際顯示時間。
- `rules.rs::Detector::detect` 預設幀時間須**大於**平均的 2.5 倍。單核心達 98% 且總 CPU 低於 85% 才標示單核心條件。效能相對近期基準下降至少 25% 或選定 GPU 降頻旗標可觸發 ThrottleActive，單次 CPU 負載變化也可能符合。ETW 錄製缺乏可用的 DPC 時長時，最終分析可退回 PDH 比例。該比例與單次微秒量測的意義不同。
- `pdh/query.rs::PATHS` 中的 Page Reads/sec 是系統分頁讀取操作率。首筆 MemoryPaging 亦可由靜態 RamBaseClock 引入，需查 `memory_tag` 或 `hard_page_faults_per_sec` 辨別。磁碟圖取各盤在該時段的平均讀取延遲中的最大值，無法還原單次 I/O 尾端延遲。`pdh/activity.rs::Activity::populate` 先挑出超過各自 CPU 或 GPU 門檻的背景程序，再依峰值選擇。峰值相同時採用較小的 PID。沒有超過門檻的程序時才以最高絕對峰值作參考。
- `diag-gpu/src/adapters/session.rs::SessionGpu::open` 優先選首張獨顯，PDH 程序 3D/Copy 則可以包含多卡。兩者同時出現不能直接當成同卡證據。`diag-session/src/evidence.rs::Window::apply` 排除啟動前已見記錄，用前後各兩秒容差。`rules.rs::aligned_events` 將每筆證據分配至最近的 UTC 樣本，等距時取較早者。多個標籤同時出現代表時間對齊，無法單憑標籤指定因果。

## 3　可覆核的測試與仍需實機確認的情況

| 領域 | 現有測試位置與例子 | 仍需驗證 |
|---|---|---|
| 事件及綁定 | `diag-events/src/correlation/tests.rs` 的 `window_is_inclusive_and_does_not_expand_with_related_anchors`、`simultaneous_distinct_records_survive_but_exact_duplicates_do_not`，`diag-core/tests/replay.rs` 的 `pci_match_requires_a_unique_endpoint_and_never_assigns_anonymous_tdr_twice` | 多端點共用根埠、過去拓撲、日誌輪替與跨重啟斷電 |
| SMART、評分 | `diag-storage/src/health/tests.rs` 的五組驗收、`hdd_crc_is_only_a_link_tag_and_does_not_change_the_hdd_score`，`native/tests.rs` 的 `nvme_log_denial_preserves_oacs_and_both_errors_and_blocks_start` | 不同韌體、轉接器及權限，ATA D0、D1、D5 可見性 |
| 掃描 | `diag-storage/src/reader/allocation/tests.rs` 的 `malformed_partition_layout_rejects_overlapping_or_misaligned_partitions`，`scan/tests.rs` 的 `changed_allocated_ranges_cannot_clear_a_pending_failure`、`repeated_errors_must_overlap_the_original_read_or_each_other` | 已授權測試卷的解鎖狀態、混合檔案系統、映射變動及中斷續掃 |
| GPU、平台 | `diag-gpu/src/nvapi/vrr.rs` 的 `positive_evidence_falls_back_independently_and_conflicts_stay_unknown`，`diag-platform/src/system/churn.rs` 的 `churn_is_per_instance_and_successful_boot_is_not_a_disruption` | 驅動版本改變、複製模式、產品可用通道、裝置日誌完整性 |
| 錄製、比較 | `diag-session/src/rules/tests.rs` 的 `no_mix_of_global_and_process_budgets`、`raw_events_match_exactly_one_nearest_sample_with_bounded_edges_and_ties`，`diag-model/tests/full_diff.rs` 的 `replacing_a_disk_does_not_transfer_smart_history` | 多 GPU、PID 重用、ETW 丟失、動態切換前景與相同型號無序號裝置 |

以上列出可追溯案例，並非實機通過聲明。詳細操作與觀察項目見 [Windows QA 清單](windows-qa.md)。
