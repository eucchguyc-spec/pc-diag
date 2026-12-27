//! Keep the eframe borrow on the UI thread. Workers receive only a checked
//! token and can notify immediately even when drawing is suspended.
use diag_model::TestCompletionVerdict;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Window {
    #[cfg(windows)]
    native: Option<diag_core::completion_alert::AlertWindow>,
}

impl Window {
    pub(crate) fn from_frame(frame: &eframe::Frame) -> Self {
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let native = frame.window_handle().ok().and_then(|handle| {
                let RawWindowHandle::Win32(win) = handle.as_raw() else {
                    return None;
                };
                diag_core::completion_alert::AlertWindow::capture(win.hwnd)
            });
            Self { native }
        }
        #[cfg(not(windows))]
        {
            let _ = frame;
            Self::default()
        }
    }

    pub(crate) fn alert(self, flash: bool, sound: bool, verdict: TestCompletionVerdict) {
        #[cfg(windows)]
        if let Some(window) = self.native {
            window.alert(flash, sound, verdict);
        }
        #[cfg(not(windows))]
        let _ = (flash, sound, verdict);
    }
}

#[cfg(all(windows, test))]
#[test]
fn missing_native_handle_is_inert_and_worker_safe() {
    fn require_worker_token<T: Send + Sync + Copy>() {}
    require_worker_token::<Window>();
    let window = Window::from_frame(&eframe::Frame::_new_kittest());
    assert!(window.native.is_none());
    window.alert(true, false, TestCompletionVerdict::Passed);
}
