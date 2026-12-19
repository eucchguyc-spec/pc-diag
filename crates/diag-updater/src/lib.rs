//! Signed portable releases. User-facing callers must revalidate before install.
pub mod apply;
pub mod download;
pub mod keys;
pub mod manifest;
mod network;
pub mod rules_updater;
pub mod service;
mod verify;
pub use apply::{cleanup_old_artifacts, spawn_updated_exe};
pub use service::{AttachedServiceOverwriteDecision, evaluate_attached_service_path};

use diag_model::{
    UpdateCheckTrigger, UpdateConfig, UpdateManifest, UpdatePromptDecision, UpdateState,
};
use manifest::Verified;
use std::{fs::File, io, path::Path};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
#[cfg(windows)]
static IMAGE: std::sync::OnceLock<(u32, u32, u32)> = std::sync::OnceLock::new();

/// Save filesystem identity before another instance can rename this image.
/// The OS may continue reporting the original path after a self-update.
pub fn startup(root: &Path) {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe()
        && let Ok(identity) = service::file_id(&exe)
    {
        let _ = IMAGE.set(identity);
    }
    cleanup_old_artifacts(root);
}

fn validate_running_image(root: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    if exe.parent() != Some(root)
        || !exe.file_name().is_some_and(|n| {
            n.eq_ignore_ascii_case("diag-ui.exe") || n.eq_ignore_ascii_case("diag-cli.exe")
        })
    {
        return Err(Error::Minimum);
    }
    #[cfg(windows)]
    if IMAGE.get() != Some(&service::file_id(&exe)?) {
        return Err(Error::Changed);
    }
    Ok(())
}
const MANIFEST_LIMIT: u64 = 256 * 1024;
const MAX_ASSET: u64 = 256 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("UpdatePublicKeyNotBound")]
    NoKey,
    #[error("UpdateRepositoryNotConfigured")]
    NoRepository,
    #[error("UpdateDisabled")]
    Disabled,
    #[error("UpdateNetworkUnavailable")]
    Network,
    #[error("UpdateNetworkUnavailable [{code} {target} attempt={attempt}]")]
    Transport {
        code: &'static str,
        target: &'static str,
        attempt: u8,
    },
    #[error("UpdateHTTP {0}")]
    Http(u16),
    #[error("UpdateSignatureInvalid")]
    Signature,
    #[error("UpdateVersionInvalid")]
    Version,
    #[error("UpdateManifestInvalid")]
    Manifest,
    #[error("RulesInvalid: {0}")]
    Rules(&'static str),
    #[error("UpdateUrlNotAllowed")]
    Url,
    #[error("UpdateRequiresManualInstall")]
    Minimum,
    #[error("UpdateAssetSizeMismatch")]
    Size,
    #[error("UpdateAssetHashMismatch")]
    Hash,
    #[error("UpdateReleaseChanged")]
    Changed,
    #[error("UpdateCancelled")]
    Cancelled,
    #[error("KeyDestination: use new file names and keep the private key outside any repository")]
    KeyPath,
    #[error("Signing key unavailable, malformed, or does not match the embedded public key")]
    InvalidKey,
    #[error("Secure random source unavailable")]
    Entropy,
    #[error("{0}")]
    Io(#[from] io::Error),
}

fn read_only(manifest: UpdateManifest) -> UpdateState {
    UpdateState::ReadOnlyLocation {
        manifest,
        reason: "UpdateReadOnlyLocation".into(),
    }
}

fn decision(
    cfg: &UpdateConfig,
    root: &Path,
    manifest: UpdateManifest,
    manual: bool,
    allow_downgrade: bool,
) -> Result<UpdateState> {
    if !manifest::offer(VERSION, &manifest.version, manual && allow_downgrade)? {
        return Ok(UpdateState::UpToDate {
            checked_at_utc: std::time::SystemTime::now().into(),
        });
    }
    if !manual
        && manifest::evaluate_update_prompt(
            VERSION,
            &manifest.version,
            &cfg.skipped_version,
            UpdateCheckTrigger::StartupAuto,
            false,
            false,
        )? == UpdatePromptDecision::Suppress
    {
        return Ok(UpdateState::Skipped {
            version: manifest.version,
        });
    }
    if manifest::requires_manual_install(&manifest)? {
        return Ok(UpdateState::ReadOnlyLocation {
            manifest,
            reason: Error::Minimum.to_string(),
        });
    }
    if !apply::is_directory_writable(root) {
        return Ok(read_only(manifest));
    }
    Ok(UpdateState::UpdateAvailable { manifest })
}

pub fn check(
    cfg: &UpdateConfig,
    root: &Path,
    manual: bool,
    allow_downgrade: bool,
) -> Result<UpdateState> {
    check_cancellable(cfg, root, manual, allow_downgrade, &|| false)
}

pub fn check_cancellable(
    cfg: &UpdateConfig,
    root: &Path,
    manual: bool,
    allow_downgrade: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<UpdateState> {
    if !manual && (!cfg.enabled || !cfg.check_on_startup) {
        return Ok(UpdateState::Idle);
    }
    let trigger = if manual {
        UpdateCheckTrigger::Manual
    } else {
        UpdateCheckTrigger::StartupAuto
    };
    decision(
        cfg,
        root,
        download::fetch_latest_manifest(cfg, trigger, cancelled)?.0,
        manual,
        allow_downgrade,
    )
}

/// The GUI/CLI copy is display data, not authorization. Re-fetch and verify
/// original bytes, version policy and exact equality before touching disk.
pub fn install(
    cfg: &UpdateConfig,
    root: &Path,
    displayed: &UpdateManifest,
    allow_downgrade: bool,
    cancelled: impl Fn() -> bool,
    mut emit: impl FnMut(UpdateState),
    prepare: impl FnOnce(bool) -> io::Result<()>,
) -> Result<UpdateState> {
    let signed = download::fetch_latest_manifest(cfg, UpdateCheckTrigger::Manual, &cancelled)?;
    if &signed.0 != displayed || !manifest::offer(VERSION, &signed.0.version, allow_downgrade)? {
        return Err(Error::Changed);
    }
    if manifest::requires_manual_install(&signed.0)? {
        return Err(Error::Minimum);
    }
    if cancelled() {
        return Err(Error::Cancelled);
    }
    if !apply::is_directory_writable(root) {
        return Ok(read_only(signed.0));
    }
    emit(UpdateState::Downloading {
        version: signed.0.version.clone(),
        downloaded_bytes: 0,
        total_bytes: signed.0.size_bytes,
    });
    commit_release(
        root,
        &signed,
        |signed| {
            validate_running_image(root)?;
            download::download_and_verify_asset(cfg, root, signed, &mut |state| {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                emit(state);
                Ok(())
            })
        },
        &cancelled,
        prepare,
    )
}

fn commit_release(
    root: &Path,
    signed: &Verified,
    download: impl FnOnce(&Verified) -> Result<File>,
    cancelled: impl Fn() -> bool,
    prepare: impl FnOnce(bool) -> io::Result<()>,
) -> Result<UpdateState> {
    // A verified manifest can still require manual installation. Enforce
    // that requirement even for a caller bypassing the UI decision path.
    if manifest::requires_manual_install(&signed.0)? {
        return Err(Error::Minimum);
    }
    let _lock = apply::InstallLock::acquire(root)?;
    apply::prepare_staging(root)?;
    struct Staging<'a>(&'a Path);
    impl Drop for Staging<'_> {
        fn drop(&mut self) {
            apply::discard_staging(self.0)
        }
    }
    let _cleanup = Staging(root);
    let pinned = apply::pin_staging(root)?;
    let archive = download(signed)?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let files = apply::extract_zip_safely(archive, root)?;
    drop(pinned);
    let full = signed.0.asset_name.ends_with("-windows-x64-full.zip");
    if full != files.has_installer() || (full && files.iter().len() != 14) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Update:UnexpectedBundleContents",
        )
        .into());
    }
    if !["diag-cli.exe", "diag-ui.exe"]
        .iter()
        .all(|&name| files.iter().any(|p| p == Path::new(name)))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Update:MissingExecutable").into());
    }
    let drivers = files.iter().any(|path| {
        path.components()
            .next()
            .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case("drivers"))
    });
    if cancelled() {
        return Err(Error::Cancelled);
    }
    // A full public package cannot replace a driver or DLL. The callback
    // still shuts down any active session before the first file rename.
    prepare(drivers && !full)?;
    if cancelled() {
        return Err(Error::Cancelled);
    }
    // From the first rename onwards only success or rollback can end this job.
    apply::replace_files_with_rollback(root, files)?;
    Ok(UpdateState::ReadyToRestart {
        version: signed.0.version.clone(),
    })
}

#[cfg(test)]
mod tests;
