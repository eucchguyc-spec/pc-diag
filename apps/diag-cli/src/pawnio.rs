//! Explicit endpoint check and offline import. Neither command executes
//! sensor modules or creates a service, irrespective of startup settings.
use super::Error;
use diag_platform::kernel_sensors::probe_pawnio;
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(clap::Subcommand)]
pub(super) enum Action {
    /// Verify files and probe an installed system device without loading modules.
    Status,
    /// Import selected .bin files from an official PawnIO.Modules release ZIP.
    ImportModules { zip_path: PathBuf },
}

pub(super) fn run(action: Action, base: &Path, out: &mut dyn Write) -> Result<(), Error> {
    match action {
        Action::Status => {
            let info = diag_core::pawnio_advisory();
            if !info.detected_anti_cheats.is_empty() {
                writeln!(
                    out,
                    "Warning · Anti-cheat detected ({}) · May affect game startup or device access.",
                    info.detected_anti_cheats.join(" / ")
                )?;
            }
            let status = probe_pawnio(base);
            writeln!(out, "PawnIO  {}", super::sensors::display(&status))?;
            use diag_model::PawnioStatus::*;
            match status {
                MissingPawnIoDriver => writeln!(out, "https://pawnio.eu/")?,
                BundledInstallerReady => writeln!(
                    out,
                    "Verified PawnIO Setup 2.2.0. Use the desktop app to install interactively."
                )?,
                SystemDriverReadyMissingModules { .. } | MissingPortableModules { .. } => writeln!(
                    out,
                    "https://github.com/namazso/PawnIO.Modules/releases/latest\nUse diag-cli pawnio import-modules <ZIP>"
                )?,
                ReadyPortableLocal { .. } => writeln!(out, "Files verified. No service started.")?,
                ReadySystem { .. } => {
                    writeln!(out, "System device opened and closed. No modules executed.")?
                }
                UnlistedModules { .. } => writeln!(
                    out,
                    "CustomModule · The official driver must accept the module signature. Strict mode requires listed hashes."
                )?,
                LoadFailed { .. } | RequiresElevation => {
                    let reason = match &status {
                        LoadFailed { reason } => reason.as_str(),
                        _ => "5",
                    };
                    if let Some(hint) = diag_core::pawnio_service_hint(reason, true) {
                        writeln!(out, "{hint}")?;
                    }
                    if matches!(status, RequiresElevation) {
                        writeln!(out, "Run this check as administrator.")?;
                    }
                    if !info.detected_anti_cheats.is_empty()
                        && (matches!(status, RequiresElevation)
                            || reason.starts_with("PawnIO:Open:")
                            || reason.starts_with("PawnIO:StartService:"))
                    {
                        writeln!(
                            out,
                            "可能遭防外掛（{}）或系統安全策略攔截",
                            info.detected_anti_cheats.join(" / ")
                        )?;
                    }
                }
                _ => {}
            }
        }
        Action::ImportModules { zip_path } => {
            let report = diag_core::import_pawnio_modules_zip(&zip_path, base)
                .map_err(|e| Error::Sensors(e.to_string()))?;
            let mut review = false;
            for file in &report.modules {
                writeln!(
                    out,
                    "{:<21} {:<18} {}",
                    file.name,
                    format!("{:?}", file.trust),
                    file.sha256
                )?;
                review |= file.trust == diag_model::ModuleTrust::UnlistedVersion;
            }
            writeln!(
                out,
                "Imported {} module(s) into drivers/pawnio/",
                report.modules.len()
            )?;
            if review {
                writeln!(
                    out,
                    "CustomModule · Unlisted SHA-256. The driver checks signatures. Strict mode accepts only listed hashes. No module was activated."
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Cli, Command};
    use super::*;
    use clap::Parser;
    #[test]
    fn status_and_import_are_separate_commands() {
        assert!(matches!(
            Cli::try_parse_from(["diag-cli", "pawnio", "status"])
                .unwrap()
                .command,
            Command::Pawnio {
                action: Action::Status
            }
        ));
        let path = r"C:\My Files\release_0_2_12.zip";
        assert!(
            matches!(Cli::try_parse_from(["diag-cli","pawnio","import-modules", path]).unwrap().command,
            Command::Pawnio {action:Action::ImportModules {zip_path}} if zip_path == Path::new(path))
        );
        assert!(Cli::try_parse_from(["diag-cli", "pawnio", "import-modules"]).is_err());
    }
}
