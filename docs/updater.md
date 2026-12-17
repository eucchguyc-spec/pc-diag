# 公開穩定版更新

## 使用者操作

指定的個人倉庫為 `eucchguyc-spec/pc-diag`。啟動檢查會先嘗試取得 `https://github.com/eucchguyc-spec/pc-diag/releases/latest/download/manifest.json` 和同一路徑的 `manifest.json.sig`。遠端尚未建立、仍為私人倉庫或尚無完整的公開穩定版時，檢查可能回報 HTTP 404。這不會妨礙離線診斷。

在桌面版按右上角的版本號。自動檢查有新版時只顯示徽章。手動檢查可再次查看已略過的版本。下載按鈕會於進行掃描、錄製、測速、CPU 檢測或儲存設定時暫停使用。開啟唯讀位置的更新提示後，可選擇前往 GitHub Releases 手動下載。

```powershell
.\diag-cli.exe update check
.\diag-cli.exe update check --format json
.\diag-cli.exe update apply
.\diag-cli.exe update apply --yes
```

`apply` 會先檢查及提示。非互動執行必須有 `--yes`。只有 CLI 的 `update apply --allow-downgrade` 可接受簽署正確、低於目前版本的穩定版。同版不重裝。此選項不會略過簽章、下載網址、大小、雜湊、最低支援版本或路徑驗證。

- 設定檔為執行檔旁邊的 `config.toml`。舊檔缺少 `[update]` 時沿用建置時設定。可設定 `enabled`、`check_on_startup`、`repo_owner`、`repo_name` 和 `skipped_version`。沒有倉庫身分時回報 `UpdateRepositoryNotConfigured`，沒有公鑰時回報 `UpdatePublicKeyNotBound`。
- 更新器直接透過 HTTPS 讀取公開 Releases 的 latest/download 兩份中繼資料，無須在用戶端登入。連接上限 3 秒，兩份文件共用 6 秒檢查限時，502、503、504 共用一次重試。下載 ZIP 限時 120 秒，上限 256 MiB。
- 檢查器先驗證 `manifest.json` 原始位元組，再解析版本、頻道和網址。若使用者確認後最新版已變，程式會中止，請重新檢查。驗簽及 SHA-256 保護的是發佈檔案，Windows 的執行檔簽章是另一項機制。
- 更新只使用執行檔所在目錄。下載至 `.update_staging/update.zip`，逐段核對長度和 SHA-256。解壓接受平鋪的兩個 EXE、README、LICENSE 及選用的 `drivers/pawnio/` 檔案。拒絕越界路徑、替代資料流、符號連結、重解析點及 ZIP 名稱衝突。
- 保留 `config.toml`、`reports/`、`snapshots/`、`logs/`、`data/`。只替換壓縮包提供的驅動檔案，未附帶的本機檔案原樣保留。更新本身不會自動安裝或啟動新的核心驅動。
- 只有由本程序建立的臨時服務可以被停止及刪除。若使用其他程式的 PawnIO，會唯讀查詢服務映像位置。指向本機驅動副本或無法安全判別時中止。3 秒內未確認釋放亦會停止更新。關閉相關監控軟件後再試。
- 替換每個檔案前先在同一目錄備份，發生錯誤依相反順序回滾。單檔改名為原子操作。若斷電、外部鎖定或儲存裝置故障阻斷回滾，切勿自行刪除 `.update_staging/rollback-required` 或舊檔。先備份完整目錄，從可信版本在另一資料夾重新解壓並核對資料。正常重新啟動會清理更新器所管理的 `.old`，仍被佔用的留到下次啟動。

## 一次性發佈設定

1. 使用 GitHub CLI 登入個人帳戶。簽署私鑰只可保存在倉庫外受限的資料夾，例如 `%USERPROFILE%\.pc-diag-signing\update_ed25519.key`。另行離線備份，切勿貼入聊天、Issue、設定檔或命令列。現有公鑰及 Secret 應繼續沿用。遺失私鑰時不可直接換公鑰，否則舊客戶端無法驗證。
2. `scripts/prepare-github.ps1` 只接受目前登入者的 `pc-diag` 倉庫。先核對帳戶和 remote。經授權建立新倉庫時才加 `-CreatePrivate`。需要設定且已確認未有簽署 Secret 時才加 `-SetSigningSecret`，腳本以子程序 stdin 直接傳送外部私鑰。已存在的 Secret 不會被換掉。腳本不會提交、推送、打標籤或改為公開。
3. 以已綁定的設定重新建置，確認版本號、倉庫擁有人、公開前清單、`UPDATE_SIGNING_PRIVATE_KEY` 名稱及 `BUNDLE_PAWNIO` 狀態。沒有明確授權時保持套件選項關閉。未確認前停在本機。
4. 經批准後才發佈。Workflow 只接受與工作區版本一致的穩定版標籤。它先測試與編譯，建立平鋪 ZIP、manifest、簽章，確認草稿中三個檔案名稱和大小相符後，才會發佈正式版。簽署 Secret 只傳入簽署步驟。若失敗，先查看失敗原因與草稿資產，不要手動公開半成品。

## v0.7.0 升級至 v0.7.1 驗收

1. 先確認公開的 v0.7.0 有三個資產，解壓到獨立可寫測試資料夾。保留另一個乾淨副本，比對設定與自建的 reports、snapshots、logs、data 測試檔。不要在唯一正式副本測試。
2. 用相同發佈公鑰建置 v0.7.1，更新版本說明，經確認並完成發佈後按工具列版本號。確認 v0.7.0 → v0.7.1、大小及驗簽標記。按「立即下載並重開更新」，等程式重新啟動，核對兩個 EXE 版本、保留檔雜湊及暫存目錄。必要時關閉仍在使用舊映像的另一實例後重開。
3. 一般發佈不帶驅動，核對所有既有 PawnIO 檔案雜湊不變。若日後授權容許附帶，須同時設定 Repository Variable `BUNDLE_PAWNIO=true`，並在受信任 runner 的 `drivers/pawnio/` 供應完整合法套件。新建的託管 runner 預設沒有這些本機檔案。
4. 用另一份 v0.7.0 測試副本，僅在正常安全檢查允許時手動啟用 PawnIO。確認是 ActiveManaged，執行含套件的更新。核對本程式的臨時服務已卸載，DLL、SYS 和 BIN 的 SHA-256 與 v0.7.1 包內檔案一致。重開後檢查根目錄及驅動目錄的更新備份已清除。不要為測試停用反作弊或安全保護。
5. 外部服務指向同一份本機驅動時，更新應在首次替換前終止。外部服務指向不同檔案時只可更新本機副本。兩種情況均不應由 pc-diag 停止或刪除外部服務。
