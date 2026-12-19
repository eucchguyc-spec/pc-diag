//! Offline inspection, preference writes and user-initiated Windows consent
//! run separately from both the sensor worker and the drawing thread.
use super::*;
use crate::sensors::Consent;
use diag_model::{ModuleTrust, PawnioAdvisory, PawnioModuleInfo, PawnioStatus};
use std::thread::{self, JoinHandle};

pub(super) struct Inventory {
    status: PawnioStatus,
    advisory: PawnioAdvisory,
    imported: Option<Vec<PawnioModuleInfo>>,
}

pub(super) type Worker = JoinHandle<Result<Option<Inventory>, String>>;

const SETUP_NO_DRIVER: &str = "PawnIO:SetupClosedWithoutDriver";

// Closing the interactive installer without installing can also yield a
// successful process exit. Do not opt in or redisplay setup on that basis.
fn verify_setup_exit(status: PawnioStatus) -> io::Result<()> {
    if matches!(
        status,
        PawnioStatus::BundledInstallerReady | PawnioStatus::MissingPawnIoDriver
    ) {
        return Err(io::Error::new(io::ErrorKind::NotFound, SETUP_NO_DRIVER));
    }
    // Let the normal retry surface any trust, permission or module issues.
    Ok(())
}

fn cancelled(l: Lang, action: Consent, error: &io::Error) -> Option<&'static str> {
    if error.kind() != io::ErrorKind::Interrupted
        && !matches!(error.raw_os_error(), Some(1223 | 1602))
    {
        return None;
    }
    Some(match action {
        Consent::Install if error.to_string() == "PawnIO:ConsentCancelled" => l.t(
            "已取消 PawnIO 安裝授權",
            "PawnIO installation consent cancelled",
        ),
        Consent::Install => l.t("已取消 PawnIO 安裝", "PawnIO installation cancelled"),
        Consent::Elevate => l.t("已取消以管理員身分重開", "Administrator restart cancelled"),
    })
}

// A later click replaces any queued (not yet started) preference change.
// Only one writer may run at once. A slow earlier save can never win.
#[derive(Default)]
pub(super) struct Preference {
    queued: Option<bool>,
    writing: Option<JoinHandle<io::Result<()>>>,
}

impl Preference {
    pub(super) fn busy(&self) -> bool {
        self.queued.is_some() || self.writing.is_some()
    }

    fn poll(&mut self, ctrl: &DiagController, panel: &mut crate::sensors::Panel) {
        if self.writing.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(job) = self.writing.take()
        {
            panel.session_only = !matches!(job.join(), Ok(Ok(())));
        }
        if self.writing.is_none()
            && let Some(enabled) = self.queued.take()
        {
            let ctrl = ctrl.clone();
            match thread::Builder::new()
                .name("pawnio-preference".into())
                .spawn(move || ctrl.save_pawnio_auto_enable(enabled))
            {
                Ok(job) => self.writing = Some(job),
                Err(_) => panel.session_only = true,
            }
        }
    }
}

fn import_failure(l: Lang, error: diag_core::ModuleImportError) -> String {
    match error {
        diag_core::ModuleImportError::ReadOnlyLocation => l
            .t(
                "程式資料夾唯讀，請將 pc-diag 移到可寫入的位置再匯入。",
                "Read-only location. Move pc-diag to a writable folder and retry.",
            )
            .to_owned(),
        e => format!("{} · {e}", l.t("模組匯入失敗", "Module import failed")),
    }
}

impl Desktop {
    fn clear_consent_feedback(&mut self) {
        // Another job may have taken over the status area since the last
        // attempt. Clear only a notice that still belongs to this dialog.
        if let Some(previous) = self.state.sensors.consent_feedback.take() {
            if self.state.status == previous {
                self.state.status.clear();
            }
            if self.state.error.as_ref() == Some(&previous) {
                self.state.error = None;
            }
        }
    }

    fn remember_pawnio(&mut self, enabled: bool) {
        self.state.sensors.auto_enable = enabled;
        if self.allow_save {
            self.pawnio_setting.queued = Some(enabled);
        } else {
            self.state.sensors.session_only = true;
        }
    }

    pub(super) fn start_pawnio_on_launch(&mut self) -> io::Result<()> {
        let p = &mut self.state.sensors;
        if self.allow_save
            && !self.closing
            && p.auto_enable
            && p.can_toggle()
            && p.status == PawnioStatus::Disabled
            && self.controller.request_pawnio_startup()?
        {
            p.starting = true;
            p.pending = Some(true);
        }
        Ok(())
    }

    pub(super) fn toggle_pawnio(&mut self, enabled: bool, manual: bool) -> io::Result<()> {
        let p = &mut self.state.sensors;
        if !p.can_toggle()
            || self.closing
            || self.restart_pending
            || self.elevated_launched
            || (enabled && p.status.is_active())
        {
            return Ok(());
        }
        self.controller.request_pawnio_enabled(enabled)?;
        p.pending = Some(enabled);
        if !enabled {
            p.clear(&mut self.state.snapshot);
            self.state.monitor.invalidate(PawnioStatus::Disabled);
        }
        self.clear_consent_feedback();
        if manual {
            self.remember_pawnio(enabled);
        }
        Ok(())
    }

    pub(super) fn ask_pawnio_consent(&mut self, action: Consent) -> io::Result<()> {
        if !self.can_install()
            || self.state.updates.installing()
            || self.restart_pending
            || self.elevated_launched
            || !self.state.sensors.can_toggle()
            || self.state.sensors.status.is_active()
        {
            return Ok(());
        }
        match (action, self.state.sensors.display_status()) {
            (Consent::Install, PawnioStatus::BundledInstallerReady) => {}
            (Consent::Elevate, PawnioStatus::RequiresElevation) if !self.state.admin => {}
            _ => return Ok(()),
        }
        if cfg!(test) || diag_core::security::automated() {
            return Err(io::Error::other("PawnIO:NonInteractive"));
        }
        let base = self.controller.paths().base().to_owned();
        let job =
            thread::Builder::new()
                .name("pawnio-consent".into())
                .spawn(move || match action {
                    Consent::Install => {
                        diag_core::run_pawnio_installer(&base)?;
                        verify_setup_exit(diag_core::inspect_pawnio(&base))
                    }
                    Consent::Elevate => {
                        diag_core::security::relaunch_elevated(&["--enable-pawnio-once".into()])
                    }
                })?;
        self.pawnio_consent = Some(job);
        self.clear_consent_feedback();
        self.state.sensors.consent = Some(action);
        Ok(())
    }

    fn finish_pawnio_consent(&mut self, result: io::Result<()>) {
        let Some(action) = self.state.sensors.consent.take() else {
            return;
        };
        if self.closing || self.restart_pending || self.state.updates.installing() {
            return;
        }
        self.clear_consent_feedback();
        match result {
            Err(e) => {
                let l = self.state.lang;
                let closed = action == Consent::Install && e.to_string() == SETUP_NO_DRIVER;
                let notice = if closed {
                    Some(l.t(
                        "安裝視窗已關閉，未偵測到 PawnIO。可按感測器開關重新檢查。",
                        "Setup closed. PawnIO was not detected. Use the sensor switch to check again."
                    ))
                } else {
                    cancelled(l, action, &e)
                };
                if let Some(message) = notice {
                    self.state.sensors.dismiss_setup();
                    self.state.sensors.consent_feedback = Some(message.into());
                    self.state.status = message.to_owned();
                    return;
                }
                let what = match action {
                    Consent::Install if e.kind() == io::ErrorKind::InvalidData => {
                        self.state.sensors.discovered = Some(PawnioStatus::SignatureOrTrustError {
                            reason: e.to_string(),
                        });
                        l.t(
                            "PawnIO 安裝檔驗證失敗",
                            "PawnIO installer verification failed",
                        )
                    }
                    Consent::Install => l.t("PawnIO 安裝失敗", "PawnIO installation failed"),
                    Consent::Elevate => l.t(
                        "未以系統管理員身分重開",
                        "Administrator restart did not complete",
                    ),
                };
                let message = format!("{what} · {e}");
                self.state.sensors.consent_feedback = Some(message.clone());
                self.state.error = Some(message);
            }
            Ok(()) if action == Consent::Install => {
                // Re-enter the normal verified discovery path even when Setup
                // returned success. Only a real open can turn the switch on.
                self.remember_pawnio(true);
                self.state.send(Action::RetryPawnio);
            }
            Ok(()) => self.elevated_launched = true,
        }
    }

    pub(super) fn start_pawnio_files(&mut self, import: bool) -> io::Result<()> {
        let p = &mut self.state.sensors;
        if self.pawnio_files.is_some()
            || self.pawnio_consent.is_some()
            || self.closing
            || self.state.updates.installing()
            || self.restart_pending
            || p.pending.is_some()
            || p.status.is_active()
            || p.review.is_some()
            || (import && !p.can_import())
        {
            return Ok(());
        }
        let base = self.controller.paths().base().to_owned();
        let l = self.state.lang;
        self.pawnio_files = Some(thread::Builder::new().name("pawnio-files".into()).spawn(
            move || {
                let imported = if import {
                    let Some(zip) = diag_core::pick_pawnio_zip().map_err(|e| e.to_string())? else {
                        return Ok(None);
                    };
                    let report = diag_core::import_pawnio_modules_zip(&zip, &base)
                        .map_err(|e| import_failure(l, e))?;
                    Some(report.modules)
                } else {
                    None
                };
                Ok(Some(Inventory {
                    status: diag_core::inspect_pawnio(&base),
                    advisory: diag_core::pawnio_advisory(),
                    imported,
                }))
            },
        )?);
        p.importing = import;
        p.checking = !import;
        Ok(())
    }

    pub(super) fn poll_pawnio(&mut self) {
        let panel = &mut self.state.sensors;
        if panel.status != PawnioStatus::Disabled && panel.discovered.is_none() {
            panel.advisory = self.controller.pawnio_advisory();
        }
        self.pawnio_setting.poll(&self.controller, panel);
        if self
            .pawnio_consent
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(job) = self.pawnio_consent.take()
        {
            let result = job
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("PawnIO:ConsentWorkerFailed")));
            self.finish_pawnio_consent(result);
        }
        if self
            .pawnio_files
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(job) = self.pawnio_files.take()
        {
            self.state.sensors.importing = false;
            self.state.sensors.checking = false;
            match job.join() {
                Ok(Ok(Some(files))) => self.accept_pawnio_files(files),
                Ok(Ok(None)) => {} // Native dialog cancelled.
                Ok(Err(error)) => self.state.error = Some(error),
                Err(_) => self.state.error = Some("PawnIO:InventoryFailed".into()),
            }
        }
    }

    fn accept_pawnio_files(&mut self, files: Inventory) {
        let s = &mut self.state;
        let p = &mut s.sensors;
        if self.closing
            || self.restart_pending
            || s.updates.installing()
            || p.status.is_active()
            || p.pending.is_some()
        {
            return;
        }
        let ready = matches!(
            files.status,
            PawnioStatus::ReadySystem { .. } | PawnioStatus::ReadyPortableLocal { .. }
        ) || (!p.strict
            && matches!(files.status, PawnioStatus::UnlistedModules { .. }));
        p.advisory = files.advisory;
        // Passive navigation must not resurrect a disabled installer prompt.
        // A manual switch attempt can always bring the instructions back.
        let allow_prompt = files.status != PawnioStatus::BundledInstallerReady
            || p.show_setup
            || (p.auto_enable && p.auto_prompt && !p.installer_dismissed);
        p.show_setup = allow_prompt
            && crate::sensors::Panel::needs_setup(&files.status)
            && (matches!(s.page, Page::Sensors | Page::Platform)
                || p.show_setup
                || files.imported.is_some());
        p.discovered = Some(files.status);
        let Some(imported) = files.imported else {
            return;
        };
        let count = imported.len();
        let unknown: Vec<_> = imported
            .into_iter()
            .filter(|m| m.trust == ModuleTrust::UnlistedVersion)
            .collect();
        let summary = format!(
            "PawnIO.Modules  ·  OfficialVerified {}  ·  CustomModule {}",
            count - unknown.len(),
            unknown.len()
        );
        if s.job.is_none() {
            s.status = summary.clone();
        }
        if ready && count > 0 && p.awaiting_modules() && p.can_toggle() {
            s.send(Action::RetryPawnio);
        } else if !unknown.is_empty() || p.unlisted().is_some() {
            // Include other custom modules already on disk in the review.
            p.review_summary = Some(summary);
            p.review = Some(p.unlisted().map_or(unknown, <[_]>::to_vec));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> Desktop {
        let mut app = Desktop::new(
            PortablePaths::current().unwrap(),
            AppConfig::default(),
            false,
            UiPreferences::default(),
            None,
        );
        app.state.actions.clear();
        app.state.page = Page::Sensors;
        app
    }

    fn module(trust: ModuleTrust) -> PawnioModuleInfo {
        PawnioModuleInfo {
            name: "IntelMSR.bin".into(),
            sha256: "a".repeat(64),
            trust,
        }
    }

    fn missing() -> PawnioStatus {
        PawnioStatus::SystemDriverReadyMissingModules {
            missing_modules: vec!["IntelMSR.bin".into()],
        }
    }

    fn ready() -> Inventory {
        Inventory {
            status: PawnioStatus::ReadySystem {
                version: "2.2.0".into(),
                modules_loaded: 6,
                modules_total: 6,
            },
            advisory: Default::default(),
            imported: Some(vec![module(ModuleTrust::OfficialVerified)]),
        }
    }

    #[test]
    fn only_an_opted_in_known_import_can_resume_activation() {
        let mut app = app();
        app.accept_pawnio_files(Inventory {
            status: missing(),
            advisory: Default::default(),
            imported: None,
        });
        assert!(app.state.sensors.show_setup && app.state.sensors.can_import());
        assert_eq!(app.state.sensors.safe_status(), PawnioStatus::Disabled);
        app.accept_pawnio_files(ready());
        assert!(app.state.actions.is_empty());
        assert!(app.state.status.contains("OfficialVerified 1"));
        assert!(app.state.status.contains("CustomModule 0"));
        assert!(
            app.state
                .sensors
                .label(Lang::Zh)
                .0
                .contains("系統版 PawnIO (v2.2.0)")
        );
        assert_eq!(app.state.sensors.safe_status(), PawnioStatus::Disabled);
        app.event(DiagEvent::KernelSensorStatusChanged(missing()));
        app.accept_pawnio_files(ready());
        assert!(matches!(
            app.state.actions.as_slice(),
            [Action::RetryPawnio]
        ));
        app.state.actions.clear();
        app.closing = true;
        app.accept_pawnio_files(ready());
        assert!(app.state.actions.is_empty());
    }

    #[test]
    fn custom_module_can_resume_unless_strict_and_advisory_never_blocks() {
        let mut app = app();
        app.event(DiagEvent::KernelSensorStatusChanged(missing()));
        let files = vec![module(ModuleTrust::UnlistedVersion)];
        let custom = || Inventory {
            status: PawnioStatus::UnlistedModules {
                modules: files.clone(),
            },
            advisory: PawnioAdvisory {
                detected_anti_cheats: vec!["vgk".into()],
                ..Default::default()
            },
            imported: Some(files.clone()),
        };
        app.state.sensors.strict = true;
        app.accept_pawnio_files(custom());
        assert_eq!(app.state.sensors.review.as_ref(), Some(&files));
        assert!(app.state.status.contains("CustomModule 1"));
        assert!(app.state.actions.is_empty());
        app.event(DiagEvent::KernelSensorStatusChanged(missing()));
        app.state.sensors.strict = false;
        app.accept_pawnio_files(custom());
        assert!(app.state.sensors.review.is_none());
        assert!(app.state.sensors.can_toggle());
        assert!(matches!(
            app.state.actions.as_slice(),
            [Action::RetryPawnio]
        ));
    }

    #[test]
    fn installer_never_starts_on_launch_or_retries_after_cancel() {
        let mut app = app();
        for (enabled, prompt) in [(false, false), (true, false), (false, true), (true, true)] {
            app.state.sensors.starting = true;
            app.state.sensors.auto_enable = enabled;
            app.state.sensors.auto_prompt = prompt;
            app.event(DiagEvent::KernelSensorStatusChanged(
                PawnioStatus::BundledInstallerReady,
            ));
            assert_eq!(app.state.sensors.show_setup, enabled && prompt);
            assert!(app.state.actions.is_empty() && app.pawnio_consent.is_none());
        }
        app.state.job = Some(Job::Snapshot);
        app.dispatch(Action::InstallPawnio).unwrap();
        assert!(app.pawnio_consent.is_none());
        app.state.job = None;
        app.state.sensors.consent = Some(Consent::Install);
        app.finish_pawnio_consent(Err(io::ErrorKind::Interrupted.into()));
        assert!(app.state.error.is_none() && app.state.actions.is_empty());
        assert!(!app.state.sensors.show_setup && app.pawnio_setting.queued.is_none());
        assert_eq!(
            app.state.status,
            app.state
                .lang
                .t("已取消 PawnIO 安裝", "PawnIO installation cancelled")
        );
        app.state.sensors.consent = Some(Consent::Install);
        app.finish_pawnio_consent(Ok(()));
        assert!(app.state.status.is_empty());
        assert_eq!(
            app.state.sensors.status,
            PawnioStatus::BundledInstallerReady
        );
        assert!(matches!(app.state.actions.pop(), Some(Action::RetryPawnio)));
        assert_eq!(app.pawnio_setting.queued, Some(true));
        app.closing = true;
        app.state.sensors.consent = Some(Consent::Install);
        app.finish_pawnio_consent(Ok(()));
        assert!(app.state.actions.is_empty());
    }

    #[test]
    fn closed_or_cancelled_setup_stays_quiet_until_an_explicit_retry() {
        for outcome in [
            verify_setup_exit(PawnioStatus::BundledInstallerReady),
            verify_setup_exit(PawnioStatus::MissingPawnIoDriver),
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "PawnIO:ConsentCancelled",
            )),
            Err(io::Error::from_raw_os_error(1602)),
        ] {
            let mut app = app();
            app.state.sensors.consent = Some(Consent::Install);
            app.state.sensors.discovered = Some(PawnioStatus::BundledInstallerReady);
            app.state.sensors.show_setup = true;
            app.finish_pawnio_consent(outcome);
            assert!(app.state.error.is_none() && !app.state.status.is_empty());
            assert!(app.state.actions.is_empty() && app.pawnio_setting.queued.is_none());
            app.accept_pawnio_files(Inventory {
                status: PawnioStatus::BundledInstallerReady,
                advisory: Default::default(),
                imported: None,
            });
            assert!(app.state.sensors.can_toggle() && !app.state.sensors.show_setup);
            app.state.sensors.pending = Some(true);
            app.event(DiagEvent::KernelSensorStatusChanged(
                PawnioStatus::BundledInstallerReady,
            ));
            assert!(app.state.sensors.show_setup && app.pawnio_consent.is_none());
        }
        assert!(verify_setup_exit(ready().status).is_ok());
        assert!(verify_setup_exit(missing()).is_ok());
    }

    #[test]
    fn setup_trust_failure_is_an_error_and_never_queues_activation() {
        let mut app = app();
        app.state.sensors.consent = Some(Consent::Install);
        app.finish_pawnio_consent(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "InstallerSHA256Mismatch",
        )));
        assert!(
            app.state
                .error
                .as_deref()
                .unwrap()
                .contains("InstallerSHA256Mismatch")
        );
        assert!(matches!(
            app.state.sensors.display_status(),
            PawnioStatus::SignatureOrTrustError { .. }
        ));
        assert!(app.pawnio_setting.queued.is_none() && app.state.actions.is_empty());
    }

    #[test]
    fn disabled_installer_prompt_stays_quiet_until_manual_request() {
        let mut app = app();
        app.state.sensors.auto_prompt = false;
        app.accept_pawnio_files(Inventory {
            status: PawnioStatus::BundledInstallerReady,
            advisory: Default::default(),
            imported: None,
        });
        assert!(!app.state.sensors.show_setup && app.state.actions.is_empty());
        app.state.sensors.pending = Some(true);
        app.event(DiagEvent::KernelSensorStatusChanged(
            PawnioStatus::BundledInstallerReady,
        ));
        assert!(app.state.sensors.show_setup && app.pawnio_consent.is_none());
    }

    #[test]
    fn elevated_restart_waits_for_consent_and_never_marks_update_restart() {
        let mut app = app();
        app.event(DiagEvent::KernelSensorStatusChanged(
            PawnioStatus::RequiresElevation,
        ));
        app.state.sensors.consent = Some(Consent::Elevate);
        app.finish_pawnio_consent(Err(io::ErrorKind::PermissionDenied.into()));
        assert!(!app.elevated_launched && !app.closing);
        app.state.sensors.consent = Some(Consent::Elevate);
        app.finish_pawnio_consent(Ok(()));
        assert!(app.elevated_launched && !app.restart_pending);
    }

    #[test]
    fn manual_choice_coalesces_and_persistence_error_is_session_only() {
        let mut app = app();
        app.remember_pawnio(false);
        app.remember_pawnio(true);
        app.remember_pawnio(false);
        assert_eq!(app.pawnio_setting.queued.take(), Some(false));
        assert!(!app.state.sensors.auto_enable);
        app.pawnio_setting.writing =
            Some(thread::spawn(
                || Err(io::ErrorKind::PermissionDenied.into()),
            ));
        let start = Instant::now();
        while app.pawnio_setting.busy() {
            app.poll_pawnio();
            assert!(start.elapsed() < Duration::from_secs(3));
            thread::sleep(Duration::from_millis(1));
        }
        assert!(!app.state.sensors.auto_enable && app.state.sensors.session_only);
        assert!(app.state.actions.is_empty());
    }
}
