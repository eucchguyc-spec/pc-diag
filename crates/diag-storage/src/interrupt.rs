//! Console interruption only requests a stop. The scanning thread owns all IO.
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};
use windows::core::BOOL;

static REQUESTED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_control(code: u32) -> BOOL {
    if matches!(code, CTRL_C_EVENT | CTRL_BREAK_EVENT) && ACTIVE.load(Ordering::Acquire) {
        REQUESTED.store(true, Ordering::Release);
        return BOOL(1);
    }
    BOOL(0)
}

/// A process may have only one active console scan.
pub struct ConsoleStop(());

impl ConsoleStop {
    pub fn install() -> io::Result<Self> {
        if ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        REQUESTED.store(false, Ordering::Release);
        // SAFETY: the handler has the Windows ABI, only touches static atomics
        // and cannot unwind, even after registration has been removed.
        if let Err(e) = unsafe { SetConsoleCtrlHandler(Some(on_control), true) } {
            ACTIVE.store(false, Ordering::Release);
            return Err(e.into());
        }
        Ok(Self(()))
    }

    pub fn flag(&self) -> &AtomicBool {
        &REQUESTED
    }

    pub fn requested(&self) -> bool {
        REQUESTED.load(Ordering::Acquire)
    }
}

impl Drop for ConsoleStop {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release);
        // SAFETY: unregister the same static function pointer once per installation.
        let _ = unsafe { SetConsoleCtrlHandler(Some(on_control), false) };
    }
}
