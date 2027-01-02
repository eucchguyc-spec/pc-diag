use super::{Error, output::cell, settings, wireless::Format};
use crossbeam_channel::RecvTimeoutError;
use diag_core::{DiagController, DiagEvent, PortablePaths};
use diag_model::{PingTargetKind, PingTargetStats, PingTestMode, PingTestReport};
use std::{
    io::{self, Write},
    path::Path,
    sync::Arc,
    time::Duration,
};

#[derive(clap::Args)]
pub(super) struct Args {
    /// Public IPv4 address or DNS name. Uses [ping_test] when omitted.
    #[arg(long)]
    target: Option<String>,
    /// Optional game server IPv4 address or DNS name.
    #[arg(long)]
    custom: Option<String>,
    /// Override the detected IPv4 gateway.
    #[arg(long)]
    gateway: Option<String>,
    #[arg(long,value_parser=interval)]
    interval_ms: Option<u32>,
    #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u64).range(1..=86400))]
    duration_secs: u64,
    #[arg(long)]
    spike_ms: Option<f64>,
    #[arg(long, value_enum, default_value = "table")]
    format: Format,
}
fn interval(text: &str) -> Result<u32, String> {
    text.parse()
        .ok()
        .filter(|n| matches!(n, 100 | 200 | 500 | 1000))
        .ok_or_else(|| "expected 100, 200, 500 or 1000".into())
}
fn number(v: Option<f64>) -> String {
    v.map_or_else(|| "—".to_string(), |v| format!("{v:.2}"))
}
fn row(out: &mut dyn Write, label: &str, s: &PingTargetStats) -> io::Result<()> {
    writeln!(
        out,
        "{label} | {}/{} | {:.1}% | {} | {} | {} | {} | {} | {} | {} | {}",
        s.received,
        s.sent,
        s.loss_pct,
        number(s.min_ms),
        number(s.avg_ms),
        number(s.p50_ms),
        number(s.p95_ms),
        number(s.p99_ms),
        number(s.max_ms),
        number(s.jitter_ms),
        s.spike_count
    )
}
fn table(out: &mut dyn Write, r: &PingTestReport) -> io::Result<()> {
    let safe = |s: &str| cell(s, false);
    writeln!(
        out,
        "{}  Gateway={}  Public={}  Game={}  {} ms  {:.1} s",
        safe(&r.route.medium.label()),
        r.route.gateway,
        r.route.public_ip,
        r.route.custom_ip.as_deref().unwrap_or("—"),
        r.config.interval_ms,
        r.elapsed_secs
    )?;
    writeln!(
        out,
        "Targets (ms) | RX/TX | Loss | Min | Avg | P50 | P95 | P99 | Max | Jitter | Spikes"
    )?;
    row(out, "Gateway", &r.gateway)?;
    row(out, "Public", &r.public)?;
    if let Some(s) = &r.custom {
        row(out, "Game", s)?;
    }
    if r.gateway.sent < r.samples_total {
        writeln!(
            out,
            "Window={} / {} samples",
            r.gateway.sent, r.samples_total
        )?;
    }
    for s in &r.spikes {
        let both = if s.target_kind == PingTargetKind::Both {
            format!(" public={}", number(s.public_rtt_ms))
        } else {
            String::new()
        };
        let err = s.mib_delta.map_or_else(String::new, |m| {
            format!(" MIB In+{} Out+{}", m.in_errors, m.out_errors)
        });
        writeln!(
            out,
            "{} {:?} RTT={}{} base={} delta={} {}{} scan={} CPU total/max={} / {}% {}",
            s.timestamp_local,
            s.target_kind,
            s.rtt_ms
                .map_or_else(|| "loss".into(), |v| format!("{v:.1}")),
            both,
            number(s.baseline_ms),
            number(s.delta_ms),
            safe(&s.medium_snapshot.label()),
            err,
            s.wifi_scan_detected,
            number(s.cpu_total_pct),
            number(s.cpu_max_core_pct),
            safe(&s.correlated_events.join(" · "))
        )?;
    }
    writeln!(
        out,
        "{:?} · {}",
        r.verdict.category,
        safe(&r.verdict.headline)
    )?;
    for v in r.verdict.evidence.iter().chain(&r.verdict.next_checks) {
        writeln!(out, "  {}", safe(v))?;
    }
    for v in &r.warnings {
        writeln!(out, "Warning  {}", safe(v))?;
    }
    Ok(())
}

pub(super) fn run(args: Args, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let config = settings(base)?;
    let mut cfg = config.ping_test.clone();
    if let Some(v) = args.target {
        cfg.public_target = v;
    }
    if let Some(v) = args.gateway {
        cfg.gateway_override = Some(v);
    }
    if let Some(v) = args.custom {
        cfg.custom_game_target = Some(v);
    }
    if let Some(v) = args.interval_ms {
        cfg.interval_ms = v;
    }
    if let Some(v) = args.spike_ms {
        cfg.spike_delta_ms = v;
    }
    let mode = if args.duration_secs == 180 {
        PingTestMode::Standard3Min
    } else {
        PingTestMode::Quick1Min
    };
    let stop = diag_storage::ConsoleStop::install()?;
    let ctrl = DiagController::new(config, PortablePaths::new(base));
    let task = ctrl
        .start_ping(cfg, mode, Some(args.duration_secs), Arc::default())
        .map_err(|e| Error::Ping(e.to_string()))?;
    let report = loop {
        if stop.requested() {
            task.cancel();
        }
        match task.events.recv_timeout(Duration::from_millis(50)) {
            Ok(DiagEvent::PingReport(r)) => break r,
            Ok(DiagEvent::Failed(reason)) => return Err(Error::Ping(cell(&reason, false))),
            Ok(DiagEvent::Done) => return Err(Error::Ping("Cancelled".into())),
            Err(RecvTimeoutError::Disconnected) => return Err(Error::Ping("WorkerStopped".into())),
            _ => {}
        }
    };
    task.join()?;
    match args.format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *out, report.as_ref())?;
            writeln!(out)?;
        }
        Format::Table => table(out, &report)?,
    }
    if report.cancelled {
        return Err(Error::Ping("Cancelled".into()));
    }
    if let Some(reason) = &report.error {
        return Err(Error::Ping(cell(reason, false)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::Cli;
    use clap::Parser;
    #[test]
    fn network_alias_and_native_options() {
        assert!(
            Cli::try_parse_from(["diag-cli", "network", "inspect", "--format", "json"]).is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "diag-cli",
                "network",
                "ping",
                "--duration-secs",
                "10",
                "--interval-ms",
                "200",
                "--target",
                "1.1.1.1",
                "--custom",
                "game.example.net",
                "--spike-ms",
                "40",
                "--gateway",
                "192.168.1.1"
            ])
            .is_ok()
        );
        for (k, v) in [("--interval-ms", "20"), ("--duration-secs", "0")] {
            assert!(Cli::try_parse_from(["diag-cli", "network", "ping", k, v]).is_err());
        }
    }
}
