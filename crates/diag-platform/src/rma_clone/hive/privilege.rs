//! Enable the two Win32 hive privileges on a private worker-thread token.
//! Never edit account privileges, the process token or caller impersonation.
use super::{fail, win};
use std::{io, marker::PhantomData, rc::Rc};
use windows::{
    Win32::{
        Foundation::{ERROR_NO_TOKEN, ERROR_SUCCESS, GetLastError, HANDLE, LUID, SetLastError},
        Security::{
            AdjustTokenPrivileges, ImpersonateSelf, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            RevertToSelf, SE_BACKUP_NAME, SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME,
            SecurityImpersonation, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
        },
        System::Threading::{GetCurrentThread, OpenThreadToken},
    },
    core::{Owned, PCWSTR},
};

pub(super) struct ThreadPrivileges {
    active: bool,
    _thread: PhantomData<Rc<()>>,
}

impl ThreadPrivileges {
    pub(super) fn enable() -> io::Result<Self> {
        let mut raw = HANDLE::default();
        // SAFETY: the pseudo-handle is used only on this thread.
        let thread = unsafe { GetCurrentThread() };
        // SAFETY: writable output slot, inspect only our current token.
        match unsafe { OpenThreadToken(thread, TOKEN_QUERY, true, &mut raw) } {
            Ok(()) => {
                // SAFETY: close the returned reference without changing that token.
                drop(unsafe { Owned::new(raw) });
                return Err(fail("RMA:Hive:AlreadyImpersonating"));
            }
            Err(e) if e.code() == ERROR_NO_TOKEN.to_hresult() => {}
            Err(e) => return Err(io::Error::other(e)),
        }
        // SAFETY: no existing impersonation. This duplicates the caller's
        // own credentials only; no external token is acquired.
        unsafe { ImpersonateSelf(SecurityImpersonation) }.map_err(io::Error::other)?;
        let guard = Self {
            active: true,
            _thread: PhantomData,
        };
        // SAFETY: the thread's new self-token and a writable output slot.
        unsafe {
            OpenThreadToken(
                thread,
                TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
                true,
                &mut raw,
            )
        }
        .map_err(io::Error::other)?;
        // SAFETY: sole owner of this newly opened token reference.
        let token = unsafe { Owned::new(raw) };
        for name in [SE_BACKUP_NAME, SE_RESTORE_NAME] {
            let mut luid = LUID::default();
            // SAFETY: valid SDK constant, null machine means local system.
            unsafe { LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid) }
                .map_err(io::Error::other)?;
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            // SAFETY: clear this thread's last error before the adjustment.
            unsafe { SetLastError(ERROR_SUCCESS) };
            // SAFETY: only the single LUID in our thread-local copy can change.
            unsafe { AdjustTokenPrivileges(*token, false, Some(&privileges), 0, None, None) }
                .map_err(io::Error::other)?;
            // SAFETY: a true return can still mean ERROR_NOT_ALL_ASSIGNED.
            let status = unsafe { GetLastError() };
            win("AdjustTokenPrivileges", status)?;
        }
        Ok(guard)
    }

    pub(super) fn restore(&mut self) -> io::Result<()> {
        if self.active {
            // SAFETY: guard cannot cross threads and never replaces a prior token.
            unsafe { RevertToSelf() }.map_err(io::Error::other)?;
            self.active = false;
        }
        Ok(())
    }
}

impl Drop for ThreadPrivileges {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}
