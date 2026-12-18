//! Online rules commands operate on the executable's portable cache only.
//! Maintenance commands use the caller's explicit source and output paths.
use super::{Error, settings};
use clap::{Subcommand, ValueEnum};
use diag_model::{KnownErrorsIndex, UpdateConfig, builtin_known_errors_index};
use diag_updater::rules_updater::{self, RulesUpdateOutcome};
use std::{io::Write, path::Path, sync::atomic::AtomicBool};

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Format {
    Table,
    Json,
}

#[derive(Subcommand)]
pub(super) enum Action {
    /// Verify the signed rules manifest without installing the payload.
    Check {
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
    /// Fetch, verify and install the latest compatible rules.
    Update {
        #[arg(long, value_enum, default_value = "table")]
        format: Format,
    },
    #[command(flatten)]
    Maintain(rules_cli::Command),
}

/// No background scheduler or writes for one-shot diagnostics.
pub(super) fn index(base: &Path) -> KnownErrorsIndex {
    let cfg = settings(base).unwrap_or_default();
    let controller = diag_core::DiagController::new(cfg, diag_core::PortablePaths::new(base));
    controller.known_errors_snapshot()
}

#[derive(serde::Serialize)]
struct Status {
    outcome: &'static str,
    db_version: u64,
    entry_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    available_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    persisted_to_disk: Option<bool>,
}

fn fetch(cfg: &UpdateConfig, base: &Path, apply: bool, status: &mut Status) -> Result<(), Error> {
    if !cfg.rules_enabled {
        return Err(Error::Rules("RulesDisabled".into()));
    }
    let current = status.db_version;
    let etag = if let Some((db, etag)) = rules_updater::load_cached_rules_db(cfg, base, current) {
        status.db_version = db.db_version;
        status.entry_count = db.entries.len();
        etag
    } else {
        None
    };
    let current = status.db_version;
    let failed = |e: diag_updater::Error| Error::Rules(e.to_string());
    if !apply {
        let manifest = rules_updater::check_rules_manifest(cfg, current).map_err(failed)?;
        if manifest.db_version > current {
            status.available_version = Some(manifest.db_version);
            status.outcome = "UpdateAvailable";
        }
        return Ok(());
    }
    match rules_updater::check_and_fetch_rules_db(
        cfg,
        base,
        current,
        etag.as_deref(),
        &AtomicBool::new(false),
    )
    .map_err(failed)?
    {
        RulesUpdateOutcome::UpToDate => {}
        RulesUpdateOutcome::NotModified => status.outcome = "NotModified",
        RulesUpdateOutcome::SkippedIncompatible { reason } => return Err(Error::Rules(reason)),
        RulesUpdateOutcome::Updated {
            db,
            persisted_to_disk,
            ..
        } => {
            status.db_version = db.db_version;
            status.entry_count = db.entries.len();
            status.persisted_to_disk = Some(persisted_to_disk);
            status.outcome = if persisted_to_disk {
                "Updated"
            } else {
                "MemoryOnly"
            };
        }
    }
    Ok(())
}

pub(super) fn run(action: Action, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    let (format, apply) = match action {
        Action::Check { format } => (format, false),
        Action::Update { format } => (format, true),
        Action::Maintain(command) => {
            return command.run(out).map_err(|e| Error::Rules(e.to_string()));
        }
    };
    let builtin = builtin_known_errors_index();
    let mut status = Status {
        outcome: "UpToDate",
        db_version: builtin.db_version(),
        entry_count: builtin.len(),
        available_version: None,
        persisted_to_disk: None,
    };
    let result = settings(base).and_then(|cfg| fetch(&cfg.update, base, apply, &mut status));
    if result.is_err() {
        status.outcome = "Failed";
    }
    match format {
        Format::Json => {
            let mut record = serde_json::to_value(&status)?;
            if let Err(e) = &result {
                record["error"] = serde_json::Value::String(e.to_string());
            }
            serde_json::to_writer_pretty(&mut *out, &record)?;
            writeln!(out)?;
        }
        Format::Table => {
            write!(
                out,
                "{}  v{}  entries={}",
                status.outcome, status.db_version, status.entry_count
            )?;
            if let Some(version) = status.available_version {
                write!(out, "  -> v{version}")?;
            }
            if status.persisted_to_disk == Some(false) {
                write!(out, "  cache unavailable, current process only")?;
            }
            writeln!(out)?;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cli;
    use clap::Parser;

    #[test]
    fn all_rules_commands_are_reachable_with_the_expected_arguments() {
        for options in [
            "check --format json",
            "update --format table",
            "validate db.json --prev-version 2026121801",
            "bump-version db.json",
            "sign --manifest m.json --key-env UPDATE_SIGNING_PRIVATE_KEY --out sig",
            "sign --manifest m.json --key file --out sig",
            "sync-upstream --rules db.json --max-new 50 --dry-run --github-output log",
        ] {
            Cli::try_parse_from(
                ["diag-cli", "rules"]
                    .into_iter()
                    .chain(options.split_whitespace()),
            )
            .unwrap();
        }
        for options in [
            "update --format md",
            "sign --manifest m.json --out sig",
            "sign --manifest m.json --key file --key-env VAR --out sig",
            "sync-upstream --rules db.json --max-new -2",
        ] {
            assert!(
                Cli::try_parse_from(
                    ["diag-cli", "rules"]
                        .into_iter()
                        .chain(options.split_whitespace())
                )
                .is_err()
            );
        }
    }

    #[test]
    fn disabled_rules_check_stays_offline() {
        let cfg = UpdateConfig {
            rules_enabled: false,
            ..Default::default()
        };
        let mut status = Status {
            outcome: "UpToDate",
            db_version: 2026121801,
            entry_count: 1,
            available_version: None,
            persisted_to_disk: None,
        };
        assert!(fetch(&cfg, Path::new("."), false, &mut status).is_err());
        assert_eq!(status.db_version, 2026121801);
    }
}
