//! Export a frozen sample. Formatting and saving never re-open a GPU.
use crate::export::{cell, value};
#[cfg(windows)]
use crate::{DiagController, DiagEvent, Export, TaskHandle};
use diag_model::{AiGpuMode, AiGpuReport, PcieLinkInfo, Severity};
#[cfg(windows)]
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

fn decimal(n: Option<f64>) -> String {
    n.map_or_else(|| "—".into(), |v| format!("{v:.2}"))
}

fn link(p: &PcieLinkInfo) -> String {
    format!(
        "Gen{} x{} / Gen{} x{}",
        value(p.current_gen),
        value(p.current_width),
        value(p.max_gen),
        value(p.max_width)
    )
}

pub fn markdown(r: &AiGpuReport) -> String {
    let c = &r.config;
    let guard = |enabled: bool, limit: f64, unit: &str| {
        if enabled {
            format!("{limit} {unit}")
        } else {
            "關閉".to_owned()
        }
    };
    let verdict = r
        .verdict
        .map_or_else(|| "未完成".into(), |v| format!("{v:?}"));
    let mut out = format!(
        "# Local AI 顯卡測試 · {verdict}\n\n{} · DX12 · {:?} · {:.2} s\n\n{}\n\n錯誤 {} · 警告 {} · WHEA 17 增量 {} · 合計峰值 {} W\n",
        r.started_at.to_rfc3339(),
        c.mode,
        r.elapsed_secs,
        cell(&r.status),
        r.error_count,
        r.warning_count,
        value(r.whea17_delta),
        decimal(r.peak_total_watts)
    );
    if c.mode != AiGpuMode::PcieMatrixOnly {
        let fp = c.fp16_ratio_pct.min(100);
        let target = if c.duration_secs == 0 {
            "持續".into()
        } else {
            format!("{} s", c.duration_secs)
        };
        out.push_str(&format!("\n目標 VRAM {}% · FP16 {fp}% · Int4 {}% · 目標 {target} · 計算 {:.2} s · SDC 即停 {}\n",c.vram_pct,100-fp,r.compute_secs,c.abort_on_sdc));
        if r.relay_ms.is_some() || r.max_sync_skew_ms.is_some() {
            out.push_str(&format!(
                "\n接力 {} ms · {} GB/s · 最大提交時差 {} ms\n",
                decimal(r.relay_ms),
                decimal(r.relay_gbps),
                decimal(r.max_sync_skew_ms)
            ));
        }
    }
    out.push_str(&format!(
        "\n核心 {} · VRAM / Hotspot {} · 單卡 {} · 合計 {} · {:?} · 持續 {} s · 遲滯 {} °C\n",
        guard(c.core_enabled, c.max_core_temp_c, "°C"),
        guard(c.vram_enabled, c.max_vram_or_hotspot_temp_c, "°C"),
        guard(c.per_gpu_enabled, c.max_per_gpu_watts, "W"),
        guard(c.total_enabled, c.max_total_gpu_watts, "W"),
        c.on_trip,
        c.trip_hold_secs,
        c.hysteresis_c
    ));
    out.push_str("\n## 顯卡\n\n| GPU | 型號 | LUID | PCI BDF | 容量 MiB | FP16 | 遙測 | 峰值 °C / W | 狀態 |\n|---|---|---|---|---|---|---|---|---|\n");
    for row in &r.gpus {
        let d = &row.device;
        out.push_str(&format!(
            "| #{} | {} | {} | {} | {} {} | {} | {:?} | {} / {} | {} |\n",
            d.gpu_index,
            cell(&d.name),
            cell(&d.luid),
            cell(&value(d.bdf.as_deref())),
            d.vram_mib,
            if d.discrete { "專用" } else { "共享" },
            if d.fp16 {
                cell(&d.precision)
            } else {
                "FP32 模擬".into()
            },
            row.reading.telemetry.provider,
            value(row.peak_temp_c),
            decimal(row.peak_watts),
            cell(&row.status)
        ));
    }
    if c.mode != AiGpuMode::PcieMatrixOnly {
        out.push_str("\n## 模擬推論\n\n| GPU | 配置 MiB | 輪次 | FP16 輪次 | TFLOPS | 模擬 tok/s | 校驗 | SDC |\n|---|---|---|---|---|---|---|---|\n");
        for g in &r.gpus {
            out.push_str(&format!(
                "| #{} | {} | {} | {} | {:.3} | {:.1} | {} | {} |\n",
                g.device.gpu_index,
                g.allocated_mib,
                g.rounds,
                g.fp16_rounds,
                g.tflops,
                g.tokens_per_sec,
                g.checks,
                g.sdc_error_count
            ));
        }
    }
    let rows = &r.matrix.rows;
    if !rows.is_empty() {
        out.push_str("\n## PCIe 頻寬矩陣 · GB/s\n\n對角線為 H2D / D2H，跨卡由來源經主機記憶體送往目標。\n\n| 來源 → 目標 |");
        for row in rows {
            out.push_str(&format!(" GPU #{} |", row.gpu_index));
        }
        out.push_str(" MiB | PCIe 實測 / 最大 | 狀態 |\n|");
        out.push_str(&"---|".repeat(rows.len() + 4));
        out.push('\n');
        for (i, row) in rows.iter().enumerate() {
            out.push_str(&format!("| GPU #{} |", row.gpu_index));
            for j in 0..rows.len() {
                out.push_str(&format!(" {} |", r.matrix.cell(i, j)));
            }
            let label = match row.severity {
                Severity::Info if row.h2d.is_some() && row.d2h.is_some() => "OK",
                Severity::Info => "—",
                Severity::Warn => "WARN",
                Severity::Fail => "ERR",
            };
            out.push_str(&format!(
                " {} | {} | {label} {} |\n",
                row.size_mib,
                link(&row.link),
                cell(&row.reasons.join(" · "))
            ));
        }
    }
    if !r.events.is_empty() {
        out.push_str("\n## 校驗與異常紀錄\n\n| UTC | 等級 | GPU | 輪次 | 核心 / VRAM / Hotspot °C | MHz | W | System Record ID | 內容 |\n|---|---|---|---|---|---|---|---|---|\n");
        for e in &r.events {
            let t = e.reading.as_ref().map(|s| &s.telemetry);
            out.push_str(&format!(
                "| {} | {:?} | {} | {} | {} / {} / {} | {} | {} | {} | {} |\n",
                e.timestamp.to_rfc3339(),
                e.severity,
                value(e.gpu_index),
                value(e.round),
                value(t.and_then(|s| s.core_temp_c)),
                value(t.and_then(|s| s.memory_junction_temp_c)),
                value(t.and_then(|s| s.hotspot_temp_c)),
                value(t.and_then(|s| s.graphics_clock_mhz)),
                decimal(t.and_then(|s| s.power_watts)),
                value(e.record_id),
                cell(&e.message)
            ));
        }
    }
    out.push_str("\n「—」表示未取得數據。軟件按感測器採樣判斷超限，功耗只反映驅動回報範圍。合計值需全部已選顯卡都有讀數。\n");
    out
}

#[cfg(windows)]
impl DiagController {
    pub fn export_ai_gpu(
        &self,
        report: Arc<AiGpuReport>,
        format: Export,
    ) -> io::Result<TaskHandle> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let paths = self.paths.clone();
        TaskHandle::start("diag-ai-gpu-export", move |_, _| {
            let ext = match format {
                Export::Json => "json",
                Export::Markdown => "md",
            };
            let stamp = report.started_at.format("%Y%m%dT%H%M%S%.9fZ");
            let relative = loop {
                let seq = NEXT.fetch_add(1, Ordering::Relaxed);
                let file = PathBuf::from("reports")
                    .join(format!("ai-gpu-{stamp}-{}-{seq}.{ext}", std::process::id()));
                if !paths.output_path(&file)?.try_exists()? {
                    break file;
                }
            };
            paths.save(&relative, |out| match format {
                Export::Markdown => out.write_all(markdown(&report).as_bytes()),
                Export::Json => {
                    serde_json::to_writer_pretty(&mut *out, report.as_ref())?;
                    writeln!(out)
                }
            })?;
            Ok(DiagEvent::Saved(paths.base().join(relative)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::{AiGpuEvent, AiPcieRow};

    #[test]
    fn markdown_escapes_provider_text_and_renders_staged_directions() {
        let mut r = AiGpuReport::default();
        r.events.push(AiGpuEvent {
            message: "<script>|\nX".into(),
            record_id: Some(421),
            ..Default::default()
        });
        for (i, peer) in [(3, 6.25), (9, 5.50)] {
            r.matrix.rows.push(AiPcieRow {
                gpu_index: i,
                h2d: Some(8.),
                d2h: Some(7.),
                peers: vec![Some(peer); 2],
                ..Default::default()
            });
        }
        let text = markdown(&r);
        assert!(text.contains("| GPU #3 | 8.00 / 7.00 | 6.25 |"));
        assert!(text.contains("| GPU #9 | 5.50 | 8.00 / 7.00 |"));
        assert!(text.contains(r"421 | &lt;script&gt;\| X"));
    }

    #[cfg(windows)]
    #[test]
    fn immutable_exports_are_distinct_and_stay_in_reports() {
        let dir = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let ctrl = DiagController::new(
            crate::AppConfig::default(),
            crate::PortablePaths::new(dir.path()),
        );
        let report = Arc::new(AiGpuReport::default());
        let mut paths = Vec::new();
        for fmt in [Export::Markdown, Export::Json, Export::Json] {
            let task = ctrl.export_ai_gpu(report.clone(), fmt).unwrap();
            let events = task.events.clone();
            task.join().unwrap();
            let DiagEvent::Saved(path) = events.recv().unwrap() else {
                panic!()
            };
            assert_eq!(path.parent(), Some(dir.path().join("reports").as_path()));
            assert!(!paths.contains(&path));
            let text = std::fs::read_to_string(&path).unwrap();
            match fmt {
                Export::Markdown => assert_eq!(text, markdown(&report)),
                Export::Json => {
                    assert_eq!(serde_json::from_str::<AiGpuReport>(&text).unwrap(), *report)
                }
            }
            paths.push(path);
        }
    }
}
