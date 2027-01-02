//! The Windows metadata exposes IVssAsync and VSS_SNAPSHOT_PROP, but not
//! IVssBackupComponents. This is the needed prefix of the SDK's vsbackup.h
//! interface (IID 665c1d5f-c218-414d-a05d-7fef5f9d5c86). Reserved methods
//! are pointer-sized slots and are never invoked.
use std::ffi::c_void;
use windows::{
    Win32::Storage::Vss::{VSS_BACKUP_TYPE, VSS_OBJECT_TYPE, VSS_SNAPSHOT_PROP, VSS_WRITER_STATE},
    core::{BSTR, GUID, HRESULT},
};

pub(super) type Raw = *mut c_void;
pub(super) type Create = unsafe extern "system" fn(*mut Raw) -> HRESULT;
pub(super) type FreeProperties = unsafe extern "system" fn(*mut VSS_SNAPSHOT_PROP);
pub(super) type Begin = unsafe extern "system" fn(Raw, *mut Raw) -> HRESULT;
type Invoke = unsafe extern "system" fn(Raw) -> HRESULT;
type Count = unsafe extern "system" fn(Raw, *mut u32) -> HRESULT;

#[repr(C)]
pub(super) struct Table {
    // IUnknown, GetWriterComponentsCount, GetWriterComponents.
    _prefix: [usize; 5],
    pub initialize: unsafe extern "system" fn(Raw, *const u16) -> HRESULT,
    // These three flags are C++ bool (one byte), not Win32 BOOL.
    pub set_backup_state:
        unsafe extern "system" fn(Raw, bool, bool, VSS_BACKUP_TYPE, bool) -> HRESULT,
    _restore: [usize; 2],
    pub gather_metadata: Begin,
    pub metadata_count: Count,
    _get_metadata: usize,
    pub free_metadata: Invoke,
    _add_component: usize,
    pub prepare: Begin,
    pub abort: Invoke,
    pub gather_status: Begin,
    pub status_count: Count,
    pub free_status: Invoke,
    pub get_status: unsafe extern "system" fn(
        Raw,
        u32,
        *mut GUID,
        *mut GUID,
        *mut BSTR,
        *mut VSS_WRITER_STATE,
        *mut HRESULT,
    ) -> HRESULT,
    // SetBackupSucceeded through SaveAsXML.
    _component_mode: [usize; 7],
    pub complete: Begin,
    _restore_options: [usize; 7],
    pub set_context: unsafe extern "system" fn(Raw, i32) -> HRESULT,
    pub start: unsafe extern "system" fn(Raw, *mut GUID) -> HRESULT,
    pub add: unsafe extern "system" fn(Raw, *mut u16, GUID, *mut GUID) -> HRESULT,
    pub create: Begin,
    pub delete:
        unsafe extern "system" fn(Raw, GUID, VSS_OBJECT_TYPE, i32, *mut i32, *mut GUID) -> HRESULT,
    _import_break: [usize; 2],
    pub properties: unsafe extern "system" fn(Raw, GUID, *mut VSS_SNAPSHOT_PROP) -> HRESULT,
}

const _: () = {
    use std::mem::offset_of;
    const SLOT: usize = size_of::<Raw>();
    assert!(offset_of!(Table, initialize) == 5 * SLOT);
    assert!(offset_of!(Table, set_backup_state) == 6 * SLOT);
    assert!(offset_of!(Table, gather_metadata) == 9 * SLOT);
    assert!(offset_of!(Table, free_metadata) == 12 * SLOT);
    assert!(offset_of!(Table, prepare) == 14 * SLOT);
    assert!(offset_of!(Table, abort) == 15 * SLOT);
    assert!(offset_of!(Table, gather_status) == 16 * SLOT);
    assert!(offset_of!(Table, get_status) == 19 * SLOT);
    assert!(offset_of!(Table, complete) == 27 * SLOT);
    assert!(offset_of!(Table, set_context) == 35 * SLOT);
    assert!(offset_of!(Table, start) == 36 * SLOT);
    assert!(offset_of!(Table, add) == 37 * SLOT);
    assert!(offset_of!(Table, create) == 38 * SLOT);
    assert!(offset_of!(Table, delete) == 39 * SLOT);
    assert!(offset_of!(Table, properties) == 42 * SLOT);
    assert!(size_of::<Table>() == 43 * SLOT);
};
