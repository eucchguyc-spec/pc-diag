//! Exclusive, page-aligned Windows allocations. No process working-set
//! adjustment, executable pages, persistent user-right changes or kernel driver.
use super::MIB;
use std::{io, ptr::NonNull, sync::Mutex};
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, GetLastError, HANDLE, LUID, SetLastError},
        Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_LOCK_MEMORY_NAME,
            SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
        },
        System::{
            Memory::{
                GetLargePageMinimum, MEM_COMMIT, MEM_LARGE_PAGES, MEM_RELEASE, MEM_RESERVE,
                PAGE_READWRITE, VirtualAlloc, VirtualAllocExNuma, VirtualFree, VirtualLock,
                VirtualUnlock,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::{Owned, PCWSTR},
};

const LARGE_PAGE: usize = 2 << 20;
const NORMAL_PAGE: usize = 4096;
static TOKEN_CHANGE: Mutex<()> = Mutex::new(());

/// Enabling a privilege affects the whole process. Serialize the short
/// allocation window and restore precisely the previous attributes, including
/// when a large-page allocation fails. Never request a new account privilege.
struct LockPages {
    token: Owned<HANDLE>,
    previous: TOKEN_PRIVILEGES,
}

impl LockPages {
    fn enable() -> Option<Self> {
        let mut raw = HANDLE::default();
        // SAFETY: current process pseudo-handle and a live output slot.
        unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut raw,
            )
        }
        .ok()?;
        if raw.is_invalid() {
            return None;
        }
        // SAFETY: OpenProcessToken transferred ownership, closed exactly once.
        let token = unsafe { Owned::new(raw) };
        let mut luid = LUID::default();
        // SAFETY: a null machine name selects the local system, the constant
        // is NUL-terminated and luid is aligned, writable storage.
        unsafe { LookupPrivilegeValueW(PCWSTR::null(), SE_LOCK_MEMORY_NAME, &mut luid) }.ok()?;
        let requested = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        let mut previous = TOKEN_PRIVILEGES::default();
        let mut bytes = 0;
        // SAFETY: request exactly one LUID; the output holds at most that
        // single changed entry. Check last error even after a true result:
        // ERROR_NOT_ALL_ASSIGNED means this token lacks lock-pages rights.
        let status = unsafe {
            SetLastError(ERROR_SUCCESS);
            AdjustTokenPrivileges(
                *token,
                false,
                Some(&requested),
                size_of::<TOKEN_PRIVILEGES>() as u32,
                Some(&mut previous),
                Some(&mut bytes),
            )
            .ok()?;
            GetLastError()
        };
        let guard = Self { token, previous };
        (status == ERROR_SUCCESS).then_some(guard)
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.previous.PrivilegeCount == 0 {
            return Ok(());
        }
        if self.previous.PrivilegeCount != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RAM:PrivilegeCount",
            ));
        }
        // SAFETY: the saved one-entry output is still owned by this guard.
        // No output buffer or pointer is passed when restoring the old state.
        let status = unsafe {
            SetLastError(ERROR_SUCCESS);
            AdjustTokenPrivileges(*self.token, false, Some(&self.previous), 0, None, None)?;
            GetLastError()
        };
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status.0 as i32));
        }
        self.previous.PrivilegeCount = 0;
        Ok(())
    }
}
impl Drop for LockPages {
    fn drop(&mut self) {
        // Normal paths check restore errors; also cover early unwinding.
        let _ = self.restore();
    }
}

/// VirtualAlloc region with private, zero-initialized read/write pages.
/// All Rust views are uniquely borrowed and cannot outlive the reservation.
#[derive(Debug)]
pub struct Chunk {
    base: NonNull<u64>,
    bytes: usize,
    large: bool,
    locked: bool,
}

// SAFETY: moving a Chunk transfers the sole owner and no outstanding mutable
// slices can follow it. VirtualUnlock/VirtualFree operate within the process
// and may be called by the receiving thread. The type deliberately isn't Sync.
unsafe impl Send for Chunk {}

impl Chunk {
    /// A failed large-page request falls back to standard pages of exactly
    /// the requested length. No rounding up into the system memory reserve.
    pub fn allocate(mib: u64, try_large: bool, node: Option<u32>) -> io::Result<Self> {
        let bytes = mib
            .checked_mul(MIB)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0 && n <= isize::MAX as usize)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "RAM:ChunkSize"))?;
        if try_large
            && bytes.is_multiple_of(LARGE_PAGE)
            // SAFETY: GetLargePageMinimum has no arguments or side effects.
            && unsafe { GetLargePageMinimum() } == LARGE_PAGE
        {
            let _exclusive = TOKEN_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut grant) = LockPages::enable() {
                let region = Self::reserve(bytes, true, node);
                grant.restore()?;
                if let Ok(chunk) = region {
                    return Ok(chunk);
                }
            }
        }
        let mut chunk = Self::reserve(bytes, false, node)?;
        // SAFETY: newly committed writable pages, valid for the whole length.
        // This is best-effort; do not raise the process working-set limit.
        chunk.locked = unsafe { VirtualLock(chunk.base.as_ptr().cast(), bytes) }.is_ok();
        Ok(chunk)
    }

    fn reserve(bytes: usize, large: bool, node: Option<u32>) -> io::Result<Self> {
        let mut flags = MEM_COMMIT | MEM_RESERVE;
        if large {
            flags |= MEM_LARGE_PAGES;
        }
        let mut raw = std::ptr::null_mut();
        if let Some(node) = node {
            // SAFETY: request a fresh region from this process only. No
            // supplied base address and no executable or shared protection.
            raw = unsafe {
                VirtualAllocExNuma(
                    GetCurrentProcess(),
                    None,
                    bytes,
                    flags,
                    PAGE_READWRITE.0,
                    node,
                )
            };
        }
        if raw.is_null() {
            // SAFETY: nonzero checked byte count and documented flags, with
            // Windows choosing the aligned base. A null return is an error.
            raw = unsafe { VirtualAlloc(None, bytes, flags, PAGE_READWRITE) };
        }
        let base = NonNull::new(raw.cast::<u64>()).ok_or_else(io::Error::last_os_error)?;
        let region = Self {
            base,
            bytes,
            large,
            locked: large,
        };
        let alignment = if large { LARGE_PAGE } else { NORMAL_PAGE };
        if !base.as_ptr().addr().is_multiple_of(alignment) {
            return Err(io::Error::other("RAM:PageAlignment"));
        }
        Ok(region)
    }

    pub fn words(&mut self) -> &mut [u64] {
        // SAFETY: the reservation is aligned to >=4 KiB, zero-initialized by
        // VirtualAlloc, and the checked byte length is divisible by 8 and
        // <= isize::MAX. &mut self excludes aliases until the slice expires.
        unsafe { std::slice::from_raw_parts_mut(self.base.as_ptr(), self.bytes / size_of::<u64>()) }
    }
    pub fn is_large(&self) -> bool {
        self.large
    }
    /// Includes large pages, which are intrinsically nonpageable.
    pub fn is_locked(&self) -> bool {
        self.locked
    }
}

impl Drop for Chunk {
    fn drop(&mut self) {
        let base = self.base.as_ptr().cast();
        // SAFETY: guard still owns the exact reservation; only explicitly
        // locked ordinary pages need unlocking. MEM_RELEASE requires size 0
        // and the original allocation base, even for a NUMA preference.
        unsafe {
            if self.locked && !self.large {
                let _ = VirtualUnlock(base, self.bytes);
            }
            let _ = VirtualFree(base, 0, MEM_RELEASE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_and_odd_chunk_paths_use_exact_page_aligned_regions() {
        for prefer_large in [false, true] {
            let mut chunk = Chunk::allocate(1, prefer_large, None).unwrap();
            assert!(!chunk.is_large());
            let words = chunk.words();
            assert_eq!(words.len(), (1 << 20) / 8);
            assert_eq!(words.as_ptr().addr() % NORMAL_PAGE, 0);
            assert_eq!(words[0], 0);
            let last = words.len() - 1;
            words[last] = u64::MAX;
            std::thread::spawn(move || assert_eq!(chunk.words()[last], u64::MAX))
                .join()
                .unwrap();
        }
    }

    #[test]
    fn invalid_lengths_are_rejected_before_allocation() {
        for n in [0, u64::MAX, (isize::MAX as u64 / MIB) + 1] {
            assert_eq!(
                Chunk::allocate(n, true, None).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
}
