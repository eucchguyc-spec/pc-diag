use crate::Error;
use diag_core::native_jump::open_target;
use diag_model::NativeJumpTarget;
use std::io::Write;

#[derive(clap::Args)]
pub(crate) struct Args {
    /// Windows channel name, e.g. System or Microsoft-Windows-Kernel-PnP/Configuration.
    #[arg(long, value_parser = channel_name)]
    channel: String,
    /// EventRecordID from this channel. Omit to open the live log.
    #[arg(long, value_name = "ID")]
    record_id: Option<u64>,
    /// Include this many IDs on each side (default 5). Use 0 for only this record.
    #[arg(long, value_name = "N", requires = "record_id")]
    context: Option<u64>,
    /// Only write the verified EVTX slice. Never open a window or a live log.
    #[arg(long, requires = "record_id")]
    export_only: bool,
}

fn channel_name(s: &str) -> Result<String, &'static str> {
    diag_events::valid_channel(s)
        .then(|| s.to_owned())
        .ok_or("Invalid event channel")
}

impl Args {
    fn target(self) -> NativeJumpTarget {
        match self.record_id {
            Some(record_id) => NativeJumpTarget::EventRecord {
                channel: self.channel,
                record_id,
                context_radius: self
                    .context
                    .unwrap_or(NativeJumpTarget::DEFAULT_CONTEXT_RADIUS),
            },
            None => NativeJumpTarget::EventChannel {
                channel: self.channel,
            },
        }
    }
}

pub(crate) fn run(args: Args, out: &mut dyn Write) -> Result<(), Error> {
    let export_only = args.export_only;
    let target = args.target();
    if export_only {
        let NativeJumpTarget::EventRecord {
            channel,
            record_id,
            context_radius,
        } = target
        else {
            unreachable!("clap requires --record-id for --export-only");
        };
        let path = diag_events::export_event_slice_evtx(&channel, record_id, context_radius)?;
        writeln!(out, "EVTX {}", path.display())?;
        return Ok(());
    }
    let result = open_target(&target)?;
    writeln!(
        out,
        "{} · fallback_used={}",
        result.message, result.fallback_used
    )?;
    if let Some(path) = result.view_path {
        writeln!(out, "EVTX {}", path.display())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    fn parse(args: &[&str]) -> Result<NativeJumpTarget, clap::Error> {
        let cli = Cli::try_parse_from(
            ["diag-cli", "open-event", "--channel"]
                .into_iter()
                .chain(args.iter().copied()),
        )?;
        let Command::OpenEvent(a) = cli.command else {
            unreachable!()
        };
        Ok(a.target())
    }

    #[test]
    fn selects_live_default_or_exact_without_launching() {
        assert_eq!(
            parse(&["System"]).unwrap(),
            NativeJumpTarget::EventChannel {
                channel: "System".into()
            }
        );
        assert_eq!(
            parse(&["Application", "--record-id", "23"]).unwrap(),
            NativeJumpTarget::event_record("Application", 23)
        );
        assert!(matches!(
            parse(&["Setup", "--record-id", "0", "--context", "0"]),
            Ok(NativeJumpTarget::EventRecord {
                record_id: 0,
                context_radius: 0,
                ..
            })
        ));
    }

    #[test]
    fn export_only_is_explicit_and_requires_a_record() {
        assert!(parse(&["System", "--export-only"]).is_err());
        let cli = Cli::try_parse_from([
            "diag-cli",
            "open-event",
            "--channel",
            "System",
            "--record-id",
            "7213",
            "--context",
            "0",
            "--export-only",
        ])
        .unwrap();
        let Command::OpenEvent(args) = cli.command else {
            unreachable!()
        };
        assert!(args.export_only);
        assert_eq!(
            args.target(),
            NativeJumpTarget::EventRecord {
                channel: "System".into(),
                record_id: 7213,
                context_radius: 0
            }
        );
    }

    #[test]
    fn rejects_invalid_channel_and_context() {
        for a in [
            &["System & x"][..],
            &["Setup", "--context", "5"],
            &["Application", "--record-id", "-1"],
            &["System", "--record-id", "10", "--context", "abc"],
        ] {
            assert!(parse(a).is_err());
        }
    }
}
