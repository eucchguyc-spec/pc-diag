//! Background update jobs. A check never waits for the diagnostic job lease.
use crate::{DiagController, DiagEvent, TaskHandle, heavy::HeavyLease, preferences};
use diag_model::{UpdateCheckTrigger, UpdateConfig, UpdateManifest, UpdateState};
use diag_updater::manifest::normalize_update_version;
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const STARTUP_DELAY: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipOutcome {
    Persisted,
    SessionOnlyReadOnly,
    InvalidVersion,
}

#[derive(Debug)]
pub(crate) struct UpdateSession {
    startup_enabled: AtomicBool,
    dismissed: AtomicBool,
    skipped: Mutex<String>,
}

impl UpdateSession {
    pub(crate) fn new(config: &UpdateConfig) -> Self {
        Self {
            startup_enabled: config.check_on_startup.into(),
            dismissed: false.into(),
            skipped: Mutex::new(
                normalize_update_version(&config.skipped_version).unwrap_or_default(),
            ),
        }
    }

    fn skipped(&self) -> std::sync::MutexGuard<'_, String> {
        self.skipped.lock().unwrap_or_else(|err| err.into_inner())
    }
}

fn event(state: UpdateState) -> DiagEvent {
    DiagEvent::UpdateStatusChanged(Box::new(state))
}
fn publish(tx: &crossbeam_channel::Sender<DiagEvent>, state: UpdateState) {
    let _ = tx.send(event(state));
}
fn final_event(result: diag_updater::Result<UpdateState>) -> DiagEvent {
    event(result.unwrap_or_else(|err| UpdateState::Failed {
        message: err.to_string(),
    }))
}

impl DiagController {
    pub fn releases_url(&self) -> Option<String> {
        diag_updater::manifest::releases_url(&self.config.update).ok()
    }

    pub fn check_on_startup(&self) -> bool {
        self.updates.startup_enabled.load(Ordering::Acquire)
    }

    pub fn dismissed_in_session(&self) -> bool {
        self.updates.dismissed.load(Ordering::Acquire)
    }

    pub fn skipped_update_version(&self) -> String {
        self.updates.skipped().clone()
    }

    /// Explicit GUI entry point. Constructing a controller (including in CLI
    /// commands) never starts this worker. The guard covers all GUI frames,
    /// clones, and a second controller created within the same process.
    pub fn start_startup_update_check_if_enabled(&self) -> io::Result<Option<TaskHandle>> {
        static STARTED: AtomicBool = AtomicBool::new(false);
        if !self.config.update.enabled
            || !self.check_on_startup()
            || STARTED.swap(true, Ordering::AcqRel)
        {
            return Ok(None);
        }
        self.spawn_update_check(UpdateCheckTrigger::StartupAuto, STARTUP_DELAY)
            .map(Some)
    }

    pub fn check_for_updates(&self, manual: bool) -> io::Result<TaskHandle> {
        if manual {
            return self.spawn_update_check(UpdateCheckTrigger::Manual, Duration::ZERO);
        }
        // Legacy callers must share the same delay and one-shot guard as the GUI.
        Ok(self
            .start_startup_update_check_if_enabled()?
            .unwrap_or_else(|| TaskHandle::completed(event(UpdateState::Idle))))
    }

    fn spawn_update_check(
        &self,
        trigger: UpdateCheckTrigger,
        delay: Duration,
    ) -> io::Result<TaskHandle> {
        let mut config = self.config.update.clone();
        let session = Arc::clone(&self.updates);
        let paths = self.paths.clone();
        TaskHandle::start("diag-update-check", move |cancel, tx| {
            let manual = trigger == UpdateCheckTrigger::Manual;
            let stop = || {
                cancel.load(Ordering::Acquire)
                    || (!manual
                        && (!config.enabled || !session.startup_enabled.load(Ordering::Acquire)))
            };
            let started = Instant::now();
            while !stop() && started.elapsed() < delay {
                thread::sleep(
                    delay
                        .saturating_sub(started.elapsed())
                        .min(Duration::from_millis(25)),
                );
            }
            if stop() {
                return Ok(event(UpdateState::Idle));
            }
            // A session-only skip must win over any stale value on read-only media.
            config.check_on_startup = session.startup_enabled.load(Ordering::Acquire);
            config.skipped_version = session.skipped().clone();
            publish(tx, UpdateState::Checking);
            let result =
                diag_updater::check_cancellable(&config, paths.base(), manual, false, &stop);
            Ok(if stop() {
                event(UpdateState::Idle)
            } else {
                final_event(result)
            })
        })
    }

    pub fn dismiss_update_modal_for_session(&self) {
        self.updates.dismissed.store(true, Ordering::Release);
    }

    pub fn skip_update_version(&self, version: &str) -> SkipOutcome {
        let Ok(version) = normalize_update_version(version) else {
            return SkipOutcome::InvalidVersion;
        };
        let guard = preferences::writer();
        self.dismiss_update_modal_for_session();
        *self.updates.skipped() = version.clone();
        match preferences::save_update_field(&guard, &self.paths, "skipped_version", version) {
            Ok(()) => SkipOutcome::Persisted,
            Err(_) => SkipOutcome::SessionOnlyReadOnly,
        }
    }

    pub fn clear_skipped_update_version(&self) -> io::Result<()> {
        let guard = preferences::writer();
        preferences::save_update_field(&guard, &self.paths, "skipped_version", "")?;
        self.updates.skipped().clear();
        Ok(())
    }

    pub fn set_check_on_startup(&self, enabled: bool) -> io::Result<()> {
        let guard = preferences::writer();
        preferences::save_update_field(&guard, &self.paths, "check_on_startup", enabled)?;
        self.updates
            .startup_enabled
            .store(enabled, Ordering::Release);
        Ok(())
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
    use crate::{AppConfig, PortablePaths, UiPreferences};
    use std::fs;

    fn fixture(name: &str, text: &str) -> PortablePaths {
        let base = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("app-update-{name}-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let paths = PortablePaths::new(base);
        fs::write(paths.config(), text).unwrap();
        paths
    }

    fn remove_fixture(paths: &PortablePaths) {
        fs::remove_file(paths.config()).unwrap();
        // Also verify that the atomic writer left no temporary files.
        fs::remove_dir(paths.base()).unwrap();
    }

    #[test]
    fn skip_reset_and_toggles_preserve_comments_and_other_sections() {
        let paths = fixture(
            "preferences",
            concat!(
                "# custom settings\ndays=14\n[custom]\nkeep=42\n",
                "[update] # external updater\nrepo_owner = 'owner'\n",
                "skipped_version = '' # keep this comment\n",
                "rules_auto_update = false\nrules_check_interval_mins = 240\n",
                "other = 'note'\n[ui]\nwidth=1280 # width\n",
            ),
        );
        let app = AppConfig::load(&paths, false).unwrap();
        assert!(app.update.enabled && app.update.check_on_startup);
        let ctrl = DiagController::new(app, paths.clone());
        let clone = ctrl.clone();
        assert_eq!(ctrl.skip_update_version("v1.2.3"), SkipOutcome::Persisted);
        assert!(clone.dismissed_in_session());
        assert_eq!(clone.skipped_update_version(), "1.2.3");
        let stored = AppConfig::load(&paths, false).unwrap();
        assert_eq!(stored.update.skipped_version, "1.2.3");
        assert_eq!(stored.update.repo_owner, "owner");
        assert!(!stored.update.rules_auto_update);

        let next = DiagController::new(stored, paths.clone());
        assert_eq!(next.skipped_update_version(), "1.2.3");
        assert!(!next.dismissed_in_session());
        next.set_check_on_startup(false).unwrap();
        assert!(!next.check_on_startup());
        next.set_rules_auto_update(true).unwrap();
        next.save_preferences(UiPreferences::default())
            .unwrap()
            .join()
            .unwrap();
        next.clear_skipped_update_version().unwrap();
        assert!(next.skipped_update_version().is_empty());
        let stored = AppConfig::load(&paths, false).unwrap();
        assert!(!stored.update.check_on_startup);
        assert_eq!(stored.update.repo_owner, "owner");
        assert!(stored.update.skipped_version.is_empty());
        assert_eq!(stored.update.rules_check_interval_mins, 240);
        assert!(stored.update.rules_auto_update);
        let saved = fs::read_to_string(paths.config()).unwrap();
        for text in [
            "# custom settings",
            "# external updater",
            "keep=42",
            "# keep this comment",
            "# width",
            "other = 'note'",
        ] {
            assert!(saved.contains(text), "{text}");
        }
        remove_fixture(&paths);
    }

    #[test]
    fn remind_later_and_invalid_versions_never_touch_disk() {
        let initial = "update = { skipped_version = 'v1.2.3', repo_owner = 'owner' } # inline\n";
        let paths = fixture("dismiss", initial);
        let ctrl = DiagController::new(AppConfig::load(&paths, false).unwrap(), paths.clone());
        assert_eq!(ctrl.skipped_update_version(), "1.2.3");
        assert_eq!(
            ctrl.skip_update_version("not semver"),
            SkipOutcome::InvalidVersion
        );
        assert!(!ctrl.dismissed_in_session());
        ctrl.dismiss_update_modal_for_session();
        assert!(ctrl.dismissed_in_session());
        assert_eq!(ctrl.skipped_update_version(), "1.2.3");
        assert_eq!(fs::read_to_string(paths.config()).unwrap(), initial);
        ctrl.clear_skipped_update_version().unwrap();
        let saved = fs::read_to_string(paths.config()).unwrap();
        assert!(saved.contains("# inline"));
        let reloaded = DiagController::new(AppConfig::load(&paths, false).unwrap(), paths.clone());
        assert!(!reloaded.dismissed_in_session());
        assert!(reloaded.skipped_update_version().is_empty());
        remove_fixture(&paths);
    }

    #[test]
    fn denied_writes_only_skip_in_memory_and_leave_damaged_settings_alone() {
        let paths = fixture("readonly", "[update]\nskipped_version='1.0.0'\n");
        let ctrl = DiagController::new(AppConfig::load(&paths, false).unwrap(), paths.clone());
        let original = fs::metadata(paths.config()).unwrap().permissions();
        let mut restricted = original.clone();
        restricted.set_readonly(true);
        fs::set_permissions(paths.config(), restricted).unwrap();
        let skip = ctrl.skip_update_version("v2.0.0");
        fs::set_permissions(paths.config(), original).unwrap();
        assert_eq!(skip, SkipOutcome::SessionOnlyReadOnly);
        assert!(ctrl.dismissed_in_session());
        assert_eq!(ctrl.skipped_update_version(), "2.0.0");
        assert_eq!(
            AppConfig::load(&paths, false)
                .unwrap()
                .update
                .skipped_version,
            "1.0.0"
        );

        fs::write(paths.config(), "!broken").unwrap();
        assert_eq!(
            ctrl.skip_update_version("2.1.0"),
            SkipOutcome::SessionOnlyReadOnly
        );
        assert!(ctrl.clear_skipped_update_version().is_err());
        assert!(ctrl.set_check_on_startup(false).is_err());
        assert!(ctrl.check_on_startup());
        assert_eq!(ctrl.skipped_update_version(), "2.1.0");
        assert_eq!(fs::read_to_string(paths.config()).unwrap(), "!broken");
        remove_fixture(&paths);
    }

    #[test]
    fn automatic_check_claimed_once_across_redraws_clones_and_controllers() {
        let mut cfg = AppConfig::default();
        // The test never contacts a live repository, even if the worker is delayed.
        cfg.update.repo_owner = "!".into();
        let make = |cfg: AppConfig| DiagController::new(cfg, PortablePaths::current().unwrap());
        cfg.update.enabled = false;
        assert!(
            make(cfg.clone())
                .start_startup_update_check_if_enabled()
                .unwrap()
                .is_none()
        );
        cfg.update.enabled = true;
        cfg.update.check_on_startup = false;
        assert!(
            make(cfg.clone())
                .start_startup_update_check_if_enabled()
                .unwrap()
                .is_none()
        );
        cfg.update.check_on_startup = true;
        let ctrl = make(cfg.clone());
        let task = ctrl
            .start_startup_update_check_if_enabled()
            .unwrap()
            .unwrap();
        assert!(
            ctrl.start_startup_update_check_if_enabled()
                .unwrap()
                .is_none()
        );
        assert!(
            ctrl.clone()
                .start_startup_update_check_if_enabled()
                .unwrap()
                .is_none()
        );
        assert!(
            make(cfg)
                .start_startup_update_check_if_enabled()
                .unwrap()
                .is_none()
        );
        assert!(task.events.try_recv().is_err());
        let duplicate = ctrl.check_for_updates(false).unwrap();
        assert!(duplicate.is_finished());
        assert!(matches!(
            duplicate.events.try_recv().unwrap(),
            DiagEvent::UpdateStatusChanged(s) if *s == UpdateState::Idle
        ));
        assert!(duplicate.events.is_empty());
        task.cancel();
        let result = task.events.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(result,DiagEvent::UpdateStatusChanged(s) if *s==UpdateState::Idle));
        task.join().unwrap();
    }

    #[test]
    fn disabling_during_startup_delay_prevents_the_network_check() {
        let paths = fixture("startup", "[update]\nrepo_owner='!'\n");
        let ctrl = DiagController::new(AppConfig::load(&paths, false).unwrap(), paths.clone());
        let task = ctrl
            .spawn_update_check(UpdateCheckTrigger::StartupAuto, Duration::from_secs(30))
            .unwrap();
        ctrl.clone().set_check_on_startup(false).unwrap();
        let result = task.events.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(result,DiagEvent::UpdateStatusChanged(s) if *s==UpdateState::Idle));
        task.join().unwrap();
        remove_fixture(&paths);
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
