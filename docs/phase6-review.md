# Phase 6 獨立審查

**結果**　新增 Windows 呼叫未發現阻擋發布的緩衝區、句柄所有權或寫入權限問題。覆核範圍包括 Windows x64 原始碼、Windows SDK 10.0.26100.0、`windows` 0.101.0 產生的繫結、離線測試及兩份舊快照。

## 原生查詢與資源釋放

下表路徑相對於 `crates/diag-platform/src/readiness/`。

| 檔案與函式 | 已核對項目 | 失敗處理與限制 |
| --- | --- | --- |
| `native.rs` · `version` | `RtlGetVersion` 和 `NtQuerySystemInformation` 由 `ntdll.dll` 匯入。版本結構指定完整長度，編譯時核對共同前綴。架構取自 `GetNativeSystemInfo`。 | 缺少組建、產品或未知架構時保留未確認狀態。 |
| `native.rs` · `integrity`、`debugger`、`dma` | [CI 查詢](https://learn.microsoft.com/en-us/windows/win32/api/winternl/nf-winternl-ntquerysysteminformation)使用兩個 ULONG，長度 8 位元組，選項偏移 4。偵錯和 DMA 各使用完整對齊的 DWORD 作緩衝區，傳入 2 和 1 位元組。分別檢查 NTSTATUS、回傳長度與 BOOLEAN 範圍。 | [NT 私有結構](https://github.com/winsiderss/phnt/blob/master/ntexapi.h) `0x23`、`0xCA` 可能隨 Windows 改變。長度異常及不支援的類別保留原因。DMA Guard 原則僅供參考，無法證明 IOMMU 硬體能力。 |
| `boot.rs` · `uefi`、`secure_boot`、`elevated`、`efi_if_elevated` | `GetFirmwareType`、`RegGetValueW` 限 DWORD、`TOKEN_QUERY`、提升後選讀一個 [EFI 位元組](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getfirmwareenvironmentvariablew)。權杖由 `Owned<HANDLE>` 持有。 | 權杖提升後仍可能缺少 EFI 讀取特權。保留讀取錯誤，不調整權杖。依項目規則，登錄值缺失列 Fail，存取遭拒列 Warn。 |
| `boot.rs` · `windows_volume_name`、`open_metadata`、`windows_disk`、`query_layout` | 系統目錄 → 掛載點 → 磁碟區 GUID → [實體磁碟範圍](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_volume_get_volume_disk_extents) → [分割區配置](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-ioctl_disk_get_drive_layout_ex)。`OPEN_EXISTING`、零存取權。配置查詢拒絕存取時才重試 `GENERIC_READ`。句柄由 `Owned` 釋放。 | 多範圍、長度不足、分割區數超出緩衝區容量均保留未確認狀態。無磁區寫入、格式化或分割區轉換。 |
| `tpm.rs` · `load`、`request`、`read` | `libloading` 使用系統目錄絕對路徑與 [LOAD_LIBRARY_SEARCH_SYSTEM32](https://learn.microsoft.com/en-us/windows/win32/api/libloaderapi/nf-libloaderapi-loadlibraryexw)。依 SDK `shared/tbs.h` 核對三個 WINAPI 簽名、裝置資訊 16 位元組及[版本二參數](https://learn.microsoft.com/en-us/windows/win32/api/tbs/ns-tbs-tbs_context_params2) 8 位元組。只設 `includeTpm20` 位元 2。先解析關閉函式，成功取得非空工作階段即[關閉](https://learn.microsoft.com/en-us/windows/win32/api/tbs/nf-tbs-tbsip_context_close)，DLL 在呼叫期間保持有效。 | 缺檔、缺符號及不明回傳值保留 Unavailable。無 TPM 命令提交。[建立工作階段](https://learn.microsoft.com/en-us/windows/win32/api/tbs/nf-tbs-tbsi_context_create)可由 Windows 按需啟動 TPM Base Services。 |
| `services.rs` · `read`、`inspect`、`status`、`start_type`、`Handle::drop` | 本機 SCM 僅 `SC_MANAGER_CONNECT`。兩項 [Vanguard 服務](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-openservicew)僅 `SERVICE_QUERY_CONFIG` 與 `SERVICE_QUERY_STATUS`。對齊的 [8 KiB 配置緩衝區](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryserviceconfigw)只讀取 `dwStartType`。所有成功開啟的句柄交由 [CloseServiceHandle](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-closeservicehandle) 釋放。 | 未請求啟停或更改配置的權限。兩項服務均明確回報不存在才顯示 Not Installed。存取受限時須同時查看兩項狀態字串，`installed=false` 單獨不足以證實未安裝。 |

## 事件通道

- `diag-events/src/eventlog/native.rs` 的 `channel_enabled` 核對 [EVT_VARIANT](https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtgetchannelconfigproperty) 長度與布林型別後才讀取聯合欄位。頻道配置與事件讀取分別處理。
- `open_query`、`visit_channel_xml`、`Handle::drop` 保持[查詢與建立執行緒一致](https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtquery)。每批最多 16 項。[事件句柄](https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtnext)在解析前交由 RAII 管理，先於查詢句柄釋放。
- `render`、`decode_xml` 以[位元組數](https://learn.microsoft.com/en-us/windows/win32/api/winevt/nf-winevt-evtrender)計算容量。單項上限 16 MiB，檢查偶數長度、邊界、結尾 NUL 與 UTF-16。此限制只涵蓋單一事件。
- `diag-events/src/timeline/activity.rs` 的 `query`、`collect_activity` 使用固定頻道、提供者與識別碼，UTC 範圍由程式建立。單一頻道失敗會記入 `channel_warnings`。事件細節可能含使用者名稱、程序路徑和裝置識別資料，對外提供前須檢視。

## 舊快照及文字驗證

- `diag-model/src/lib.rs` 的 `SystemSnapshot.timeline` 與 `hardware.rs` 的 `PlatformReport.valorant_readiness` 均採用 Serde 預設值及空值省略。`SnapshotDiff::between` 僅比較雙方均有的新增模組。
- 實際兩份 Phase 5 JSON 均有平台資料且缺少兩個新欄位。以除錯版 `diag-cli --no-elevate diff <old> <new> --format json` 比較成功，舊版差異群組存在，`timeline_changes` 和 `valorant_changes` 均省略。比較前後兩份原檔 SHA-256 各自一致。
- 210 個靜態項目。兩種語言逐項驗證代碼、符號、說明、參數、成因和位置。異常項每項各有 2 至 4 個成因及檢查位置。10 項就緒參考均覆蓋雙語，測試矩陣中所有 Warn / Fail 均有檢查位置。指定禁用詞僅見於測試斷言。
- 初版獨立離線測試共 57 項通過。涵蓋字典 9、就緒手冊 1、平台 14、事件讀取 17、時間軸 11、舊快照 1、CLI 4。另以 CLI 驗證 11 組離線代碼查詢。

```powershell
cargo test --locked --offline -p diag-model --lib code_catalog
cargo test --locked --offline -p diag-model --lib readiness_guide
cargo test --locked --offline -p diag-platform --lib readiness
cargo test --locked --offline -p diag-events --lib eventlog
cargo test --locked --offline -p diag-events --lib timeline
cargo test --locked --offline -p diag-core --test activity phase5_json
cargo test --locked --offline -p diag-cli activity::tests
```

本輪審查沒有提升權限、修改服務、移除 DLL 或改動韌體。拒絕存取及故障路徑採用離線測試或原始碼覆核。遊戲啟動結果、不同 Windows 組建的私有結構行為及實際句柄峰值不在本輪量測範圍。

## HVCI 判定覆核

- 以 `KEY_QUERY_VALUE` 開啟 Device Guard 的 HVCI 情境機碼，交由 `Owned<HKEY>` 管理。用 [RegQueryInfoKeyW](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regqueryinfokeyw) 讀取整個機碼最後寫入時間，保留 100 奈秒精度。無法由此指認變更的值或操作者。
- WMI 的設定和執行陣列分別讀取。核心完整性選項 0x400 與 0x800 分別標示 HVCI 啟用及稽核，與一般驅動簽章驗證分開。GP 及 CSP 快取保留原值。交叉驗證時不自行推斷政策的優先次序。
- 固定查詢 CodeIntegrity 頻道及提供者，僅處理 3087、3111、3074。排除一般應用程式封鎖 3077 及呼叫端程序名稱。讀取錯誤保留已知計數和警告，未發現事件不能保證所有驅動相容。程式沒有內嵌或自動下載外部掃描工具。
- 舊快照的設定後備值及代碼手冊修訂不列作運行變更。已測試正反向比較、啟用後的狀態差異、VBS 差異、JSON 往返、Markdown 輸出及中英文窄視窗。
