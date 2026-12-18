//! Update commands never request elevation or carry secrets in arguments.
use super::{Error, settings};
use clap::{Subcommand, ValueEnum};
use diag_core::{DiagController, DiagEvent, PortablePaths};
use diag_model::UpdateState;
use diag_updater::keys::{self, KeySource};
use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Output {
    Table,
    Json,
}

#[derive(Subcommand)]
pub(super) enum Action {
    /// Fetch and verify the public stable manifest. Does not install files.
    Check {
        #[arg(long, value_enum, default_value = "table")]
        format: Output,
    },
    /// Install a signed release. Noninteractive use requires --yes.
    Apply {
        #[arg(long)]
        yes: bool,
        /// Permit a signed older release for this invocation only.
        #[arg(long)]
        allow_downgrade: bool,
    },
    /// Create a fresh key pair in new files. Keep the secret outside repositories.
    Keygen {
        #[arg(long)]
        out_private: PathBuf,
        #[arg(long)]
        out_public: PathBuf,
    },
    /// Sign the exact manifest bytes using a key file or a named environment variable.
    Sign {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long, conflicts_with = "key_env", required_unless_present = "key_env")]
        key: Option<PathBuf>,
        #[arg(long, required_unless_present = "key")]
        key_env: Option<String>,
        #[arg(long)]
        out: PathBuf,
        /// Fail if the signing key doesn't correspond to this build.
        #[arg(long)]
        require_embedded: bool,
    },
}

fn status(out: &mut dyn Write, format: Output, state: &UpdateState) -> Result<(), Error> {
    if matches!(format, Output::Json) {
        serde_json::to_writer_pretty(&mut *out, state)?;
        writeln!(out)?;
        return Ok(());
    }
    match state {
        UpdateState::UpdateAvailable { manifest: m }
        | UpdateState::ReadOnlyLocation { manifest: m, .. } => {
            writeln!(
                out,
                "{} -> {}  {} bytes  Ed25519 verified\n{}",
                diag_updater::VERSION,
                m.version,
                m.size_bytes,
                m.download_url
            )?;
            if let UpdateState::ReadOnlyLocation { reason, .. } = state {
                if reason == "UpdateRequiresManualInstall"
                    && let Some(min) = &m.min_supported_from
                {
                    writeln!(out, "{reason}  min_supported_from={min}")?;
                } else {
                    writeln!(out, "ReadOnlyLocation  {reason}")?;
                }
            }
        }
        UpdateState::UpToDate { checked_at_utc } => {
            writeln!(out, "UpToDate  {}  {checked_at_utc}", diag_updater::VERSION)?
        }
        UpdateState::ReadyToRestart { version } => writeln!(out, "Installed {version}")?,
        UpdateState::Failed { message } => writeln!(out, "Failed  {message}")?,
        _ => writeln!(out, "{state:?}")?,
    }
    Ok(())
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Update(e.to_string())
}

pub(super) fn run(action: Action, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    match action {
        Action::Keygen {
            out_private,
            out_public,
        } => {
            keys::generate_keypair(&out_private, &out_public).map_err(failed)?;
            writeln!(
                out,
                "Key pair created. Store an offline backup outside the project."
            )?;
        }
        Action::Sign {
            manifest,
            key,
            key_env,
            out: dest,
            require_embedded,
        } => {
            let source = match (&key, &key_env) {
                (Some(path), None) => KeySource::File(path),
                (None, Some(name)) => KeySource::Environment(name),
                _ => return Err(failed("Signing source required")),
            };
            keys::sign_manifest(&manifest, source, &dest, require_embedded).map_err(failed)?;
            writeln!(out, "Signed manifest")?;
        }
        Action::Check { format } => {
            let config = settings(base)?;
            match diag_updater::check(&config.update, base, true, false) {
                Ok(check) => status(out, format, &check)?,
                Err(err) => {
                    status(
                        out,
                        format,
                        &UpdateState::Failed {
                            message: err.to_string(),
                        },
                    )?;
                    return Err(failed(err));
                }
            }
        }
        Action::Apply {
            yes,
            allow_downgrade,
        } => {
            let cfg = settings(base)?;
            let state =
                diag_updater::check(&cfg.update, base, true, allow_downgrade).map_err(failed)?;
            status(out, Output::Table, &state)?;
            let manifest = match state {
                UpdateState::UpdateAvailable { manifest } => manifest,
                UpdateState::UpToDate { .. } => return Ok(()),
                _ => return Err(failed("UpdateRequiresManualInstall")),
            };
            if !yes {
                if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                    return Err(failed("Confirmation required. Pass --yes to install."));
                }
                write!(
                    out,
                    "Install both executables and any bundled PawnIO files? [y/N] "
                )?;
                out.flush()?;
                let mut input = String::new();
                io::stdin().read_line(&mut input)?;
                if !matches!(input.trim().to_ascii_lowercase().as_str(), "yes" | "y") {
                    return Ok(());
                }
            }
            let exe = std::env::current_exe()?;
            let controller = DiagController::new(cfg, PortablePaths::new(base));
            let task = controller.install_with_policy(manifest, allow_downgrade)?;
            let mut result = None;
            for e in task.events.iter() {
                match e {
                    DiagEvent::UpdateStatusChanged(s) => match *s {
                        UpdateState::Downloading {
                            downloaded_bytes,
                            total_bytes,
                            ..
                        } => {
                            if io::stderr().is_terminal() {
                                eprint!("\rDownload {downloaded_bytes}/{total_bytes} B");
                            }
                        }
                        UpdateState::Verifying { .. } => eprintln!("\nVerifying SHA-256"),
                        state => result = Some(state),
                    },
                    DiagEvent::Failed(message) => return Err(failed(message)),
                    _ => {}
                }
            }
            task.join()?;
            match result {
                Some(ref state @ UpdateState::ReadyToRestart { .. }) => {
                    status(out, Output::Table, state)?;
                    out.flush()?;
                    diag_updater::spawn_updated_exe(&exe).map_err(failed)?;
                }
                Some(UpdateState::Failed { message }) => return Err(failed(message)),
                _ => return Err(failed("UpdateIncomplete")),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::Cli;
    use clap::Parser;
    #[test]
    fn manual_install_reason_is_distinct_from_a_read_only_folder() {
        let state = diag_model::UpdateState::ReadOnlyLocation {
            manifest: diag_model::UpdateManifest {
                min_supported_from: Some("7.0.0".into()),
                ..Default::default()
            },
            reason: "UpdateRequiresManualInstall".into(),
        };
        let mut bytes = Vec::new();
        super::status(&mut bytes, super::Output::Table, &state).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("UpdateRequiresManualInstall  min_supported_from=7.0.0"));
        assert!(!text.contains("ReadOnlyLocation"));
    }

    #[test]
    fn signing_selects_one_source_and_downgrade_is_apply_only() {
        for (input, ok) in [
            ("check --format json", true),
            ("check --allow-downgrade", false),
            ("apply --yes --allow-downgrade", true),
            ("keygen --out-private first --out-public second", true),
            ("sign --manifest m --key p --out s", true),
            (
                "sign --manifest m --key-env CI_SIGNING --out s --require-embedded",
                true,
            ),
            ("sign --manifest m --out s", false),
            ("sign --manifest m --key-env A --key p --out s", false),
        ] {
            assert_eq!(
                Cli::try_parse_from(
                    ["diag-cli", "update"]
                        .into_iter()
                        .chain(input.split_whitespace())
                )
                .is_ok(),
                ok
            );
        }
    }
}
