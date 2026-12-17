//! Cross-process locks used by sensor utilities. Never acquire these in unrelated code.
use std::{cell::Cell, marker::PhantomData, rc::Rc};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::SYNCHRONIZE,
        System::Threading::{
            CreateMutexExW, MUTEX_MODIFY_STATE, ReleaseMutex, WaitForSingleObject,
        },
    },
    core::{HSTRING, Owned},
};

const BUS_WAIT_MS: u32 = 80;
const ISA: u8 = 1;
const SMBUS: u8 = 2;
const PCI: u8 = 4;
thread_local! {
    // Bind the transport's precondition to actual mutex ownership on this
    // worker. Even a future decoder cannot bypass it via an early return.
    static HELD: Cell<u8> = const { Cell::new(0) };
}

pub(super) fn holds_required_locks(module: &str, operation: &str) -> bool {
    let required = match (module, operation) {
        ("LpcIO.bin", _) => ISA,
        ("SmbusI801.bin" | "SmbusPIIX4.bin", _) => ISA | SMBUS,
        ("RyzenSMU.bin", _) | ("AMDFamily17.bin", "ioctl_read_smn") => PCI,
        _ => 0,
    };
    HELD.get() & required == required
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::kernel_sensors) enum MutexError {
    Unavailable,
    MutexTimeout,
    Abandoned,
}

#[must_use]
pub(in crate::kernel_sensors) struct IsabusMutexGuard {
    handle: Owned<HANDLE>,
    bus: u8,
    // Only the acquiring thread may release a Win32 mutex.
    _thread_bound: PhantomData<Rc<()>>,
}

impl IsabusMutexGuard {
    pub(in crate::kernel_sensors) fn acquire() -> Result<Self, MutexError> {
        Self::lock(r"Global\Access_ISABUS.HTP.Method", ISA)
    }

    pub(in crate::kernel_sensors) fn smbus() -> Result<Self, MutexError> {
        Self::lock(r"Global\Access_SMBUS.HTP.Method", SMBUS)
    }

    pub(in crate::kernel_sensors) fn pci() -> Result<Self, MutexError> {
        Self::lock(r"Global\Access_PCI", PCI)
    }

    fn lock(name: &str, bus: u8) -> Result<Self, MutexError> {
        if HELD.get() & bus != 0 {
            return Err(MutexError::Unavailable);
        }
        let name = HSTRING::from(name);
        // SAFETY: valid terminated name. Open or create without initial ownership,
        // requesting only synchronization and release rights.
        let raw = unsafe { CreateMutexExW(None, &name, 0, SYNCHRONIZE.0 | MUTEX_MODIFY_STATE.0) }
            .map_err(|_| MutexError::Unavailable)?;
        // SAFETY: unique ownership of this successful open, including timeout paths.
        let handle = unsafe { Owned::new(raw) };
        // SAFETY: handle remains open until the wait returns.
        let wait = unsafe { WaitForSingleObject(*handle, BUS_WAIT_MS) };
        if wait == WAIT_TIMEOUT {
            return Err(MutexError::MutexTimeout);
        }
        if wait != WAIT_ABANDONED && wait != WAIT_OBJECT_0 {
            return Err(MutexError::Unavailable);
        }
        HELD.set(HELD.get() | bus);
        let guard = Self {
            handle,
            bus,
            _thread_bound: PhantomData,
        };
        if wait == WAIT_ABANDONED {
            // Windows transfers ownership on abandonment. Release but skip this
            // poll, as the previous owner may have left a partial transaction.
            return Err(MutexError::Abandoned);
        }
        Ok(guard)
    }
}

impl Drop for IsabusMutexGuard {
    fn drop(&mut self) {
        HELD.set(HELD.get() & !self.bus);
        // SAFETY: !Send guard constructed only on ownership. Owned closes next.
        let _ = unsafe { ReleaseMutex(*self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn same_named_bus_times_out_across_threads_then_recovers() {
        // Never interfere with the real hardware mutex during a test.
        let name = format!(r"Global\pc-diag.Test.ISA.{}", std::process::id());
        let owner = IsabusMutexGuard::lock(&name, ISA).unwrap();
        assert!(holds_required_locks("LpcIO.bin", "ioctl_find_bars"));
        assert!(!holds_required_locks("SmbusI801.bin", "ioctl_smbus_xfer"));
        {
            let _additional = IsabusMutexGuard::lock(&format!("{name}.SMBUS"), SMBUS).unwrap();
            assert!(holds_required_locks("SmbusI801.bin", "ioctl_smbus_xfer"));
        }
        let (tx, rx) = std::sync::mpsc::channel();
        thread::scope(|scope| {
            let waiter = scope.spawn(|| {
                assert!(!holds_required_locks("LpcIO.bin", "ioctl_find_bars"));
                let start = Instant::now();
                let error = IsabusMutexGuard::lock(&name, ISA).err();
                tx.send((error, start.elapsed())).unwrap();
            });
            let result = rx.recv_timeout(Duration::from_secs(5));
            drop(owner);
            waiter.join().unwrap();
            let (error, elapsed) = result.unwrap();
            assert_eq!(BUS_WAIT_MS, 80);
            assert_eq!(error, Some(MutexError::MutexTimeout));
            // The OS clock has a finite tick resolution.
            assert!(elapsed >= Duration::from_millis(50));
            assert!(!holds_required_locks("LpcIO.bin", "ioctl_find_bars"));
            scope
                .spawn(|| drop(IsabusMutexGuard::lock(&name, ISA).unwrap()))
                .join()
                .unwrap();
        });
    }
}
