//! Background update jobs. A check never waits for the diagnostic job lease.
use crate::{
    AppConfig, DiagController, DiagEvent, PortablePaths, TaskHandle, heavy::HeavyLease, preferences,
};
use crossbeam_channel::Sender;
use diag_model::{UpdateManifest, UpdateState};
use std::{io, sync::atomic::Ordering};

fn event(state: UpdateState) -> DiagEvent {
    DiagEvent::UpdateStatusChanged(Box::new(state))
}
fn publish(tx: &Sender<DiagEvent>, state: UpdateState) {
    let _ = tx.send(event(state));
}
fn final_event(result: diag_updater::Result<UpdateState>) -> DiagEvent {
    event(result.unwrap_or_else(|err| UpdateState::Failed {
        message: err.to_string(),
    }))
}

pub(crate) fn store_skip(paths: &PortablePaths, version: &str) -> io::Result<()> {
    let _writer = preferences::SETTINGS_GUARD
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Update:InvalidSettings");
    let mut document = preferences::read(paths).map_err(|_| invalid())?;
    let cfg: AppConfig = document.clone().try_into().map_err(|_| invalid())?;
    cfg.validate()?;
    let section = document
        .entry("update")
        .or_insert_with(|| toml::Value::Table(Default::default()))
        .as_table_mut()
        .ok_or_else(invalid)?;
    section.insert(
        "skipped_version".into(),
        toml::Value::String(version.into()),
    );
    let text = toml::to_string_pretty(&document).map_err(|_| invalid())?;
    if text.len() as u64 > crate::config::CONFIG_LIMIT {
        return Err(invalid());
    }
    paths.save_settings(&text)
}

impl DiagController {
    pub fn releases_url(&self) -> Option<String> {
        diag_updater::manifest::releases_url(&self.config.update).ok()
    }
    pub fn check_for_updates(&self, manual: bool) -> io::Result<TaskHandle> {
        let mut config = self.config.update.clone();
        let paths = self.paths.clone();
        TaskHandle::start("diag-update-check", move |cancel, tx| {
            if !manual && (!config.enabled || !config.check_on_startup) {
                return Ok(event(UpdateState::Idle));
            }
            publish(tx, UpdateState::Checking);
            if !manual
                && let Ok(disk) = AppConfig::load(&paths, false)
                && paths.config().is_file()
            {
                config.skipped_version = disk.update.skipped_version;
            }
            if cancel.load(Ordering::Acquire) {
                return Ok(event(UpdateState::Idle));
            }
            Ok(final_event(diag_updater::check(
                &config,
                paths.base(),
                manual,
                false,
            )))
        })
    }

    pub fn skip_update_version(&self, version: String) -> io::Result<TaskHandle> {
        let paths = self.paths.clone();
        TaskHandle::start("diag-update-skip", move |_, _| {
            if !diag_updater::manifest::should_offer_update(diag_updater::VERSION, &version) {
                return Ok(event(UpdateState::Failed {
                    message: "UpdateVersionInvalid".into(),
                }));
            }
            Ok(event(match store_skip(&paths, &version) {
                Ok(()) => UpdateState::Skipped { version },
                Err(_) => UpdateState::Failed {
                    message: "Update:CannotSaveSkippedVersion".into(),
                },
            }))
        })
    }

    pub fn download_and_apply_update(&self, manifest: UpdateManifest) -> io::Result<TaskHandle> {
        self.install_with_policy(manifest, false)
    }

    /// Only the explicit CLI --allow-downgrade command may use this entry.
    pub fn install_with_policy(
        &self,
        manifest: UpdateManifest,
        allow_downgrade: bool,
    ) -> io::Result<TaskHandle> {
        let controller = self.clone();
        TaskHandle::start("diag-update-install", move |cancel, tx| {
            let mut prepared = false;
            let mut lease = None;
            let result = diag_updater::install(
                &controller.config.update,
                controller.paths.base(),
                &manifest,
                allow_downgrade,
                || cancel.load(Ordering::Acquire),
                |state| publish(tx, state),
                |kit| {
                    lease = Some(
                        HeavyLease::cpu()
                            .map_err(|_| io::Error::other("Update:DiagnosticJobBusy"))?,
                    );
                    controller.set_sensor_poll_interval_ms(None)?;
                    controller.prepare_sensors_for_update(kit)?;
                    prepared = true;
                    Ok(())
                },
            );
            if prepared && result.is_err() {
                controller.resume_sensors_after_failed_update();
            }
            drop(lease);
            Ok(final_event(result))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn legacy_config_and_unknown_fields_survive_skip() {
        let base = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("skip-test-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let paths = PortablePaths::new(&base);
        fs::write(paths.config(), "days=14\n[custom]\nkeep=42\n").unwrap();
        let app = AppConfig::load(&paths, false).unwrap();
        assert!(app.update.enabled && app.update.check_on_startup);
        store_skip(&paths, "0.7.1").unwrap();
        let cfg = AppConfig::load(&paths, false).unwrap();
        assert_eq!(cfg.update.skipped_version, "0.7.1");
        assert!(
            fs::read_to_string(paths.config())
                .unwrap()
                .contains("keep = 42")
        );
        fs::write(paths.config(), "!broken").unwrap();
        assert!(store_skip(&paths, "0.7.2").is_err());
        assert_eq!(fs::read_to_string(paths.config()).unwrap(), "!broken");
        fs::remove_file(paths.config()).unwrap();
        fs::remove_dir(base).unwrap();
    }
    #[test]
    fn disabled_startup_never_connects_and_manual_failure_is_structured() {
        let mut cfg = AppConfig::default();
        cfg.update.enabled = false;
        let ctrl = DiagController::new(cfg, PortablePaths::current().unwrap());
        for manual in [true, false] {
            let task = ctrl.check_for_updates(manual).unwrap();
            let mut results = vec![];
            for message in task.events.iter() {
                if let DiagEvent::UpdateStatusChanged(s) = message {
                    results.push(*s);
                }
            }
            task.join().unwrap();
            if manual {
                assert!(matches!(
                    results.as_slice(),
                    [UpdateState::Checking, UpdateState::Failed { .. }]
                ))
            } else {
                assert_eq!(results, [UpdateState::Idle])
            }
        }
    }
}
