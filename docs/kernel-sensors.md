# 硬體監控與 PawnIO 核心感測器

## 統一監控表

按主導覽列「硬體監控」開始取樣。所有硬件使用同一張表，每個裝置依次列出分類、感測器、當前值、最低和最高。即使 PawnIO 關閉或裝置拒絕存取，CPU 負載及有效頻率、記憶體用量、顯卡及磁碟仍會按來源可用程度更新。

1. 預設每秒取樣一次。可切換 500 ms、1 s、2 s 或暫停。首次啟動須先建立硬件清單及準備計數器。開始後即使切換頁面或縮小視窗，仍會在背景更新，方便記錄遊戲期間的極值。硬件查詢較慢時會延後下一輪。
2. 「暫停」保留畫面與極值，釋放統一監控的 PDH 與 GPU 查詢資源。恢復時重建速率基準，避免把暫停時段計入新讀數。「重設 Min/Max」即時把有效讀數的上下限設為此刻數值，缺值等待下一個有效樣本。重新啟動程式會開始新的監控週期。更換同一編號的裝置時會按識別資料清除舊極值。
3. 按箭頭展開硬件或分類。完全沒有讀數的分類預設摺疊，可手動展開。輸入 `temp`、`fan`、`vrm`、`hotspot` 或 `12v` 尋找讀數。搜尋保留硬件及分類，清除搜尋即恢復原來的展開狀態。複製按鈕輸出四欄純文字報表。
4. 關閉 PawnIO 會清除相關讀數與極值，使用者模式的歷史值保留。缺少來源時會顯示 N/A，間歇讀不到的項目不會當成零。警告色代表該測項達到程式的提示門檻或收到降頻等旗標。
5. 擷取快照及匯出會保留 `sensor_tree`。監控期間按目前表格記錄，暫停時保留上次取樣時間。尚未啟動監控時，一般快照使用該次擷取結果。比較快照只對照同一硬件、感測器 ID、標籤、來源及單位的有效數值。沒有 `sensor_tree` 的舊快照仍可開啟。

### 判讀數值

- 右上角顯示當前搜尋範圍內的有效讀數及總項目數。總數包括計算值、同一硬件的不同指標和選配探頭。按「缺值」只看沒有讀數的項目，再按一次還原。滑鼠移至該行可查看依據。沒有有效讀數不會自動判為硬件故障。
- 主板風扇的轉速訊號為 0，可能是風扇停轉、沒有接線或沒有回傳轉速。MSI PRO B660M-A WIFI DDR4 只列一個 PUMP_FAN 水泵接頭。顯卡驅動明確回報的 0 RPM 會保留，不會從 0% 推算轉速。
- DIMM 編號按 SMBus 位址排列，未必對應主板插槽。程式只在有效的 DDR4 SPD 基本頁檢查第 14 位元組的溫感聲明，不切換 EEPROM 頁面。標頭無效、沒有回應、已識別但取樣失敗分開處理。直接取得的有效溫度優先。
- CPU 每個實體核心彙整其邏輯處理器。有效頻率以系統回報的基準 MHz 乘 PDH Processor Performance 比率估算。加速狀態下效能可高於 100%，CPU 負載上限仍是 100%。這個頻率與瞬時倍頻可能不同。
- 顯卡按實體接合器分開。VRAM 讀取整張卡的用量。NVML 顯存溫度優先查詢欄位 82，備用查詢只接受明確的記憶體目標。3D 引擎電壓回報 0 mV 時保留缺值。AMD ADL 只有晶片功耗時標為 ASIC Power。
- NVMe 的 Composite 和兩個探頭分開列出。額外探頭回傳 0 K 表示該欄位未實作。Host Reads / Writes 用十進制 GB。直接連接的 ATA 磁碟如支援 Device Statistics，會以日誌 04h 第 01h 頁的有效邏輯磁區數乘以邏輯磁區大小，無法確認讀取量時不猜測 F2 單位。健康分是診斷估算，剩餘壽命由可用的耗損計數換算。電源開啟時間以小時計。
- 相同型號的主板可能有不同走線。主板電壓只在核對晶片內部通道，或核對主板型號、晶片及分壓比例後採用。CPU Vcore 接受 0.4–1.7 V，+3.3V 接受 2.8–3.7 V，+5V 接受 4.3–5.7 V，+12V 接受 10.5–13.5 V。這些區間用於排除錯誤輸入，不能單憑此判斷供電合格。


## 啟用與停止

桌面版採用新設定時，啟動後會在背景嘗試連接系統版或本機免安裝套件。手動關閉後會記住選擇。正式版仍由 Windows 要求管理員權限。使用受限權杖的版本若遇到存取被拒，可按「以系統管理員身分重開」。若已具備管理員權限仍無法開啟，請檢查實際錯誤及系統政策。

- 「平台與韌體」顯示封裝、核心、風扇、主板和記憶體讀數。點開「各核心溫度」看逐核心結果。風扇長條相對於本次最高 RPM，並非 PWM 百分比。
- 「系統總覽」只在有讀數時加上 CPU 封裝溫度、功耗、VRM 和 CPU_FAN 摘要。沒有可靠來源的數值顯示 N/A 或留空。
- 開始統一監控後，「即時輪詢」與監控表共用更新狀態。暫停讀數期間，背景服務安全檢查仍然運作。要結束連接，關閉頂部開關。
- 已連接時匯出的 JSON 帶有最新可用的 `kernel_sensors` 和 UTC 採樣時間。暫停輪詢後請留意採樣時間。關閉後不再附加讀數。Markdown 及平台差異比較支援 CPU 溫度、具名主板溫度和同名風扇 RPM。新舊快照沒有共同量測時，略過該項。

## 首次使用系統版

1. 首次使用建議下載 `*-windows-x64-full.zip` 到可信且可寫入的本機資料夾。一般 CPU、記憶體、GPU 及儲存監控可先直接使用。
2. 若系統沒有安裝 PawnIO，又沒有可用的本機免安裝套件，pc-diag 會驗證 `redist/PawnIO_setup.exe` 並顯示安裝引導。若不打算使用，可按「關閉自動啟用」。單按「×」只關閉當前提示。
3. 按「一鍵安裝並啟用核心感測器」才會重新驗證安裝程式、請求 Windows 授權及開啟官方互動安裝。建議使用標準版及預設安裝位置。**官方安裝程式會變更系統並安裝驅動。** pc-diag 本身只讀取安裝紀錄，沒有靜默安裝參數。完成後會自動重新偵測。若取消或失敗，可在原視窗重試。
4. 純程式版可由 [PawnIO 官網](https://pawnio.eu/) 取得安裝程式。缺少模組時從 [官方 0.2.12 發行頁](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12) 下載 `release_0_2_12.zip`，按「匯入模組 ZIP」。毋須解壓。已有連接要求時會按目前設定重試。
5. 原版安裝程式為 [Setup 2.2.0](https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0)，SHA-256 為 `1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032`。打包、偵測及按下安裝按鈕時均核對原始檔案和簽章。啟動前會鎖定原檔及目錄，直至安裝程序結束。

| 狀態 | 處理方式 |
|---|---|
| `MissingPawnIoDriver` | 未偵測到系統版或可用的本機套件。可按「前往 PawnIO 官網安裝」。 |
| `SystemDriverReadyMissingModules` / `MissingPortableModules` | 檢查缺少的檔名，匯入官方模組 ZIP。 |
| `ReadySystem` / `ReadyPortableLocal` | 已驗證檔案可供連接。數量代表讀入的模組映像，硬件取樣時才按需要向驅動載入。 |
| `BundledInstallerReady` | 已核對安裝器。按下安裝按鈕才會開啟官方程式。 |
| `CustomModule` | 雜湊與 0.2.12 清單不同，可查看完整 SHA-256。嚴格模式只接受已知雜湊。 |
| `SignatureOrTrustError` | 程式拒絕路徑、版本或簽章。核實官方安裝位置及支援版本，避免自行替換 DLL。 |
| `RequiresElevation` | 裝置或服務拒絕存取。請從系統管理員 PowerShell 重試。 |
| 防外掛提示 | 仍可連接，警告不會中止現有工作階段。舊快照的 `BlockedByAntiCheat` 只保留作歷史紀錄。 |
| `ReadOnlyLocation` | 將程式移至可寫的本機或 USB 目錄後再匯入。 |

## Windows 驗證指令

用 PowerShell 進入執行檔目錄。前兩項都不啟動驅動。

```powershell
.\diag-cli.exe sensors --pawnio off
.\diag-cli.exe sensors --check-files
```

第一項預期顯示 `Disabled` 及四欄使用者模式感測器表。第二項逐一列出八個本機檔案，完整通過顯示 `Verified`。檢查本機檔案不會建立服務、載入 DLL 或執行感測器模組。缺檔、不受支援的版本或簽章驗證失敗均傳回非零結束碼。這項檢查針對完整便攜檔案組，與已安裝的外部服務分開。

檢查官方安裝及匯入模組可用以下指令。`pawnio status` 列出偵測到的防外掛服務，透過已驗證的官方 DLL 短暫開啟及關閉系統裝置。免安裝套件只驗證檔案，不建立臨時服務。`import-modules` 只匯入檔案並逐一列出 SHA-256 和核對結果，不啟動感測器。

```powershell
.\diag-cli.exe pawnio status
.\diag-cli.exe pawnio import-modules "$HOME\Downloads\release_0_2_12.zip"
.\diag-cli.exe pawnio status
```

下列指令需要明確啟用 PawnIO。從系統管理員 PowerShell 執行，預設每秒更新，五秒後結束。重複一次並按 Ctrl+C 可驗證提早結束。使用 `sc.exe query` 只會查詢服務。

```powershell
sc.exe query PawnIO
sc.exe query pc_diag_pawnio
.\diag-cli.exe sensors --pawnio on --watch 5 --format table
sc.exe query pc_diag_pawnio
sc.exe query PawnIO
```

- 如原先沒有 `pc_diag_pawnio`，臨時模式正常結束後，預期查詢該名稱回報 1060（服務不存在）。若原有 `PawnIO` 正在運行，前後均應保持原狀。
- 偵測到防外掛時，桌面版顯示黃色提示。Windows 或防外掛仍可能拒絕存取裝置，亦可能影響遊戲啟動。查到服務名稱本身不能證明故障原因。
- 權限或檔案異常時檢查 `LoadFailed` 的原因。Windows 可能按本機驅動政策拒絕啟動，即使檔案預檢已通過。程式不會修改記憶體完整性、安全開機或驅動簽章政策。
- `--format json` 單次傳回一份 `UnifiedSensorTreeReport`，包括 `sampled_at_utc`、`pawnio_status` 和 `nodes`。每個節點包含 `groups`，各分類的 `rows` 有穩定 ID、單位、來源和極值。缺值列的選填 `issue.kind` 及相關原始值記錄判斷依據。舊快照沒有此欄時原因未知。加 `--watch` 則傳回陣列，由首個完整樣本開始計時。關閉、遇阻擋或缺檔時仍可連續監控使用者模式數據。

## 設定

既有設定檔沒有以下段落時採用相同預設。

```toml
[sensors]
poll_interval_ms = 1000

[kernel_sensors]
auto_enable = true
auto_prompt_bundled_installer = true
strict_module_hash_only = false
poll_interval_ms = 1000
```

- `auto_enable` 控制桌面啟動。手動開關會儲存至執行檔旁的 `config.toml`。若位置唯讀，只對本次生效。舊的 `enable_on_startup` 沿用原值，手動切換時轉為新欄位。原有 `block_on_anticheat` 已停用。
- `auto_prompt_bundled_installer` 只控制自動顯示安裝引導。關閉時仍可手動要求啟用及安裝。
- `strict_module_hash_only` 預設關閉。啟用時只載入符合 0.2.12 的已核實模組。
- CLI 的 `sensors` 預設關閉 PawnIO，`--pawnio auto` 依照 `auto_enable`，`--pawnio on` 只要求本次嘗試。設定不影響一般使用者模式讀數。
- `[sensors]` 控制統一表及 CLI 的輪詢間隔，接受 500、1000、2000 ms。`[kernel_sensors]` 的輪詢間隔為 250 至 60,000 ms。

## 檔案來源與服務模式

先唯讀查詢 HKLM 兩個登錄檔檢視中的 PawnIO 安裝紀錄，再核對 Windows 提供的 Program Files 目錄。只接受該目錄下的 `PawnIO\PawnIOLib.dll`。檢查路徑各層、拒絕重解析點、鎖定檔案，並驗證 SHA-256 及 Windows Authenticode。偵測到不可信的安裝會停止，避免降級載入其他 DLL。系統版僅在已驗證的 DLL 目錄及 System32 解析相依項目。本機免安裝 DLL 的相依項目只從 System32 解析。

每個模組先查執行檔旁的 `drivers\pawnio\`，再查系統安裝目錄內的 `Modules\` 及 `PawnIO.Modules\`。雜湊符合官方 0.2.12 時標記 `OfficialVerified`。自訂模組可以相同檔名替換，重新連接後生效。官方驅動仍會獨立驗證模組簽章，未簽署或介面不相容的模組可能無法使用。DLL 及 SYS 仍只接受已核實的 2.1.0 和 2.2.0 x64 映像，不提供手動略過檢查的選項。

匯入上限為 16 MiB，單檔最多 2 MiB。只取指定模組及 `COPYING` 或 `LICENSE` 文字，統一儲存成 `COPYING-Modules.txt`。在寫入前檢查整個封存檔的路徑、重複項、符號連結及可執行檔。使用同目錄暫存檔逐檔原子替換，遇到失敗會嘗試還原。若還原受阻，請保留 `.tmp` 備份。

| 檔案 | 已核實的來源及用途 |
|---|---|
| `PawnIOLib.dll` | [官方 2.2.0 x64](https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0)，動態呼叫四個 PawnIO 介面 |
| `PawnIO.sys` | [官方 2.1.0 x64](https://github.com/namazso/PawnIO.Setup/releases/tag/2.1.0)，臨時服務用 |
| `IntelMSR.bin` | Intel DTS、封裝及 RAPL |
| `AMDFamily17.bin`、`RyzenSMU.bin` | Ryzen 能量、SMN、受支援的 PM 表 |
| `LpcIO.bin` | Super I/O 識別及硬件監控通道 |
| `SmbusI801.bin`、`SmbusPIIX4.bin` | Intel 及 AMD 的記憶體溫度通道 |

六個模組取自 [PawnIO.Modules 0.2.12](https://github.com/namazso/PawnIO.Modules/releases/tag/0.2.12)。已手動放置的本機套件可保留 `COPYING-PawnIO.txt` 及 `COPYING-Modules.txt`。源碼及版本紀錄見 [PawnIO 與 PawnIOLib](https://github.com/namazso/PawnIO/tree/2.2.0)、[感測器模組](https://github.com/namazso/PawnIO.Modules/tree/0.2.12)。

- **ActiveAttachedSystem**　優先使用官方安裝的 DLL。可識別服務時亦會核對其映像。即使沒有同名 SCM 服務，仍能透過官方 `pawnio_open` 探測 PnP 裝置。只有實際開啟成功才顯示已連接。
- **ActiveAttached**　沒有系統 DLL、已有其他程式管理的官方驅動時，可用驗證過的本機 DLL 連接，無須本機 SYS。兩種連接現有裝置的模式均只釋放本程式的連接。
- **ActiveManaged**　沒有運行中的服務時，使用本機簽署的 2.1.0 驅動及獨立服務名 `pc_diag_pawnio`。此模式限原生 x64、Windows 組建 19041 或以上。[2.1.0 的 DriverEntry](https://github.com/namazso/PawnIO/blob/2.1.0/PawnIO/src/driver.cpp) 會建立裝置。[2.2.0 的 AddDevice](https://github.com/namazso/PawnIO/blob/2.2.0/PawnIO/src/driver.cpp) 需要即插即用裝置節點，因此 2.2.0 SYS 只供連接現有服務。程式不會建立永久裝置節點或改用未簽署版本。
- **同名服務**　先查詢服務狀態與驅動路徑。已運行的驅動需通過既有簽章及雜湊檢查才可附加。僅當已停止的服務符合臨時服務設定且指向此副本已驗證的驅動時，才可直接啟動。清理舊登記並重建還要求原套件目錄仍在、其中的 pc-diag 執行檔與本次版本逐位元組相同且驅動檔確已不存在。建立時遇到 1073 會立即重新查詢。若其他程式搶先啟動服務（1056），會放棄控制權並重新驗證後附加。1072 表示 Windows 尚未釋放服務，短暫重試後仍失敗，可關閉其他硬體監控程式或重新開機再試。
- **清理**　只有本次建立或從停止狀態成功啟動的已核對本機服務會進入關閉流程。連接失敗、正常退出、手動關閉或 CLI 收到 Ctrl+C 時，先關閉所有執行器，再核對設定並要求停止和刪除該臨時服務。官方安裝的服務及其他已運行的服務維持原狀。若 Windows 拒絕停止、仍有外部控制代碼、強制終止程序或突然斷電，無法保證立即清理。出現異常時以上述查詢指令核對。不要按名稱直接刪除不明來源的服務。
- **防外掛提示**　唯讀查詢 vgk、vgc、EasyAntiCheat、EasyAntiCheat_EOS、BEService、BEDaisy、FACEIT、ACE-BASE，連接後定期重查。偵測到服務或無法確認狀態時不主動中斷。清單不保證涵蓋所有第三方軟件。程式不操作、停用或規避任何防外掛。
- **互斥**　LPC 及記憶體讀取共用 `Global\Access_ISABUS.HTP.Method`。SMBus 另取 `Global\Access_SMBUS.HTP.Method`，AMD SMN 和 SMU 另取 `Global\Access_PCI`。每把鎖均限等 80 ms。逾時或上一個擁有者異常離開時跳過相關通道，其他可用讀數保留。

## 讀數界限

- Intel 按實體核心選取一個邏輯處理器。取不到可信的 TjMax 時按規格使用 100°C 作後備，這種情況可能有偏差。RAPL 按兩次能量讀數及單調時鐘計算平均功率，處理 32 位元回繞。首個樣本可缺少功耗，CLI 會在需要時補取第二次讀數。
- AMD 依處理器系列與型號解碼。只採用已核實的 SVI2 電壓通道與支援的 SVI3 相關 PM 表讀數。PPT 只解碼 `0x00540004` 和 `0x00621202` 表，其他可用機型採用封裝能量差。Granite Ridge 未確認 Vcore 時留空。
- Super I/O 在兩個標準埠尋找第一個已支援的監控器。支援 Nuvoton NCT6791D、6792D、6793D、6795D 至 6799D，及 ITE IT8613E、8620E、8625E、8628E、8655E、8665E、8686E、8688E、8689E、8728F、8792E。共用識別碼會保留多個候選型號。MSI 部分主板另支援 NCT6687D。只有主板及晶片符合已知通道配置時才套用具名標籤，其他使用 Fan 或 TMPIN 編號。
- 記憶體依裝置身份識別 DDR4 TSOD 及 DDR5 SPD5118。DIMM 編號按匯流排地址排列，未必等同主板插槽絲印。沒有探頭、匯流排被鎖或模組不支援時不填值。
- 溫度範圍為 1 至 135°C，排除 127°C。風扇只接受 100 至 15,000 RPM。未校準的供電軌不估算。未提供風扇控制、超頻、壓力測試或燒機操作。

## 開發及驗收

GitHub 完整版另含官方安裝程式及六個微模組，未拆包分發 SYS 或 DLL。授權全文、[第三方聲明](THIRD_PARTY_NOTICES.md)及對應原始碼 ZIP 放在 `drivers/pawnio/`。舊版更新器取得純程式版。更新完整包會保留原有本機驅動與自訂模組。

離線測試涵蓋防外掛提示、安裝器竄改、權限不足、啟動失敗、現有及臨時服務清理、背景停止、鎖競爭、數值解碼、舊快照、JSON 和 Markdown。合成畫面只驗證顯示。讀數準確性、實際驅動載入與卸載需在目標硬件上另作核對。
