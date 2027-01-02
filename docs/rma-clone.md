# RMA 工具 · 系統複製與遷移

**開始複製會清除所選實體磁碟的全部分區，包括沒有磁碟代號的 EFI、復原及資料分區。** 先另行備份、核對型號、序號及容量。若只是建立母檔，使用「僅封裝 .wim 母檔」，無需選取目標磁碟。已存在的輸出 WIM 不會被覆寫。

## 操作順序

1. 開啟「RMA 工具 → 系統複製與遷移」。外置模式只接受 Windows 識別為 USB 的實體磁碟。使用內置模式須另外授權清除內置磁碟。僅封裝模式不會執行分割、引導或離線登錄修改。
2. 選擇本機正在運作的 C:、另一個可讀取的離線 Windows 分區，或本機現成的 WIM 及其索引。請使用可信的來源。先在 Windows 解鎖 BitLocker 分區，移除其他不需要的可移除磁碟，並保存正在編輯的工作。
3. 選取現有的本機暫存目錄。分區來源須先封裝 WIM，暫存空間至少為估計已用量的 60%。實際壓縮比不固定，資料壓縮後仍可能佔用更多空間。請預留足夠空間並使用支援大型檔案的檔案系統。離線來源的暫存目錄須位於其他分區。
4. 如需保留母檔，選擇尚不存在的 WIM 名稱。同步工具會複製本機的兩個程式、設定、資料及可用的 PawnIO 檔案。資料可能含序號、事件與客戶診斷記錄，交機前請核對授權及私隱。工具目的地必須是全新的 Tools\pc-diag 目錄。
5. 預檢會列出容量、動態磁碟代號、阻擋原因及離線登錄計畫。實際部署需要管理員權限及手動輸入 WIPE DISK N，N 必須與目前選取的實體磁碟編號完全一致。重新選擇、刷新或更換媒體後要再次確認。
6. 執行時保持供電及連線穩定。「安全中止」會要求停止，部分原生操作需待安全邊界才結束。請等清理結果，勿直接拔碟。**開始清除分區後無法用取消還原原資料**。若中斷，目標可能不能開機。

## 唯讀 CLI

下列範例只做盤點及預檢。例子使用 Disk 2 及 D:\ 做佔位，請先按盤點結果作相應選擇。未提供手動確認字串的預檢會報告阻擋原因並回傳非零退出碼。預檢不會自動補上確認碼。

~~~powershell
.\diag-cli.exe rma disks
.\diag-cli.exe rma disks --format json
.\diag-cli.exe rma clone --dry-run --source live --target-disk 2 --confirm-wipe-disk 2 --scratch-dir D:\
.\diag-cli.exe rma clone --dry-run --source D:\Images\master.wim --index 1 --target-disk 2 --confirm-wipe-disk 2 --mode internal-migration --allow-internal-target --scratch-dir D:\ --format json
.\diag-cli.exe rma clone --dry-run --source live --capture-only --scratch-dir D:\ --keep-wim D:\Images\master.wim
.\diag-cli.exe rma clone --help
~~~

- 來源參數接受 live、C:、離線分區代號如 E:，或絕對 .wim 路徑。CLI 中重覆磁碟編號只作交叉核對。真正執行時，請於互動終端依提示輸入完整確認字串，或用明確的 --confirm 參數。不要將清碟授權寫入自動化腳本。
- 不能將暫存目錄或輸出 WIM 放回同一個離線來源磁碟區，即使兩者使用不同盤符。預檢會比對實體碟及磁碟區 GUID。跨越掛載點、重導路徑或無法核實底層實體碟時會停止。
- 目標至少需要來源估計已用容量加上 10% 或 4 GiB 的較大者。同步工具的容量會另計。排除檔案中無法可靠讀取、無法確定實際配置量的項目保守計入，不將未讀取資料當作零。
- 盤點的可選狀態只表示該次檢查的磁碟角色。預檢還會檢查來源、工具、暫存、WIM 輸出的位置、工序所需代號及權限。無法核對實體位置、識別碼重複或媒體更換均拒絕寫入。請勿從要清除的磁碟執行本工具。

## 部署範圍

- 正在運作的 C: 使用 VSS。分區來源以 DISM 封裝，排除根目錄的分頁、休眠、交換檔、資源回收筒、系統磁碟區資訊及指定暫存目錄。既有 WIM 直接檢查索引、展開容量、Windows 核心及離線 SYSTEM 檔。Windows 工具本身可能產生系統診斷日誌。
- 分割程序完成唯讀核對後會停下來等候主程式。主程式再次核實磁碟身份、來源、暫存、空閒盤符及取消狀態，全部通過才會放行。未收到放行訊號時，不會開始清碟。
- 重新核對後重建 GPT，建立 260 MiB FAT32 EFI 與剩餘空間的 NTFS Windows 分區。這是系統映像遷移，其他資料分區、OEM 復原環境及原來的磁碟布局不會一併還原。
- 格式化前會比對原分區的 GPT 識別碼、起始位置及容量，掛載時核對磁碟區 GUID。僅指定目標 EFI 執行 BCDBoot。離線 SYSTEM 暫時掛載於 HKLM\PC_DIAG_RMA_SYS，並依該映像的 Select 資訊處理控制集。若掛載位置已被佔用會中止。只有本次建立的掛載才會卸載。
- 外置模式啟用可攜設定、USB 及 NVMe 開機驅動，停用目標的快速啟動與自動裝置加密，預設套用 SanPolicy=4。這不會解密來源磁碟。內置模式恢復 PortableOperatingSystem=0、NVMe 和 AHCI 開機驅動，保留原來的 SAN 設定。由外置系統移回內置時，如需恢復 SanPolicy=1，請明確勾選該項。
- 驗收確認核心檔、BCD、離線 Hive、VSS 與 EFI 臨時代號清理狀態。請再以備用媒體於獨立測試機驗證冷開機、驅動程式及 Windows Update。開機結果會受映像、韌體、安全啟動及儲存驅動影響。Microsoft 已從 Windows 10 2004 及後續版本移除 Windows To Go，請勿假設每部機都能從外置 Windows 啟動。

## Microsoft 技術資料

- [DISM 映像管理參數](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/dism-image-management-command-line-options-s14?view=windows-11)
- [BCDBoot 的 /s 與 UEFI 設定](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/bcdboot-command-line-options-techref-di?view=windows-11)
- [Windows To Go 支援範圍](https://learn.microsoft.com/en-us/previous-versions/windows/it-pro/windows-10/deployment/windows-to-go/windows-to-go-overview)
- [VSS 備份準備程序](https://learn.microsoft.com/en-us/windows/win32/vss/overview-of-pre-backup-tasks)
