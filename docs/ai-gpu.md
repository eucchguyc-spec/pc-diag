# Local AI 顯卡測試

本機合成負載用來比對顯存、算術、傳輸及散熱表現。測試不會讀取提示詞、下載模型、調校時脈、改變功耗限制或寫入驅動設定。進入頁面只會列舉裝置，按下開始後才有負載。

## 快速驗證

先儲存其他工作。用 `list` 確認編號，再從一張卡、小容量、短時間開始。下列例子假設獨顯是 GPU #0。

```powershell
.\diag-cli.exe ai-gpu list
.\diag-cli.exe ai-gpu pcie-matrix --gpus 0 --size-mb 256
.\diag-cli.exe ai-gpu run --mode single --gpus 0 --vram-pct 5 --fp16-pct 20 --duration-secs 5 --format json
```

三個指令均接受 `--format table|json`。測試期間可按 Ctrl+C 安全停止。CLI 會在輸出報告後，對測試失敗、熔斷中止或手動取消回傳非零狀態。只有桌面模式顯示完成提醒。

多卡機先測矩陣，檢查每張卡有沒有有效溫度及功耗讀數。矩陣預設選全部獨顯，單卡測試預設選第一張獨顯。核顯須明確勾選或指定編號。接力及同步至少需要兩張不同的實體顯卡。CLI 按 `--gpus` 指定順序接力，桌面版按清單次序。

```powershell
.\diag-cli.exe ai-gpu pcie-matrix --gpus 0,1
.\diag-cli.exe ai-gpu run --mode pipeline --gpus 0,1 --vram-pct 25 --fp16-pct 50 --duration-secs 15
.\diag-cli.exe ai-gpu run --mode sync-burst --gpus 0,1 --vram-pct 25 --fp16-pct 100 --duration-secs 10 --max-total-watts 300
```

## 保護與完成提示

- 軟件按驅動回報作判斷。取樣間隔、驅動平均值及已提交的 GPU 工作會造成延遲。同步爆發的電流尖峰可能早於下次取樣。請按機器實際供電和散熱能力選擇負載。合計只包括已選 GPU，部分 AMD 讀數僅涵蓋晶片功耗。
- 核心預設 88°C，VRAM 和 Hotspot 各自使用 102°C，單卡及總瓦數預設關閉。缺值顯示「—」，只有每張卡都有讀數時才計算總瓦數。某個感測器缺值時，該項不會提供保護。
- 一般超限須連續 2 秒。回落或缺值重新計時。達溫度線加 5°C 或功耗線的 115% 時，第一個收到的超限樣本就觸發動作。功耗一律中止。選「冷卻暫停」時，超溫卡待所有已觸發的溫度回落至少 8°C 才恢復。60 秒仍未恢復則整組停止。接力及同步模式的相依卡會等待。
- 在「效能與壓力測試 → Local AI 顯卡測試」選單卡，設 5% 和 10 秒，保留「安全中止」。在有功耗讀數的顯卡上，把「單卡瓦數」調到低於先前實測值，例如 50 W。按開始後切到其他視窗。超過 50 W 並保持兩秒，或讀數達 57.5 W 時，應見工作列閃爍。切回可見 ABORTED，異常紀錄列出 GPU、讀數、門檻和原因。要單獨觀察 2 秒規則，可設核心 60°C，只有持續高於 60°C 且低於 65°C 才走這條路。讀數未超限時不應中止，毋須刻意升溫。
- 測試後還原設定。手動按「停止」不彈窗。彈窗與工作列提醒可在完成提醒設定中獨立調整。測試頁會記住參數，顯卡身份每次重新枚舉。設定位置為程式旁的 `config.toml` 內 `[ai_gpu_test]`，唯讀目錄只在本次有效。JSON 與 Markdown 報告按需存入 `reports/`。

## 數據解讀

| 項目 | 實際量測或計算 |
| --- | --- |
| GPU 身份 | DXGI LUID 重新開啟 D3D12 裝置並核對。廠商遙測只按可驗證 LUID 或唯一 PCI 匯流排、裝置及功能號配對。 |
| 記憶體 | 每次配置最多 64 MiB，按 DXGI 預算及可用讀數縮減，預留至少 512 MiB 顯示預算。核顯共用系統記憶體。以報告的實配 MiB 為準。 |
| 混合比例 | 以完整 Prefill + Decode 循環為單位，每 100 輪的 FP16 輪數等於設定百分比。每輪所需時間、訪存量和耗電可不同。 |
| 精度 | 原生 FP16 路徑使用 SM 6.2。min16float 代表最低精度，實際硬體可採較高精度。無支援時用 FP32 模擬。 |
| 效能 | 等效 TFLOPS 以矩陣及向量乘加次數估算。模擬 tok/s 按 64 個 Prefill 加 1 個 Decode 單位計數，無法推算特定模型的輸出速度。 |
| 校驗 | 掃描各段輸出的非有限值。第一輪及之後每 8 輪執行可精確表示的 16×16 黃金矩陣，核對 checksum 及每個元素。通過僅代表本次抽驗未見錯位。 |
| PCIe | 先暖身，再取三次中位數。單位為十進制 GB/s。對角為寫入 / 讀回。跨卡為來源卡經雙緩衝主機暫存到目標卡，包含主機複製成本。核顯複製速度不當作 PCIe 插槽性能。 |
| WARN / ERR | Gen3–5 參考值使用 GT/s × 128/130 × 通道數 ÷ 8 × 0.90。低於 55% 提示 WARN。通道數不足、負載期間明顯降速或新增 WHEA 17 提示 ERR。匯流排爭用、共享通道或插槽設計亦可影響結果，單憑測值無法判定延長線故障。 |
| 接力 / 同步 | 接力數值包含讀回、主機交接和下一卡上傳。雙向同步交換相鄰卡的張量。最大啟動時差是各執行緒通過屏障、準備提交首段運算的時間差。Windows 排程與 GPU 佇列可能令實際開始時刻相差超過 1 ms。 |
| WHEA / TDR | 查詢本次時間範圍的 System 記錄。只有唯一裝置匹配才標出 GPU。驅動掉線時先釋放工作資源，再收集前後各 30 秒事件。未能讀取事件日誌時顯示未知及原因。 |

## 從原始碼建置

Windows x64 建置需要含 `dxc.exe` 及 `fxc.exe` 的 Windows 10/11 SDK。Cargo 建置腳本把專案的 HLSL 編譯至暫存輸出目錄，再嵌入執行檔。用戶端只需硬體支援 DX12 和正常的顯示驅動程式。

## 實作參考

DX12 讀回資料前以 fence 等待 GPU 完成寫入。[Microsoft Learn 讀回緩衝區](https://learn.microsoft.com/en-us/windows/win32/direct3d12/readback-data-using-heaps)

顯存配置使用每個程序可用的預算及當前用量，並在可取得全卡讀數時再收緊上限。[Microsoft Learn 顯存預算欄位](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/ns-dxgi1_4-dxgi_query_video_memory_info)

最低精度著色器可能以較高精度運算。[Microsoft Learn HLSL 最低精度](https://learn.microsoft.com/en-us/windows/win32/direct3dhlsl/using-hlsl-minimum-precision)
