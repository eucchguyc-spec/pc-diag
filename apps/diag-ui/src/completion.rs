//! Desktop-only completion notices. Native attention is independent of painting.
use crate::state::{Action, Page, State};
use diag_core::{DiagController, UiPreferences, should_show_completion_popup};
use diag_model::{NavTab, TestCompletionSummary};
use eframe::egui;
use std::sync::{Arc, Mutex};

mod dialog;
mod native;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Settings {
    pub popup: bool,
    pub flash: bool,
    pub sound: bool,
}

impl From<&UiPreferences> for Settings {
    fn from(prefs: &UiPreferences) -> Self {
        Self {
            popup: prefs.test_complete_popup,
            flash: prefs.test_complete_flash_taskbar,
            sound: prefs.test_complete_sound,
        }
    }
}

// eframe may suspend paints while minimized. Keep only a wake handle and
// a non-owning token here. Never hold the lock across a native or egui call.
struct Signal {
    settings: Settings,
    destination: Option<(egui::Context, native::Window)>,
    last_run: Option<u64>,
}

impl Signal {
    fn take_alert(
        &mut self,
        summary: &TestCompletionSummary,
    ) -> Option<(egui::Context, native::Window, Settings)> {
        if !should_show_completion_popup(summary, true, self.last_run) {
            return None;
        }
        self.last_run = Some(summary.run_id);
        let (ctx, window) = self.destination.clone()?;
        Some((ctx, window, self.settings))
    }
}

pub(crate) struct Panel {
    pub settings: Settings,
    signal: Arc<Mutex<Signal>>,
    last_notified_run_id: Option<u64>,
    pending: Option<TestCompletionSummary>,
}

impl Default for Panel {
    fn default() -> Self {
        Self::new(&UiPreferences::default())
    }
}

impl Panel {
    pub fn new(prefs: &UiPreferences) -> Self {
        let settings = Settings::from(prefs);
        Self {
            settings,
            signal: Arc::new(Mutex::new(Signal {
                settings,
                destination: None,
                last_run: None,
            })),
            last_notified_run_id: None,
            pending: None,
        }
    }

    pub fn attach(&self, controller: &mut DiagController) {
        let signal = self.signal.clone();
        controller.set_test_completion_listener(move |summary| {
            let alert = signal
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take_alert(summary);
            if let Some((ctx, window, settings)) = alert {
                window.alert(settings.flash, settings.sound, summary.verdict);
                ctx.request_repaint();
            }
        });
    }

    /// Wireless incidents have independent IDs. They cannot consume or
    /// suppress a simultaneous test completion or trigger a test sound.
    pub fn wireless_attention(&self) -> impl Fn() + Send + 'static {
        let signal = self.signal.clone();
        move || {
            let (destination, flash) = {
                let state = signal.lock().unwrap_or_else(|e| e.into_inner());
                (state.destination.clone(), state.settings.flash)
            };
            if let Some((ctx, window)) = destination {
                window.alert(
                    flash,
                    false,
                    diag_model::TestCompletionVerdict::CompletedWithWarnings,
                );
                ctx.request_repaint();
            }
        }
    }

    pub fn bind(&self, ctx: &egui::Context, frame: &eframe::Frame) {
        let window = native::Window::from_frame(frame);
        self.signal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .destination = Some((ctx.clone(), window));
    }

    pub fn sync(&self, prefs: &mut UiPreferences) -> bool {
        if Settings::from(&*prefs) == self.settings {
            return false;
        }
        self.signal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .settings = self.settings;
        prefs.test_complete_popup = self.settings.popup;
        prefs.test_complete_flash_taskbar = self.settings.flash;
        prefs.test_complete_sound = self.settings.sound;
        true
    }

    pub fn accept(&mut self, summary: TestCompletionSummary) {
        let show =
            should_show_completion_popup(&summary, self.settings.popup, self.last_notified_run_id);
        // A disabled/cancelled run is consumed too. Re-enabling must not replay it.
        self.last_notified_run_id = self.last_notified_run_id.max(Some(summary.run_id));
        if show {
            self.pending = Some(summary);
        }
    }

    pub fn visible(&self) -> bool {
        self.pending.is_some()
    }
}

fn page(tab: NavTab) -> Page {
    match tab {
        NavTab::Ram => Page::Ram,
        NavTab::AiGpu => Page::AiGpu,
        NavTab::Ping => Page::Wireless,
        NavTab::RmaClone => Page::Rma,
        NavTab::CpuDegradation => Page::CpuDiag,
        NavTab::GpuVram => Page::Gpu,
        NavTab::StorageScan | NavTab::StorageBenchmark => Page::Storage,
        NavTab::AutoTriage => Page::Overview,
    }
}

fn at_target(state: &State, tab: NavTab) -> bool {
    state.page == page(tab)
        && (tab != NavTab::Ping || state.wireless.on_ping())
        && (state.page != Page::Storage || state.bench_tab == (tab == NavTab::StorageBenchmark))
}

pub(crate) fn show(ctx: &egui::Context, state: &mut State) {
    let Some(summary) = state.completion.pending.as_ref() else {
        return;
    };
    let tab = summary.target_tab;
    let details = !at_target(state, tab);
    let Some(open) = dialog::show(
        ctx,
        state.lang,
        summary,
        &mut state.completion.settings.popup,
        details,
    ) else {
        return;
    };
    state.completion.pending = None;
    if open {
        if page(tab) == Page::Storage {
            state.bench_tab = tab == NavTab::StorageBenchmark;
        }
        if tab == NavTab::Ping {
            state.wireless.open_ping();
        }
        state.send(Action::Go(page(tab), None));
    }
    ctx.request_repaint();
}
