//! Short passive observation. Do not open any target, start any service, or
//! infer main-menu success, crashes or enforcement decisions from processes.
use super::{View, readiness_json, write_readiness};
use crate::{Error, output::cell};
use diag_model::{ValorantLaunchObservation, ValorantReadinessReport, ValorantRuntimeEvidence};
use serde::Serialize;
use std::io::Write;

#[derive(Serialize)]
struct Change {
    elapsed_ms: u64,
    observation: ValorantLaunchObservation,
    sample: ValorantRuntimeEvidence,
}

#[derive(Default, Serialize)]
struct Trace {
    samples: u32,
    elapsed_ms: u64,
    game_seen: bool,
    game_absent_after_seen: bool,
    game_and_vanguard_seen: bool,
    game_vanguard_and_pawnio_driver_seen: bool,
    incomplete_samples: u32,
    changes: Vec<Change>,
}

fn same_state(a: &ValorantRuntimeEvidence, b: &ValorantRuntimeEvidence) -> bool {
    a.vanguard == b.vanguard
        && a.pawnio_service == b.pawnio_service
        && a.managed_pawnio_service == b.managed_pawnio_service
        && a.riot_client_running == b.riot_client_running
        && a.valorant_game_running == b.valorant_game_running
        && a.valorant_launcher_running == b.valorant_launcher_running
        && a.process_query_error == b.process_query_error
}

impl Trace {
    fn record(&mut self, sample: ValorantRuntimeEvidence, elapsed_ms: u64) -> Option<&Change> {
        self.samples += 1;
        self.elapsed_ms = elapsed_ms;
        self.game_absent_after_seen |=
            self.game_seen && sample.valorant_game_running == Some(false);
        self.game_seen |= sample.valorant_game_running == Some(true);
        let observation = sample.launch_observation();
        let together = observation == ValorantLaunchObservation::GameAndVanguardObserved;
        self.game_and_vanguard_seen |= together;
        self.game_vanguard_and_pawnio_driver_seen |= together
            && (sample.pawnio_service == "Running" || sample.managed_pawnio_service == "Running");
        if sample.process_query_error.is_some()
            || sample.valorant_game_running.is_none()
            || sample.riot_client_running.is_none()
            || sample.valorant_launcher_running.is_none()
            || sample.vanguard.condition() == diag_model::VanguardCondition::Unknown
            || [&sample.pawnio_service, &sample.managed_pawnio_service]
                .iter()
                .any(|s| s.starts_with("Unavailable") || s.starts_with("Unknown") || s.is_empty())
        {
            self.incomplete_samples += 1;
        }
        if self
            .changes
            .last()
            .is_some_and(|last| same_state(&last.sample, &sample))
        {
            return None;
        }
        self.changes.push(Change {
            sample,
            observation,
            elapsed_ms,
        });
        self.changes.last()
    }
}

#[cfg(windows)]
pub(super) fn observe(
    report: &ValorantReadinessReport,
    seconds: u32,
    format: View,
    out: &mut dyn Write,
) -> Result<(), Error> {
    use std::time::{Duration, Instant};
    let table = format == View::Table;
    if table {
        write_readiness(report, format, out)?;
        writeln!(
            out,
            "\nObserving for {seconds}s · one sample per second · changes only · no automatic launch"
        )?;
        out.flush()?;
    }
    let mut trace = Trace::default();
    let start = Instant::now();
    let budget = Duration::from_secs(seconds.into());
    loop {
        let sample = diag_platform::collect_valorant_runtime();
        let elapsed = start.elapsed();
        if let Some(row) = trace.record(sample, elapsed.as_millis() as u64)
            && table
        {
            let flag = |p: Option<bool>| match p {
                Some(true) => "yes",
                Some(false) => "no",
                None => "?",
            };
            let s = &row.sample;
            writeln!(
                out,
                "+{:.2}s  Client={}  Launcher={}  Game={}  vgk={}  vgc={}  PawnIO={}  pc_diag_pawnio={}",
                row.elapsed_ms as f64 / 1000.,
                flag(s.riot_client_running),
                flag(s.valorant_launcher_running),
                flag(s.valorant_game_running),
                cell(&s.vanguard.vgk_status, false),
                cell(&s.vanguard.vgc_status, false),
                cell(&s.pawnio_service, false),
                cell(&s.managed_pawnio_service, false)
            )?;
            writeln!(out, "        {}", row.observation.summary(true))?;
            out.flush()?;
        }
        if elapsed >= budget {
            break;
        }
        let next = Duration::from_secs(elapsed.as_secs() + 1).min(budget);
        std::thread::sleep(next.saturating_sub(start.elapsed()));
    }
    if table {
        writeln!(
            out,
            "Samples={}  Incomplete={}  GameSeen={}  Game+Vanguard={}  Game+Vanguard+PawnIODriver={}",
            trace.samples,
            trace.incomplete_samples,
            trace.game_seen,
            trace.game_and_vanguard_seen,
            trace.game_vanguard_and_pawnio_driver_seen
        )?;
        if trace.game_absent_after_seen {
            writeln!(
                out,
                "Game process disappeared during observation. Exit reason unknown."
            )?;
        }
        writeln!(
            out,
            "A running driver does not establish active sensor use. Verify the main menu and any actual error separately."
        )?;
    } else {
        let mut doc = readiness_json(report)?;
        doc["watch"] = serde_json::to_value(trace)?;
        serde_json::to_writer_pretty(&mut *out, &doc)?;
        writeln!(out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cli;
    use clap::Parser;
    #[test]
    fn watch_is_optional_and_bounded() {
        for n in ["1", "60", "600"] {
            assert!(
                Cli::try_parse_from(["diag-cli", "valorant", "--watch", n, "--format", "json"])
                    .is_ok()
            );
        }
        for n in ["0", "601", "-1"] {
            assert!(Cli::try_parse_from(["diag-cli", "valorant", "--watch", n]).is_err());
        }
    }
    #[test]
    fn changes_require_same_sample_and_do_not_treat_unknown_as_exit() {
        let mut trace = Trace::default();
        let mut s = ValorantRuntimeEvidence {
            pawnio_service: "Running".into(),
            managed_pawnio_service: "Not Installed".into(),
            valorant_game_running: Some(false),
            riot_client_running: Some(true),
            valorant_launcher_running: Some(false),
            ..Default::default()
        };
        s.vanguard.vgc_start_type = "Automatic".into();
        s.vanguard.vgk_start_type = "System".into();
        s.vanguard.vgc_status = "Running".into();
        s.vanguard.vgk_status = "Running".into();
        assert!(trace.record(s.clone(), 0).is_some());
        s.observed_at_utc += chrono::Duration::seconds(1);
        assert!(trace.record(s.clone(), 1000).is_none());
        s.pawnio_service = "Stopped".into();
        s.valorant_game_running = Some(true);
        trace.record(s.clone(), 2000);
        assert!(trace.game_and_vanguard_seen && !trace.game_vanguard_and_pawnio_driver_seen);
        s.valorant_game_running = None;
        s.process_query_error = Some("Unavailable".into());
        trace.record(s.clone(), 3000);
        assert_eq!(trace.incomplete_samples, 1);
        assert!(!trace.game_absent_after_seen);
        s.process_query_error = None;
        s.valorant_game_running = Some(true);
        s.pawnio_service = "Running".into();
        trace.record(s.clone(), 4000);
        assert!(trace.game_vanguard_and_pawnio_driver_seen);
        s.valorant_game_running = Some(false);
        trace.record(s, 5000);
        assert!(trace.game_absent_after_seen);
        assert_eq!((trace.samples, trace.changes.len()), (6, 5));
    }
}
