# 已知錯誤規則庫

## 使用方式

按桌面右上角的版本號，在軟件更新面板查看規則版本、條目數和上次檢查的 UTC 時間。關閉「自動更新規則庫」後，仍可按「立即檢查」取得及套用新版。程式更新與規則更新分開設定。短期離線不會中斷診斷。唯讀磁碟只在本次執行期間套用新規則，程式退出後重新使用可驗證的磁碟版本或內建版。

```powershell
.\diag-cli.exe rules check --format json
.\diag-cli.exe rules update --format table
```

`check` 只驗證清單。`update` 驗證並安裝資料。CLI 的記憶體模式只涵蓋該次進程。使用相同目錄的桌面程式會於下次檢查或啟動時讀取新版。

在執行檔旁邊的 `config.toml` 合併以下欄位。舊設定檔缺少欄位時套用預設值。保留現有的主程式更新設定。

```toml
[update]
rules_enabled = true
rules_auto_update = true
rules_check_interval_mins = 360
rules_startup_delay_secs = 4
rules_manifest_url = "https://eucchguyc-spec.github.io/pc-diag/rules/known-errors-manifest.json"
```

- 設定 `rules_enabled = false` 可停用線上功能及外部快取，只用內建規則。只接受編譯時指定的專案 Pages 端點。
- 一般檢查間隔下限 30 分鐘。連續失敗時依序等待 5、15、60 分鐘，再使用設定間隔。成功或 304 會恢復正常間隔。
- 退出會喚醒待命執行緒並取消工作。網絡請求之間、下載分段和重試等待期間都會檢查取消訊號，已阻塞的同步網絡呼叫可能需要等至該輪逾時。連線時限 3 秒，清單、簽章和規則檔每輪共用 6 秒。只在 DNS 解析逾時時等候 2 秒再給予一輪，整次檢查最多約 14 秒。其餘暫時性連線問題或 HTTP 502–504 共用一次短重試，不延長該輪時限。Pages 404 仍只會重讀一次清單，上游對表遇到 HTTP 非 200 仍會中止。
- `data/known-errors.json` 為純資料。其 `.sig` 保存原始清單的 Ed25519 簽章，`data/known-errors-manifest.json` 保存被簽署的原始位元組。每次載入均重驗簽章、相容性、大小、版本及 SHA-256。`data/known-errors.etag` 只用於快取有效時的清單條件請求。
- 同一個十六進位數值可以在兩個代碼表內有不同意義。查詢時可用 `BugCheck 0x124` 或 `LKE 141` 明確指定類型。自動新增的微軟符號一律標為資訊及待覆核，不會自動改成故障診斷。

## 首次部署

1. 在 [Settings → Pages](https://github.com/eucchguyc-spec/pc-diag/settings/pages) 的 **Build and deployment → Source** 選擇 **GitHub Actions**。確認倉庫允許 Pages、Actions 和 `github-pages` 環境從 `main` 部署。參考 [GitHub Pages 設定說明](https://docs.github.com/en/pages/getting-started-with-github-pages/configuring-a-publishing-source-for-your-github-pages-site)。
2. 確認 Actions Secret `UPDATE_SIGNING_PRIVATE_KEY` 與程式內建公鑰相符。簽章步驟使用 `--require-embedded`。不需要新增 PAT。若分支規則要求 PR，應先設計獲准寫入的自動化身分，或改成不回寫分支的部署方案。不要直接關閉整個分支保護。現行設計在推送失敗時不簽署也不部署。
3. 將規則檔及工作流程一同提交到預設分支。規則檔的 push 只做驗證、簽章和 Pages 部署，不抓取上游。GitHub Pages 會接收完整的網站內容。若專案日後另有網站，需先合併其輸出到 `_site`。
4. 從原始碼根目錄執行下列預演，先讀取實際缺額。超出 50 條會以非零狀態結束。第二行只作預演，不會修改來源檔。

   ```powershell
   .\target\release\diag-cli.exe rules sync-upstream --rules rules/known-errors.json --max-new 50 --dry-run
   .\target\release\diag-cli.exe rules sync-upstream --rules rules/known-errors.json --max-new 500 --dry-run
   ```
5. 確認缺額後，在 Actions → Signed known-errors database → Run workflow 選擇 `main`。只在首次同步將 `max_new` 設為核對過的缺額。若上游在預演後有變動而再次熔斷，先重新核對。排程仍會沿用 50。手動執行即使沒有新增，也會重新部署現有版本，可用來重試部署。
6. 驗證 [公開清單](https://eucchguyc-spec.github.io/pc-diag/rules/known-errors-manifest.json)、[清單簽章](https://eucchguyc-spec.github.io/pc-diag/rules/known-errors-manifest.json.sig) 和清單指定的版本檔，然後用支援此功能的桌面版或 CLI 檢查。尚未發佈此功能的舊版程式需要先升級程式本身。

每週一香港時間 04:23 同步。排程無變動便跳過部署。公開倉庫若連續 60 日沒有活動，GitHub 會自動停用排程，請定期查看 Actions。參考 [排程時區](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#onschedule) 及 [停用與重啟工作流程](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/disable-and-enable-workflows)。

## 人手維護與驗證

[Bug Check 代碼表](https://github.com/MicrosoftDocs/windows-driver-docs/blob/staging/windows-driver-docs-pr/debugger/bug-check-code-reference2.md) 與 [Kernel Live Dump 代碼表](https://github.com/MicrosoftDocs/windows-driver-docs/blob/staging/windows-driver-docs-pr/debugger/kernel-live-dump-code-reference.md) 只供補入尚未登記的代碼與符號。既有條目不會被上游覆寫。人工覆核某條規則時，可將其改成 `source = curated`、`needs_review = false`，補上核對過的原因、檢查位置和日期。

修改規則後只遞增一次資料版本，提交前驗證。自動同步成功時已自行遞增，不要再手動加一次。

```powershell
$previous = (git show HEAD:rules/known-errors.json | Out-String | ConvertFrom-Json).db_version
.\target\release\diag-cli.exe rules bump-version rules/known-errors.json
.\target\release\diag-cli.exe rules validate rules/known-errors.json --prev-version $previous
```

Linux 工作流程使用 `cargo build --locked -p rules-cli` 建置同一套維護命令。只有簽章步驟經環境變數取得私鑰。簽署清單前已重新驗證資料、檢查遠端分支和已提交的內容。主程式的 `v*` 標籤及 Releases 均由原本的發佈流程處理。
