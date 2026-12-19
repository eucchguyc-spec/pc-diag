//! GUI-only startup checks and update preferences. CLI jobs never use this path.
use super::*;
use crate::updates::SettingNotice;
use diag_core::SkipOutcome;
use diag_model::UpdateState;
use std::thread::{self, JoinHandle};

pub(super) enum Startup {
    Off,
    AfterFirstFrame,
    Checking(TaskHandle),
    Superseded(TaskHandle),
}

impl Startup {
    pub(super) fn new(enabled: bool) -> Self {
        if enabled {
            Self::AfterFirstFrame
        } else {
            Self::Off
        }
    }
    pub(super) fn pending(&self) -> bool {
        !matches!(self, Self::Off)
    }

    pub(super) fn cancel(&mut self) {
        match std::mem::replace(self, Self::Off) {
            Self::Checking(job) | Self::Superseded(job) => {
                job.cancel();
                *self = Self::Superseded(job);
            }
            _ => {}
        }
    }

    fn poll(&mut self, ctx: &egui::Context, controller: &DiagController) -> Option<UpdateState> {
        match self {
            Self::Off => return None,
            Self::AfterFirstFrame => {
                if ctx.cumulative_frame_nr() == 0 {
                    ctx.request_repaint();
                    return None;
                }
                *self = match controller.start_startup_update_check_if_enabled() {
                    Ok(Some(job)) => Self::Checking(job),
                    _ => Self::Off,
                };
                return None;
            }
            Self::Checking(t) | Self::Superseded(t) if !t.is_finished() => return None,
            _ => {}
        }
        // Only finished handles reach Drop. A cancelled result must never
        // replace the manual panel, including when it closed in the meantime.
        let Self::Checking(task) = std::mem::replace(self, Self::Off) else {
            return None;
        };
        task.events
            .try_iter()
            .filter_map(|event| match event {
                DiagEvent::UpdateStatusChanged(state) => Some(*state),
                _ => None,
            })
            .last()
    }
}

pub(super) type Saving = JoinHandle<io::Result<Option<SkipOutcome>>>;

#[cfg(test)]
mod tests;

impl Desktop {
    pub(super) fn hardware_test_active(&self) -> bool {
        self.state
            .snapshot
            .as_deref()
            .and_then(|s| s.storage.as_ref())
            .is_some_and(|drives| {
                drives.iter().any(|d| {
                    d.self_test
                        .as_ref()
                        .is_some_and(|record| record.in_progress)
                })
            })
    }

    fn prompt_busy(&self) -> bool {
        self.state.busy()
            || self.active.is_some()
            || self.hardware_test_active()
            || self.picker.is_some()
            || self.state.picker.is_some()
            || self.state.gallery.visible
            || self.state.sensors.importing
            || self.state.sensors.consent.is_some()
            || self.state.sensors.review.is_some()
            || self.state.navigation.visible()
            || self.lookup.visible()
            || self.state.stopping
            || self.state.paused
    }

    pub(super) fn poll_startup(&mut self, ctx: &egui::Context) {
        if let Some(status) = self.startup.poll(ctx, &self.controller) {
            // Decide once, before poll() retires a possibly finished job.
            // Badge-only offers are never re-opened when the job goes idle.
            let busy = self.prompt_busy()
                || egui::Popup::is_any_open(ctx)
                || ctx.input(|input| input.viewport().minimized == Some(true));
            if !self.closing && !self.restart_pending && self.controller.check_on_startup() {
                self.state.updates.accept_startup(
                    status,
                    busy,
                    self.controller.dismissed_in_session(),
                );
            }
        }
    }

    pub(super) fn save_update_preference(&mut self, intent: Intent) {
        if self.update_setting.is_some() {
            return;
        }
        let panel = &mut self.state.updates;
        let version = match intent {
            Intent::Skip => {
                let Some(offer) = panel.candidate() else {
                    return;
                };
                Some(offer.version.clone())
            }
            Intent::ResetSkip | Intent::SetStartup(_) if self.allow_save => None,
            _ => return,
        };
        let ctrl = self.controller.clone();
        let save = thread::Builder::new()
            .name("diag-update-setting".into())
            .spawn(move || {
                if let Some(version) = version {
                    return Ok(Some(ctrl.skip_update_version(&version)));
                }
                match intent {
                    Intent::ResetSkip => ctrl.clear_skipped_update_version()?,
                    Intent::SetStartup(enabled) => ctrl.set_check_on_startup(enabled)?,
                    _ => unreachable!(),
                }
                Ok(None)
            });
        match save {
            Ok(t) => {
                panel.saving = true;
                panel.notice = None;
                self.update_setting = Some(t);
            }
            Err(_) => panel.notice = Some(SettingNotice::Failed),
        }
    }

    pub(super) fn poll_update_preference(&mut self) {
        if !self
            .update_setting
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            return;
        }
        let Some(job) = self.update_setting.take() else {
            return;
        };
        let panel = &mut self.state.updates;
        panel.saving = false;
        panel.skipped_version = self.controller.skipped_update_version();
        panel.check_on_startup = self.controller.check_on_startup();
        match job.join() {
            Ok(Ok(Some(result @ (SkipOutcome::Persisted | SkipOutcome::SessionOnlyReadOnly)))) => {
                panel.accept(UpdateState::Skipped {
                    version: panel.skipped_version.clone(),
                });
                if result == SkipOutcome::SessionOnlyReadOnly {
                    panel.notice = Some(SettingNotice::SessionOnly);
                } else {
                    panel.visible = false;
                }
            }
            Ok(Ok(None)) => {
                if panel.preference_saved() {
                    self.request_update(Intent::Check)
                }
            }
            _ => panel.notice = Some(SettingNotice::Failed),
        }
    }
}
