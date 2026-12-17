//! A CPU diagnostic must not overlap an FPS recording or a physical disk job.
//! Publish membership before testing the opposing group. Concurrent arrivals can
//! both be refused, but cannot both enter: the first to check successfully still
//! holds its published handle when the other side checks. No ownership, wait,
//! polling or on-disk lock file. Process exit releases the kernel references.
use std::{
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError, SetLastError,
        },
        System::Threading::{CreateMutexW, MUTEX_MODIFY_STATE, OpenMutexW},
    },
    core::{HSTRING, Owned},
};

#[derive(Debug)]
pub(crate) struct HeavyLease {
    _reservation: OwnedHandle,
}

const NAME: &str = r"Global\pc-diag.Heavy";

fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "CpuDiag:HeavyTaskBusy")
}

impl HeavyLease {
    pub(crate) fn cpu() -> io::Result<Self> {
        Self::acquire(NAME, true)
    }
    pub(crate) fn shared() -> io::Result<Self> {
        Self::acquire(NAME, false)
    }

    fn acquire(base: &str, exclusive: bool) -> io::Result<Self> {
        let cpu = HSTRING::from(format!("{base}.Cpu"));
        let jobs = HSTRING::from(format!("{base}.Other"));
        let (name, other) = if exclusive {
            (&cpu, &jobs)
        } else {
            (&jobs, &cpu)
        };
        // SAFETY: live NUL-terminated names. Capture last error immediately;
        // a successful create can also mean an existing reservation was opened.
        let (raw, status) = unsafe {
            SetLastError(ERROR_SUCCESS);
            let raw = CreateMutexW(None, false, name);
            (raw, GetLastError())
        };
        let raw = raw.map_err(io::Error::other)?;
        // SAFETY: fresh, non-inheritable, unowned handle, closed exactly once.
        let reservation = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        if exclusive && status == ERROR_ALREADY_EXISTS {
            return Err(busy());
        }
        // SAFETY: this only tests existence. Do not take or release ownership.
        match unsafe { OpenMutexW(MUTEX_MODIFY_STATE, false, other) } {
            Ok(other) => {
                // SAFETY: transfer the returned handle into a local RAII guard.
                let _other = unsafe { Owned::new(other) };
                Err(busy())
            }
            Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(Self {
                _reservation: reservation,
            }),
            // Access denied does not establish absence.
            Err(e) => Err(io::Error::other(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn other_jobs_share_but_cpu_is_exclusive_and_raii_releases() {
        let name = format!(r"Global\pc-diag.Test.Heavy.{}", std::process::id());
        let reserve = |cpu| HeavyLease::acquire(&name, cpu);
        let a = reserve(false).unwrap();
        let b = reserve(false).unwrap();
        assert_eq!(reserve(true).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        drop(a);
        assert!(reserve(true).is_err());
        drop(b);
        let cpu = reserve(true).unwrap();
        assert!(reserve(true).is_err());
        assert!(reserve(false).is_err());
        std::thread::spawn(move || drop(cpu)).join().unwrap();
        assert!(reserve(false).is_ok());
    }
}
