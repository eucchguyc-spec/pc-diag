use super::{Backup, abi, cancelled, check, combine, device_root, invalid};
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::{
    io,
    path::PathBuf,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Storage::Vss::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    },
    core::{BSTR, GUID, HRESULT, IUnknown, Interface, PCWSTR},
};

fn hr(operation: &str, status: HRESULT) -> io::Result<()> {
    if status.is_err() {
        Err(io::Error::other(format!(
            "RMA:VSS:{operation}:0x{:08X}",
            status.0
        )))
    } else {
        Ok(())
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances successful CoInitializeEx on this thread after COM release.
        unsafe { CoUninitialize() };
    }
}

struct Properties {
    record: VSS_SNAPSHOT_PROP,
    free: abi::FreeProperties,
}
impl Drop for Properties {
    fn drop(&mut self) {
        // SAFETY: only constructed on a successful GetSnapshotProperties call.
        // The VSS module stays loaded for this guard's entire lifetime.
        unsafe { (self.free)(&mut self.record) };
    }
}

// The reference and its auto-release snapshots must go away before unloading
// the module and uninitializing COM. IUnknown also keeps this owner !Send.
pub(super) struct Requestor {
    backup: IUnknown,
    free: abi::FreeProperties,
    metadata: bool,
    _module: Library,
    _apartment: Apartment,
}

impl Requestor {
    pub(super) fn initialize() -> io::Result<Self> {
        // SAFETY: this worker makes only local VSS calls. Preserve existing
        // process COM security and never broaden its incoming RPC permissions.
        hr("CoInitializeEx", unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
        })?;
        let apartment = Apartment;
        // SAFETY: fixed SDK DLL, system directory only. Do not make desktop
        // startup or non-VSS diagnostics depend on this optional component.
        let module =
            unsafe { Library::load_with_flags("vssapi.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .map_err(io::Error::other)?;
        // SAFETY: exact extern "C" signatures in Windows SDK vsbackup.h,
        // called there by the inline CreateVssBackupComponents and
        // VssFreeSnapshotProperties wrappers. Retain the module in Self.
        let create = unsafe {
            *module
                .get::<abi::Create>(b"CreateVssBackupComponentsInternal\0")
                .map_err(io::Error::other)?
        };
        // SAFETY: fixed SDK export with the property release signature.
        let free = unsafe {
            *module
                .get::<abi::FreeProperties>(b"VssFreeSnapshotPropertiesInternal\0")
                .map_err(io::Error::other)?
        };
        let mut raw = ptr::null_mut();
        // SAFETY: writable output for the single owned IVssBackupComponents pointer.
        hr("CreateVssBackupComponents", unsafe { create(&mut raw) })?;
        if raw.is_null() {
            return Err(invalid("RMA:VSS:MissingRequestor"));
        }
        // SAFETY: every IVssBackupComponents has the IUnknown prefix. Consume
        // its initial reference exactly once, without changing the pointer.
        let backup = unsafe { IUnknown::from_raw(raw) };
        let this = Self {
            backup,
            free,
            metadata: false,
            _module: module,
            _apartment: apartment,
        };
        // SAFETY: the requestor is fresh. A null BSTR starts a new document.
        hr("InitializeForBackup", unsafe {
            (this.table().initialize)(raw, ptr::null())
        })?;
        Ok(this)
    }

    fn table(&self) -> &abi::Table {
        // SAFETY: construction only accepts the IVssBackupComponents pointer
        // from the OS. Its vtable prefix is immutable while Self is alive.
        unsafe { &**self.backup.as_raw().cast::<*const abi::Table>() }
    }

    fn run(&self, name: &'static str, begin: abi::Begin, cancel: &AtomicBool) -> io::Result<()> {
        check(cancel)?;
        let mut raw = ptr::null_mut();
        // SAFETY: begin is one of this interface's IVssAsync** methods.
        hr(name, unsafe { begin(self.backup.as_raw(), &mut raw) })?;
        if raw.is_null() {
            return Err(invalid("RMA:VSS:MissingAsync"));
        }
        // SAFETY: a successful asynchronous operation transferred one reference.
        let op = unsafe { IVssAsync::from_raw(raw) };
        let start = Instant::now();
        loop {
            let mut result = VSS_S_ASYNC_PENDING;
            // SAFETY: initialized output HRESULT and reserved parameter is null.
            unsafe { op.QueryStatus(&mut result, ptr::null_mut()) }
                .map_err(|e| io::Error::other(format!("RMA:VSS:{name}:0x{:08X}", e.code().0)))?;
            if result == VSS_S_ASYNC_FINISHED {
                return check(cancel);
            }
            if result == VSS_S_ASYNC_CANCELLED {
                return Err(cancelled());
            }
            if result != VSS_S_ASYNC_PENDING {
                hr(name, result)?;
                return Err(invalid("RMA:VSS:UnexpectedAsyncResult"));
            }
            let stopped = cancel.load(Ordering::Acquire);
            if stopped || start.elapsed() >= Duration::from_secs(300) {
                // SAFETY: an owned, pending VSS operation; AbortBackup follows
                // via Session even if the provider rejects cancellation.
                let _ = unsafe { op.Cancel() };
                return Err(if stopped {
                    cancelled()
                } else {
                    io::Error::new(io::ErrorKind::TimedOut, format!("RMA:VSS:{name}:timeout"))
                });
            }
            // SAFETY: live async interface; a finite wait lets us check Stop.
            unsafe { op.Wait(150) }
                .map_err(|e| io::Error::other(format!("RMA:VSS:{name}:0x{:08X}", e.code().0)))?;
        }
    }

    pub(super) fn gather(&mut self, cancel: &AtomicBool) -> io::Result<()> {
        let raw = self.backup.as_raw();
        // SAFETY: default auto-release context includes VSS writers.
        hr("SetContext", unsafe {
            (self.table().set_context)(raw, VSS_CTX_BACKUP.0)
        })?;
        // SAFETY: full-volume selection, system state, copy backup (no truncation
        // of another backup application's logs), no partial-file support.
        hr("SetBackupState", unsafe {
            (self.table().set_backup_state)(raw, false, true, VSS_BT_COPY, false)
        })?;
        self.run("GatherWriterMetadata", self.table().gather_metadata, cancel)?;
        self.metadata = true;
        let mut count = 0;
        // SAFETY: GatherWriterMetadata completed and count is a writable UINT.
        hr("GetWriterMetadataCount", unsafe {
            (self.table().metadata_count)(raw, &mut count)
        })?;
        if count == 0 {
            return Err(invalid("RMA:VSS:NoWriterMetadata"));
        }
        Ok(())
    }

    pub(super) fn start(&self) -> io::Result<GUID> {
        let mut set = GUID::zeroed();
        // SAFETY: the requestor has gathered metadata; one writable GUID.
        hr("StartSnapshotSet", unsafe {
            (self.table().start)(self.backup.as_raw(), &mut set)
        })?;
        if set == GUID::zeroed() {
            return Err(invalid("RMA:VSS:MissingSetId"));
        }
        Ok(set)
    }

    fn writers(&self, phase: Phase, cancel: &AtomicBool) -> io::Result<()> {
        self.run("GatherWriterStatus", self.table().gather_status, cancel)?;
        let raw = self.backup.as_raw();
        let result = (|| {
            let mut n = 0;
            // SAFETY: writer status collection is complete and not yet freed.
            hr("GetWriterStatusCount", unsafe {
                (self.table().status_count)(raw, &mut n)
            })?;
            let mut required = [false; 2];
            for i in 0..n {
                check(cancel)?;
                let mut instance = GUID::zeroed();
                let mut writer = GUID::zeroed();
                let mut name = BSTR::default();
                let mut state = VSS_WS_UNKNOWN;
                let mut failure = HRESULT(0);
                // SAFETY: i is below the status count, all independent outputs
                // are initialized. The returned BSTR is released at loop exit.
                hr("GetWriterStatus", unsafe {
                    (self.table().get_status)(
                        raw,
                        i,
                        &mut instance,
                        &mut writer,
                        &mut name,
                        &mut state,
                        &mut failure,
                    )
                })?;
                if !phase.accepts(state) || failure.is_err() {
                    return Err(io::Error::other(format!(
                        "RMA:VSS:Writer:{writer:?}:state={}:0x{:08X}",
                        state.0, failure.0
                    )));
                }
                // Windows in-box Registry Writer and System Writer class IDs.
                required[0] |= writer == GUID::from_u128(0xafbab4a2_367d_4d15_a586_71dbb18f8485);
                required[1] |= writer == GUID::from_u128(0xe8132975_6f93_4464_a53e_1050253ae220);
            }
            if !required[0] {
                return Err(invalid("RMA:VSS:RegistryWriterUnavailable"));
            }
            if !required[1] {
                return Err(invalid("RMA:VSS:SystemWriterUnavailable"));
            }
            Ok(())
        })();
        // SAFETY: pair each successful gathering with FreeWriterStatus, also on error.
        let freed = unsafe { (self.table().free_status)(raw) };
        combine(result, hr("FreeWriterStatus", freed))
    }

    pub(super) fn snapshot(
        &self,
        set: GUID,
        volume: &str,
        cancel: &AtomicBool,
    ) -> io::Result<PathBuf> {
        let raw = self.backup.as_raw();
        let mut name: Vec<_> = volume.encode_utf16().chain([0]).collect();
        let mut id = GUID::zeroed();
        // SAFETY: active set, mutable NUL-terminated volume name, default
        // system provider selection and independent writable ID.
        hr("AddToSnapshotSet", unsafe {
            (self.table().add)(raw, name.as_mut_ptr(), GUID::zeroed(), &mut id)
        })?;
        if id == GUID::zeroed() {
            return Err(invalid("RMA:VSS:MissingSnapshotId"));
        }
        self.run("PrepareForBackup", self.table().prepare, cancel)?;
        self.writers(Phase::Prepared, cancel)?;
        self.run("DoSnapshotSet", self.table().create, cancel)?;
        self.writers(Phase::Captured, cancel)?;
        let mut record = VSS_SNAPSHOT_PROP::default();
        // SAFETY: own snapshot ID, writable initialized SDK property structure.
        hr("GetSnapshotProperties", unsafe {
            (self.table().properties)(raw, id, &mut record)
        })?;
        let props = Properties {
            record,
            free: self.free,
        };
        let p = &props.record;
        if p.m_SnapshotId != id
            || p.m_SnapshotSetId != set
            || p.m_eStatus != VSS_SS_CREATED
            || p.m_pwszSnapshotDeviceObject.is_null()
            || p.m_pwszOriginalVolumeName.is_null()
        {
            return Err(invalid("RMA:VSS:InvalidSnapshotProperties"));
        }
        // SAFETY: OS-owned NUL-terminated strings guaranteed by the successful
        // GetSnapshotProperties call, copied before the property guard is dropped.
        let original =
            unsafe { PCWSTR(p.m_pwszOriginalVolumeName).to_string() }.map_err(io::Error::other)?;
        if !original.eq_ignore_ascii_case(volume) {
            return Err(invalid("RMA:VSS:WrongVolume"));
        }
        // SAFETY: the same live property allocation owns this device object name.
        let root = unsafe { PCWSTR(p.m_pwszSnapshotDeviceObject).to_string() }
            .map_err(io::Error::other)?;
        device_root(&root)
    }
}

impl Backup for Requestor {
    fn complete(&mut self) -> io::Result<()> {
        // Completing and freeing writer sessions must not be interrupted by
        // a late Stop after the caller has already accepted the capture.
        let finishing = AtomicBool::new(false);
        self.run("BackupComplete", self.table().complete, &finishing)?;
        self.writers(Phase::Complete, &finishing)
    }

    fn abort(&mut self) -> io::Result<()> {
        // SAFETY: the initialized requestor is owned by this session.
        hr("AbortBackup", unsafe {
            (self.table().abort)(self.backup.as_raw())
        })
    }

    fn delete(&self, set: GUID) -> io::Result<()> {
        let mut count = 0;
        let mut remaining = GUID::zeroed();
        // SAFETY: only this session's non-null set ID. Never enumerate other
        // sets or force-delete snapshots belonging to a different requester.
        let result = unsafe {
            (self.table().delete)(
                self.backup.as_raw(),
                set,
                VSS_OBJECT_SNAPSHOT_SET,
                0,
                &mut count,
                &mut remaining,
            )
        };
        if result == VSS_E_OBJECT_NOT_FOUND {
            return Ok(());
        }
        hr("DeleteSnapshots", result)?;
        if count != 1 || remaining != GUID::zeroed() {
            return Err(invalid("RMA:VSS:DeleteIncomplete"));
        }
        Ok(())
    }
}

impl Drop for Requestor {
    fn drop(&mut self) {
        if self.metadata {
            // SAFETY: metadata gathered once on this requestor, before COM release.
            let _ = unsafe { (self.table().free_metadata)(self.backup.as_raw()) };
        }
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Prepared,
    Captured,
    Complete,
}
impl Phase {
    fn accepts(self, status: VSS_WRITER_STATE) -> bool {
        status == VSS_WS_STABLE
            || match self {
                Self::Prepared => status == VSS_WS_WAITING_FOR_FREEZE,
                Self::Captured => status == VSS_WS_WAITING_FOR_BACKUP_COMPLETE,
                Self::Complete => false,
            }
    }
}

#[cfg(test)]
#[test]
fn failures_and_unsettled_writers_never_count_as_complete() {
    assert!(Phase::Prepared.accepts(VSS_WS_WAITING_FOR_FREEZE));
    assert!(Phase::Captured.accepts(VSS_WS_WAITING_FOR_BACKUP_COMPLETE));
    assert!(Phase::Complete.accepts(VSS_WS_STABLE));
    assert!(!Phase::Complete.accepts(VSS_WS_WAITING_FOR_BACKUP_COMPLETE));
    for state in [
        VSS_WS_UNKNOWN,
        VSS_WS_FAILED_AT_BACKUP_COMPLETE,
        VSS_WS_FAILED_AT_FREEZE,
    ] {
        assert!(!Phase::Prepared.accepts(state));
        assert!(!Phase::Captured.accepts(state));
        assert!(!Phase::Complete.accepts(state));
    }
}
