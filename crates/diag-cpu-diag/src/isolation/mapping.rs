//! Page-file backed, per-stage shared atomics. No disk file, raw pointers
//! in the protocol, dynamic layouts or process-relative references.
use std::{
    hash::{BuildHasher, RandomState},
    io,
    os::windows::io::AsRawHandle,
    process::Child,
    sync::atomic::AtomicU64,
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
            SetLastError,
        },
        System::{JobObjects::*, Memory::*},
    },
    core::{HSTRING, Owned, PCWSTR},
};

#[repr(C, align(64))]
pub(super) struct Slot {
    pub pid: AtomicU64,
    pub state: AtomicU64,
    pub blocks: AtomicU64,
    pub expected: AtomicU64,
    pub actual: AtomicU64,
}

#[repr(C)]
pub(super) struct Shared {
    pub start: AtomicU64,
    pub heartbeat: AtomicU64,
    pub stop: AtomicU64,
    pub symbols: [AtomicU64; 256],
    pub slots: [Slot; 4096],
}

const PREFIX: &str = r"Local\pc-diag.CpuCheck.";
pub(super) struct Mapping {
    pub name: String,
    raw: MEMORY_MAPPED_VIEW_ADDRESS,
    _file: Owned<HANDLE>,
}
impl Mapping {
    pub fn new() -> io::Result<Self> {
        let random = RandomState::new();
        let name = format!(
            "{PREFIX}{:016x}{:016x}",
            random.hash_one(1u32),
            random.hash_one(2u32)
        );
        let path = HSTRING::from(&name);
        // SAFETY: live NUL-terminated name, normal per-user ACL, pagefile
        // backing. Only a fresh zero-filled mapping is accepted.
        let (file, existing) = unsafe {
            SetLastError(ERROR_SUCCESS);
            let f = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size_of::<Shared>() as u32,
                &path,
            )?;
            (Owned::new(f), GetLastError() == ERROR_ALREADY_EXISTS)
        };
        if existing {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Self::map(name, file)
    }
    pub fn open(name: &str) -> io::Result<Self> {
        if !name
            .strip_prefix(PREFIX)
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|v| v.is_ascii_hexdigit()))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let path = HSTRING::from(name);
        // SAFETY: validated fixed namespace and a private non-inheritable handle.
        let file = unsafe { Owned::new(OpenFileMappingW(FILE_MAP_WRITE.0, false, &path)?) };
        Self::map(name.to_owned(), file)
    }
    fn map(name: String, file: Owned<HANDLE>) -> io::Result<Self> {
        // SAFETY: offset zero, exact accessible length. Mapping an undersized
        // section fails rather than producing a shorter Rust view.
        let raw = unsafe { MapViewOfFile(*file, FILE_MAP_WRITE, 0, 0, size_of::<Shared>()) };
        if raw.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        let map = Self {
            name,
            raw,
            _file: file,
        };
        if !map.raw.Value.cast::<Shared>().is_aligned() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(map)
    }
    pub fn get(&self) -> &Shared {
        // SAFETY: aligned, live, exact-size mapping. All fields are naturally
        // aligned atomic integers valid for every bit pattern. All writers use
        // the same 64-bit atomic operations, including in the child processes.
        unsafe { &*self.raw.Value.cast::<Shared>() }
    }
}
impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: unique owner of this view. Peers hold independent views.
        let _ = unsafe { UnmapViewOfFile(self.raw) };
    }
}

pub(super) struct Job(Owned<HANDLE>);
impl Job {
    pub fn new() -> io::Result<Self> {
        // SAFETY: default descriptor and unnamed, non-inheritable job.
        let job = unsafe { Owned::new(CreateJobObjectW(None, PCWSTR::null())?) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the SDK size and pointer refer to the indicated structure.
        unsafe {
            SetInformationJobObject(
                *job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        }?;
        Ok(Self(job))
    }
    pub fn add(&self, child: &Child) -> io::Result<()> {
        // SAFETY: both borrowed handles remain open throughout the call.
        unsafe { AssignProcessToJobObject(*self.0, HANDLE(child.as_raw_handle())) }?;
        Ok(())
    }
}
