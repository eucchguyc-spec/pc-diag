use super::*;
use crate::export::cell;
use diag_model::{PingTargetKind, PingTargetStats};
use std::{io::Write, path::PathBuf, sync::atomic::AtomicU64};
fn ms(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{v:.2}"))
}
fn row(out: &mut dyn Write, label: &str, s: &PingTargetStats) -> io::Result<()> {
    writeln!(
        out,
        "| {label} | {} / {} | {:.2}% | {} | {} | {} | {} | {} | {} | {} | {} |",
        s.received,
        s.sent,
        s.loss_pct,
        ms(s.min_ms),
        ms(s.avg_ms),
        ms(s.p50_ms),
        ms(s.p95_ms),
        ms(s.p99_ms),
        ms(s.max_ms),
        ms(s.jitter_ms),
        s.spike_count
    )
}
fn markdown(out: &mut dyn Write, r: &PingTestReport) -> io::Result<()> {
    writeln!(
        out,
        "# 跳 Ping 測試\n\n{} · {:.1} s · 每 {} ms · 門檻 +{} ms\n\n保留 {} / {} 輪 · 異常 {} 次\n\n## {}\n",
        cell(&r.route.medium.label()),
        r.elapsed_secs,
        r.config.interval_ms,
        r.config.spike_delta_ms,
        r.samples.len(),
        r.samples_total,
        r.spike_events,
        cell(&r.verdict.headline)
    )?;
    for note in r
        .verdict
        .evidence
        .iter()
        .chain(&r.verdict.next_checks)
        .chain(&r.warnings)
    {
        writeln!(out, "- {}", cell(note))?;
    }
    writeln!(
        out,
        "\n| 目標 (ms) | 收 / 發 | 丟包 | Min | Avg | P50 | P95 | P99 | Max | Jitter | Spike |\n|---|---|---|---|---|---|---|---|---|---|---|"
    )?;
    row(
        out,
        &format!("Gateway {}", cell(&r.route.gateway)),
        &r.gateway,
    )?;
    row(
        out,
        &format!("Public {}", cell(&r.route.public_ip)),
        &r.public,
    )?;
    if let (Some(ip), Some(s)) = (&r.route.custom_ip, &r.custom) {
        row(out, &format!("Game {}", cell(ip)), s)?;
    }
    if r.spikes.is_empty() {
        return Ok(());
    }
    writeln!(
        out,
        "\n## 異常紀錄\n\nBoth 依序顯示 Gateway、公網。\n\n| 本機時間 | 目標 | RTT ms | 基準 ms | 介面 | RX/TX 錯誤增量 | 掃描 / 漫遊 | CPU / 單核 % | 同期事件 |\n|---|---|---|---|---|---|---|---|---|"
    )?;
    let rtt = |v: Option<f64>| {
        if v.is_none() {
            "丟包".to_owned()
        } else {
            ms(v)
        }
    };
    for s in &r.spikes {
        let mut delay = rtt(s.rtt_ms);
        let mut base = ms(s.baseline_ms);
        if s.target_kind == PingTargetKind::Both {
            delay += &format!(" / {}", rtt(s.public_rtt_ms));
            base += &format!(" / {}", ms(s.public_baseline_ms));
        }
        let errors = s.mib_delta.map_or_else(
            || "—".into(),
            |m| format!("{} / {}", m.in_errors, m.out_errors),
        );
        writeln!(
            out,
            "| {} | {:?} | {} | {} | {} | {} | {} | {} / {} | {} |",
            cell(&s.timestamp_local),
            s.target_kind,
            delay,
            base,
            cell(&s.medium_snapshot.label()),
            errors,
            s.wifi_scan_detected,
            ms(s.cpu_total_pct),
            ms(s.cpu_max_core_pct),
            cell(&s.correlated_events.join(" · "))
        )?;
    }
    Ok(())
}

impl DiagController {
    pub fn export_ping(&self, report: Arc<PingTestReport>) -> io::Result<TaskHandle> {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let paths = self.paths.clone();
        TaskHandle::start("diag-ping-export", move |_, _| {
            let md = loop {
                let path = PathBuf::from("reports").join(format!(
                    "ping-{}-{}-{}.md",
                    now_ms(),
                    std::process::id(),
                    SEQ.fetch_add(1, Ordering::Relaxed)
                ));
                let full = paths.output_path(&path)?;
                if !full.try_exists()? && !full.with_extension("json").try_exists()? {
                    break path;
                }
            };
            paths.save(&md.with_extension("json"), |out| {
                serde_json::to_writer_pretty(&mut *out, report.as_ref())?;
                writeln!(out)
            })?;
            paths.save(&md, |out| markdown(out, &report))?;
            Ok(DiagEvent::Saved(paths.base().join(md)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppConfig, PortablePaths};
    use std::fs;

    #[test]
    fn portable_config_and_reports_keep_unrelated_sections() {
        let here = std::env::current_exe().unwrap();
        let dir = tempfile::tempdir_in(here.parent().unwrap()).unwrap();
        let paths = PortablePaths::new(dir.path());
        fs::write(paths.config(),"[ui]\nlocal_time=false # keep\n[kernel_sensors]\nauto_enable=false\n[update]\nenabled=false\n").unwrap();
        let app = AppConfig::load(&paths, false).unwrap();
        assert_eq!(app.ping_test, PingTestConfig::default());
        let controller = DiagController::new(app, paths.clone());
        let mut cfg = PingTestConfig {
            public_target: "example.net".into(),
            custom_game_target: Some("192.0.2.5".into()),
            gateway_override: Some("192.0.2.1".into()),
            ..Default::default()
        };
        for _ in 0..2 {
            controller.save_ping(&cfg).unwrap().join().unwrap();
            let read = AppConfig::load(&paths, false).unwrap();
            assert_eq!(read.ping_test, cfg);
            assert!(!read.update.enabled && !read.kernel_sensors.auto_enable);
            assert!(
                fs::read_to_string(paths.config())
                    .unwrap()
                    .contains("# keep")
            );
            cfg.custom_game_target = None;
            cfg.gateway_override = None;
        }
        let mut r = PingTestReport {
            config: cfg,
            error: Some("Stopped".into()),
            ..Default::default()
        };
        r.warnings.push("X | <x>".into());
        r.spikes.push(diag_model::SpikeEventRecord {
            timestamp_local: "2027-01-02".into(),
            correlated_events: vec!["<script>".into()],
            ..Default::default()
        });
        let report = Arc::new(r);
        let handle = controller.export_ping(report.clone()).unwrap();
        let rx = handle.events.clone();
        handle.join().unwrap();
        let DiagEvent::Saved(path) = rx.recv().unwrap() else {
            panic!("missing output")
        };
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("&lt;script&gt;"));
        assert!(contents.contains("X \\| &lt;x&gt;"));
        assert_eq!(
            serde_json::from_slice::<PingTestReport>(
                &fs::read(path.with_extension("json")).unwrap()
            )
            .unwrap(),
            *report
        );
    }
}
