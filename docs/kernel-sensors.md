# 硬體監控與 PawnIO 核心感測器

## 統一監控表

按主導覽列「硬體監控」開始取樣。所有硬件使用同一張表，每個裝置依次列出分類、感測器、當前值、最低和最高。即使 PawnIO 關閉或被反作弊服務阻擋，CPU 負載及有效頻率、記憶體用量、顯卡及磁碟仍會按來源可用程度更新。

1. 預設每秒取樣一次。可切換 500 ms、1 s、2 s 或暫停。首次啟動須先建立硬件清單及準備計數器。開始後即使切換頁面或縮小視窗，仍會在背景更新，方便記錄遊戲期間的極值。硬件查詢較慢時會延後下一輪。
2. 「暫停」保留畫面與極值，釋放統一監控的 PDH 與 GPU 查詢資源。恢復時重建速率基準，避免把暫停時段計入新讀數。「重設 Min/Max」即時把有效讀數的上下限設為此刻數值，缺值等待下一個有效樣本。重新啟動程式會開始新的監控週期。更換同一編號的裝置時會按識別資料清除舊極值。
3. 按箭頭展開硬件或分類。完全沒有讀數的分類預設摺疊，可手動展開。輸入 `temp`、`fan`、`vrm`、`hotspot` 或 `12v` 尋找讀數。搜尋保留硬件及分類，清除搜尋即恢復原來的展開狀態。複製按鈕輸出四欄純文字報表。
4. 關閉 PawnIO 會清除相關讀數與極值，使用者模式的歷史值保留。缺少來源時會顯示 N/A，間歇讀不到的項目不會當成零。警告色代表該測項達到程式的提示門檻或收到降頻等旗標。
5. 擷取快照及匯出會保留 `sensor_tree`。監控期間按目前表格記錄，暫停時保留上次取樣時間。尚未啟動監控時，一般快照使用該次擷取結果。比較快照只對照同一硬件、感測器 ID、標籤、來源及單位的有效數值。沒有 `sensor_tree` 的舊快照仍可開啟。

### 判讀數值

- CPU 每個實體核心彙整其邏輯處理器。有效頻率以系統回報的基準 MHz 乘 PDH Processor Performance 比率估算。加速狀態下效能可高於 100%，CPU 負載上限仍是 100%。這個頻率與瞬時倍頻可能不同。
- 顯卡按實體接合器分開。VRAM 讀取整張卡的用量。GPU 風扇百分比與 RPM 各自取值，不能由百分比推算轉速。零轉速的 RPM 根據過濾範圍留空。記憶體接面溫度及核心電壓依賴驅動支援。AMD ADL 只有晶片功耗時標為 ASIC Power。
- NVMe 的 Composite 和兩個探頭分開列出，未配置探頭留空。Host Reads / Writes 用十進制 GB。健康分是診斷估算，剩餘壽命是可用的耗損計數換算。ATA 讀取累計量沒有通用單位，沒有可靠換算就留空。電源開啟時間以小時計。
- 相同型號的主板可能有不同走線。主板電壓只在核對晶片內部通道，或核對主板型號、晶片及分壓比例後採用。CPU Vcore 接受 0.4–1.7 V，+3.3V 接受 2.8–3.7 V，+5V 接受 4.3–5.7 V，+12V 接受 10.5–13.5 V。這些區間用於排除錯誤輸入，不能單憑此判斷供電合格。


## 啟用與停止

預設不連接 PawnIO。開啟「平台與韌體」或擷取一般快照均不會啟動驅動。請在受信任的本機目錄使用解壓後的 x64 版本。要測試核心讀數，在沒有進行遊戲、沒有其他程式操作硬件的情況下，手動按頂部「核心感測器 (PawnIO)」。

- 「平台與韌體」顯示封裝、核心、風扇、主板和記憶體讀數。點開「各核心溫度」看逐核心結果。風扇長條相對於本次最高 RPM，並非 PWM 百分比。
- 「系統總覽」只在有讀數時加上 CPU 封裝溫度、功耗、VRM 和 CPU_FAN 摘要。沒有可靠來源的數值顯示 N/A 或留空。
- 開始統一監控後，「即時輪詢」與監控表共用更新狀態。暫停讀數期間，背景服務安全檢查仍然運作。要結束連接，關閉頂部開關。
- 已連接時匯出的 JSON 帶有最新可用的 `kernel_sensors` 和 UTC 採樣時間。暫停輪詢後請留意採樣時間。關閉後不再附加讀數。Markdown 及平台差異比較支援 CPU 溫度、具名主板溫度和同名風扇 RPM。新舊快照沒有共同量測時，略過該項。

## Windows 驗證指令

用 PowerShell 進入執行檔目錄。前兩項都不啟動驅動。

```powershell
.\diag-cli.exe sensors --pawnio off
.\diag-cli.exe sensors --check-files
```

第一項預期顯示 `Disabled` 及四欄使用者模式感測器表。第二項逐一列出八個本機檔案，完整通過顯示 `Verified`。檢查本機檔案不會建立服務、載入 DLL 或執行感測器模組。缺檔、不受支援的版本或簽章驗證失敗均傳回非零結束碼。這項檢查針對完整便攜檔案組，與已安裝的外部服務分開。

下列指令需要明確啟用 PawnIO。從系統管理員 PowerShell 執行，預設每秒更新，五秒後結束。重複一次並按 Ctrl+C 可驗證提早結束。使用 `sc.exe query` 只會查詢服務。

```powershell
sc.exe query PawnIO
sc.exe query pc_diag_pawnio
.\diag-cli.exe sensors --pawnio on --watch 5 --format table
sc.exe query pc_diag_pawnio
sc.exe query PawnIO
```

- 如原先沒有 `pc_diag_pawnio`，臨時模式正常結束後，預期查詢該名稱回報 1060（服務不存在）。若原有 `PawnIO` 正在運行，前後均應保持原狀。
- 若反作弊服務運行中，預期顯示 `BlockedByAntiCheat` 及命中的服務名稱。此時不會建立服務或連接驅動。開關鎖定時可在平台頁按「重新檢查」，只重查服務，不會自動重開。毋須停用任何安全服務。
- 權限或檔案異常時檢查 `LoadFailed` 的原因。Windows 可能按本機驅動政策拒絕啟動，即使檔案預檢已通過。程式不會修改記憶體完整性、安全開機或驅動簽章政策。
- `--format json` 單次傳回一份 `UnifiedSensorTreeReport`，包括 `sampled_at_utc`、`pawnio_status` 和 `nodes`。每個節點包含 `groups`，各分類的 `rows` 有穩定 ID、單位、來源和極值。CLI 已由上一版只傳回核心讀數改為統一報表，讀取舊 `status` 鍵的腳本請改用 `pawnio_status`。加 `--watch` 則傳回陣列，由首個完整樣本開始計時。關閉、遇阻擋或缺檔時仍可連續監控使用者模式數據。

## 設定

既有設定檔沒有以下段落時採用相同預設。

```toml
[sensors]
poll_interval_ms = 1000

[kernel_sensors]
enable_on_startup = false
block_on_anticheat = true
poll_interval_ms = 1000
```

`auto` 跟隨 `enable_on_startup`，亦為 `sensors` 命令的預設。設定為 true 會讓桌面版及 `sensors --pawnio auto` 主動嘗試連接。其他 CLI 命令不會啟動 PawnIO。頂部開關只作用於本次執行。`[sensors]` 控制統一表及 CLI 的輪詢間隔，接受 500、1000、2000 ms。`[kernel_sensors]` 控制尚未啟用統一監控時的原有核心輪詢，範圍為 250 至 60,000 ms。反作弊檢查是必要條件，將 `block_on_anticheat` 設為 false 會觸發設定錯誤。CLI 明確選 `off` 仍可執行。

## 檔案來源與服務模式

本機檔案位於執行檔旁的 `drivers\pawnio\`。程式使用固定檔名、SHA-256 及 Windows 本機信任驗證。每個官方模組的完整位元組先經比對，載入時再交由簽署版本的 PawnIO 驗證。程式不會自動下載、安裝或更新檔案。若手動替換成其他版本，須重新核對版本及 ABI，並更新源碼中的檔案清單才能接受。

| 檔案 | 隨附版本及用途 |
|---|---|
| `PawnIOLib.dll` | [官方 2.2.0 x64](https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0)，動態呼叫四個 PawnIO 介面 |
| `PawnIO.sys` | [官方 2.1.0 x64](https://github.com/namazso/PawnIO.Setup/releases/tag/2.1.0)，臨時服務用 |
| `IntelMSR.bin` | Intel DTS、封裝及 RAPL |
| `AMDFamily17.bin`、`RyzenSMU.bin` | Ryzen 能量、SMN、受支援的 PM 表 |
| `LpcIO.bin` | Super I/O 識別及硬件監控通道 |
| `SmbusI801.bin`、`SmbusPIIX4.bin` | Intel 及 AMD 的記憶體溫度通道 |

六個模組取自 [PawnIO.Modules 0.2.12](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12)。本機組合使用官方簽署版。隨附授權文字為 `COPYING-PawnIO.txt` 及 `COPYING-Modules.txt`。源碼及版本紀錄見 [PawnIO](https://github.com/namazso/PawnIO/tree/2.1.0)、[PawnIOLib](https://github.com/namazso/PawnIOLib)、[感測器模組](https://github.com/namazso/PawnIO.Modules/tree/0.2.12)。發行包與模組版本分開管理。

- **ActiveAttached**　偵測到運行中的官方 PawnIO 服務時，會核對現有服務的映像。支援已核實的 2.1.0 和 2.2.0 x64 版本。使用本機 DLL 與模組，無須本機 SYS。關閉時只釋放本程式的連接。
- **ActiveManaged**　沒有運行中的服務時，使用本機簽署的 2.1.0 驅動及獨立服務名 `pc_diag_pawnio`。此模式限原生 x64、Windows 組建 19041 或以上。[2.1.0 的 DriverEntry](https://github.com/namazso/PawnIO/blob/2.1.0/PawnIO/src/driver.cpp) 會建立裝置。[2.2.0 的 AddDevice](https://github.com/namazso/PawnIO/blob/2.2.0/PawnIO/src/driver.cpp) 需要即插即用裝置節點，因此 2.2.0 SYS 只供連接現有服務。程式不會建立永久裝置節點或改用未簽署版本。
- **清理**　只有本次成功建立服務的控制代碼具有停止及刪除權。連接失敗、正常退出、手動關閉或 CLI 收到 Ctrl+C 時，先關閉所有執行器，再要求停止和刪除本程式的服務。即使停止失敗也會嘗試刪除。若 Windows 拒絕停止、仍有外部控制代碼、強制終止程序或突然斷電，無法保證立即清理。出現異常時以上述查詢指令核對。不要按名稱直接刪除不明來源的服務。
- **反作弊閘門**　查詢 vgk、vgc、EasyAntiCheat、EasyAntiCheat_EOS、BEService、BEDaisy、FACEIT、ACE-BASE。無法確認安全狀態時停止連接。取樣前重查，暫停輪詢時約每秒重查。查詢和服務狀態改變之間仍有時間差，清單也無法涵蓋所有第三方軟件。
- **互斥**　LPC 及記憶體讀取共用 `Global\Access_ISABUS.HTP.Method`。SMBus 另取 `Global\Access_SMBUS.HTP.Method`，AMD SMN 和 SMU 另取 `Global\Access_PCI`。每把鎖均限等 80 ms。逾時或上一個擁有者異常離開時跳過相關通道，其他可用讀數保留。

## 讀數界限

- Intel 按實體核心選取一個邏輯處理器。取不到可信的 TjMax 時按規格使用 100°C 作後備，這種情況可能有偏差。RAPL 按兩次能量讀數及單調時鐘計算平均功率，處理 32 位元回繞。首個樣本可缺少功耗，CLI 會在需要時補取第二次讀數。
- AMD 依處理器系列與型號解碼。只採用已核實的 SVI2 電壓通道與支援的 SVI3 相關 PM 表讀數。PPT 只解碼 `0x00540004` 和 `0x00621202` 表，其他可用機型採用封裝能量差。Granite Ridge 未確認 Vcore 時留空。
- Super I/O 在兩個標準埠尋找第一個已支援的監控器。支援 Nuvoton NCT6791D、6792D、6793D、6795D 至 6799D，及 ITE IT8613E、8620E、8625E、8628E、8655E、8665E、8686E、8688E、8689E、8728F、8792E。共用識別碼會保留多個候選型號。MSI 部分主板另支援 NCT6687D。只有主板及晶片符合已知通道配置時才套用具名標籤，其他使用 Fan 或 TMPIN 編號。
- 記憶體依裝置身份識別 DDR4 TSOD 及 DDR5 SPD5118。DIMM 編號按匯流排地址排列，未必等同主板插槽絲印。沒有探頭、匯流排被鎖或模組不支援時不填值。
- 溫度範圍為 1 至 135°C，排除 127°C。風扇只接受 100 至 15,000 RPM。未校準的供電軌不估算。未提供風扇控制、超頻、壓力測試或燒機操作。

## 開發及驗收

`scripts\package.ps1` 預設只封裝程式和文件。加 `-PawnioKit <已核實的目錄>` 才會收錄上述八個檔案和授權文字。封裝後自動解壓再驗證檔案和預設關閉狀態。

離線測試涵蓋服務阻擋、啟動失敗、現有及臨時服務清理、背景停止、鎖競爭、數值解碼、舊快照、JSON 和 Markdown。合成畫面只驗證顯示。讀數準確性、實際驅動載入與卸載需在目標硬件上另作核對。
