//! Best-effort notification of a desktop window, callable from a test worker.
//! No activation, window ownership transfer or changes to system settings.
use diag_model::TestCompletionVerdict;
use std::num::NonZeroIsize;
use windows::Win32::{
    Foundation::HWND,
    System::Diagnostics::Debug::MessageBeep,
    UI::WindowsAndMessaging::{
        FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx, GetForegroundWindow,
        GetWindowThreadProcessId, IsIconic, MB_ICONEXCLAMATION, MB_OK, MESSAGEBOX_STYLE,
    },
};

/// A non-owning token, with the creating thread retained to reject stale HWNDs.
#[derive(Clone, Copy, Debug)]
pub struct AlertWindow {
    id: NonZeroIsize,
    thread: u32,
}

fn owner_thread(hwnd: HWND) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: USER32 validates the opaque HWND, and pid is writable for the call.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (thread != 0 && pid == std::process::id()).then_some(thread)
}

fn alert_plan(
    verdict: TestCompletionVerdict,
    flash: bool,
    sound: bool,
    background: bool,
) -> (bool, Option<MESSAGEBOX_STYLE>) {
    use TestCompletionVerdict::*;
    let tone = match verdict {
        CancelledByUser => return (false, None),
        Failed | AbortedByGuard => MB_ICONEXCLAMATION,
        Passed | CompletedWithWarnings => MB_OK,
    };
    (flash && background, sound.then_some(tone))
}

impl AlertWindow {
    pub fn capture(id: NonZeroIsize) -> Option<Self> {
        let thread = owner_thread(HWND(id.get() as *mut _))?;
        Some(Self { id, thread })
    }

    pub fn alert(self, flash: bool, sound: bool, verdict: TestCompletionVerdict) {
        if !flash && !sound {
            return;
        }
        let hwnd = HWND(self.id.get() as *mut _);
        if owner_thread(hwnd) != Some(self.thread) {
            return;
        }
        // SAFETY: these queries borrow an opaque handle. Check at completion,
        // not at launch: a minimized app may not have redrawn since the test began.
        let background = unsafe { IsIconic(hwnd).as_bool() || GetForegroundWindow() != hwnd };
        let (attention, tone) = alert_plan(verdict, flash, sound, background);
        if attention {
            let info = FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd,
                dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
                uCount: u32::MAX,
                dwTimeout: 0,
            };
            // SAFETY: info remains live for the synchronous call. Windows stops
            // the timer on foreground activation even without another UI tick.
            let _ = unsafe { FlashWindowEx(&info) };
        }
        if let Some(tone) = tone {
            // SAFETY: only standard system sound identifiers, no pointers.
            let _ = unsafe { MessageBeep(tone) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TestCompletionVerdict::*;

    #[test]
    fn attention_requires_background_and_sound_uses_the_requested_verdict() {
        for (verdict, tone) in [
            (Passed, MB_OK),
            (CompletedWithWarnings, MB_OK),
            (Failed, MB_ICONEXCLAMATION),
            (AbortedByGuard, MB_ICONEXCLAMATION),
        ] {
            for flash in [false, true] {
                for sound in [false, true] {
                    for background in [false, true] {
                        assert_eq!(
                            alert_plan(verdict, flash, sound, background),
                            (flash && background, sound.then_some(tone))
                        );
                    }
                }
            }
        }
        assert_eq!(alert_plan(CancelledByUser, true, true, true), (false, None));
    }
}
