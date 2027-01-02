# 網絡與藍牙 · LAN 體檢與遊戲跳 Ping

## 快速使用

1. 開啟「網絡與藍牙 → 網絡與藍牙體檢」，先記下有線網卡的連線狀態、協商速率、收發錯誤及電源設定。檢查同一裝置的近期事件。
2. 切到「跳 Ping 測試」，核對 Gateway、介面及分流提示。預覽只讀本機路由。按「開始測試」後才解析域名及送出 ICMP。遊戲伺服器可留空。
3. 一分鐘快測適合確認連線。三分鐘驗收適合尋找每分鐘一次的重複異常。要判讀兩分鐘週期，建議背景側錄至少六分鐘。選擇「背景長駐側錄」後可切到其他分頁，回來按「完成並結算報告」。按「停止」只會取消，不會發出完成提醒。
4. 在圖上懸停可查看時間及數值。紅點表示未取得回覆，虛線是各目標獨立的動態門檻。Gateway 與公網同一輪異常會合併列出，第三個目標獨立記錄。
5. 匯出會在程式旁的 `reports/` 產生同名 Markdown 和 JSON。網絡體檢、哨兵或 Ping 報告可含裝置識別碼、網絡名稱、IP、域名和時間。分享前請先檢閱。

普通 Windows 帳戶可使用 CLI。原有桌面發行版沿用管理員啟動設定，另可用 `cargo build --release -p diag-ui --features standard-user` 建置不主動要求提權的桌面版。系統日誌、Wi-Fi 訊號或部分裝置屬性受權限限制時，介面會保留未知值或提示。這些功能不會修改網卡、VPN、路由、登錄檔或啟用停用中的診斷頻道。

```powershell
.\diag-cli.exe network inspect --days 14
.\diag-cli.exe wireless inspect --format json
.\diag-cli.exe network ping --duration-secs 10 --interval-ms 200
.\diag-cli.exe network ping --target 8.8.8.8 --interval-ms 500 --duration-secs 60 --spike-ms 40
.\diag-cli.exe network ping --duration-secs 180 --format json
.\diag-cli.exe rules validate rules/known-errors.json
```

若已有可供測試的伺服器，在指令加上 `--custom <IP或域名>`。預設閘道識別不適用時可用 `--gateway <IPv4>` 指定比較目標。設定只接受單一 IPv4 單播目標或域名。未指定參數時沿用 `config.toml` 的 `[ping_test]`，CLI 指令參數不會改寫設定檔。Ctrl+C 可取消。

## 判讀結果

| 觀察 | 優先核對 |
| --- | --- |
| 兩端同時異常，CPU 總使用率達 95% 或最高單核達 98% | 比較低負載及遊戲負載。單核繁忙可與網絡問題並存。 |
| LAN 兩端同時異常 | 查看 MIB 錯誤增量、協商速率、Intel 或 Realtek 事件、EEE、線材及路由器埠。 |
| Wi-Fi Gateway 異常 | 對照 RSSI、漫遊、背景掃描。連續三次異常的兩段間隔均為 55–65 秒或均為 115–125 秒，會標記疑似週期掃描。時間規律本身不能確認觸發來源。 |
| Gateway P99 低於 5 ms，零丟包及零 Spike，公網異常 | 優先比對外網路由、VPN、不同公網目標及時段。分流時，實體網卡數據對應 Gateway，公網沿用 Windows 選擇的路徑。 |
| 公網規律逾時 | 分別用 200 ms、500 ms 和另一目標比較，留意 ICMP 限速。遊戲實際 UDP/TCP 流量要用遊戲內數據另行核實。 |
| 只有自訂遊戲目標無回應 | 先確認伺服器有否回應 ICMP。兩端全無回覆或介面身份無法確認時，保留判斷。 |

每個目標使用最近 30 個有效 RTT 的中位數，當前回覆不參與本輪基準。延遲須同時達到 20 ms 及「基準 + 設定差值」才計入 Spike。無回覆一律另記異常。原生 RTT 是整毫秒，0 ms 可代表不足一毫秒。統計按有效 RTT 計算，P50 採中位數，P95 和 P99 採向上取整名次。Jitter 是相鄰有效回覆的 RTT 絕對差值平均。

預設保留 18,000 輪，相隔 200 ms 約一小時。滿載後統計、事件及匯出使用最新保留範圍，另列本次累積輪數。圖表顯示最近一分鐘。即時畫面最多列出最近 256 條異常，結算時保留整個視窗內的異常。每輪逾時為間隔的四倍，最少 800 ms，最多 1,500 ms。測試完結時會等待未完成的探測。若最後數秒有異常，另等至最後一次異常後約五秒，以補齊同期事件。

## LAN 與失聯哨兵

- 以 NetCfgInstanceId 對應介面 GUID 和 LUID，分開實體網卡、隱藏裝置和虛擬介面。晶片支援上限是提示，實際速率亦受另一端和線材影響。支援千兆而連線只有 100 Mbps 或以下會警告。原本 2.5 Gbps 在監聽期間跌到 1 Gbps 也會記錄。
- EEE、Green Ethernet、GigaLite 和 PowerSavingMode 分項讀取。任一開關啟用會提示覆測。讀不到 PnPCapabilities 會標示未知。MIB 是累積計數，診斷時重點看異常期間的增量。計數器歸零不會當成大量新錯誤。
- 失聯哨兵結合 PnP / WLAN 通知、約 350 ms 的有線鏈路讀取和定期重新枚舉。極短斷線或系統呼叫延遲可能漏記。瞬斷、掉速、裝置消失或問題碼會鎖定快照，包含可用溫度與前後 30 秒事件。恢復時更新原有快照，不重複彈出。提前停止會標明後半段未完整收集。
- 如需實機驗證瞬斷，請在本機測試環境、確認沒有遠端操作或重要傳輸後才使用可中斷的測試線路。啟動監聽，讓測試線路斷開約兩秒再接回，等候 30 秒核對同一事件的恢復秒數和快照。一般 Ping 測試無需拔線。

## 實作參考

每筆未完成 ICMP 探測分別持有事件、請求和回覆緩衝，Windows 通知完成後才解析及回收。[Microsoft Learn 的 IcmpSendEcho2 文件](https://learn.microsoft.com/en-us/windows/win32/api/icmpapi/nf-icmpapi-icmpsendecho2)

網卡狀態和計數以現有介面身分讀取。[Microsoft Learn 的 GetIfEntry2 文件](https://learn.microsoft.com/en-us/windows/win32/api/netioapi/nf-netioapi-getifentry2)
