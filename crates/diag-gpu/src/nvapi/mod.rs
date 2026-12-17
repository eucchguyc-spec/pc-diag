//! One driver session for independent temperature and display queries.
//! A missing display function must not prevent a headless GPU query.
mod thermal;
mod vrr;

use crate::adapters::library;
use diag_model::GpuAndDisplayReport;
use libloading::Library;
use std::{ffi::c_void, mem::transmute};

type QueryInterface = unsafe extern "C" fn(u32) -> *mut c_void;
type Control = unsafe extern "C" fn() -> i32;

pub(crate) struct Session {
    _dll: Library,
    query: QueryInterface,
    unload: Control,
}

impl Session {
    pub(crate) fn temperatures(&self, gpu: &mut diag_model::GpuAdapterReport) {
        thermal::enrich(Some(self), std::slice::from_mut(gpu));
    }

    pub(crate) fn open() -> Option<Self> {
        let dll = library::system(if cfg!(target_pointer_width = "64") {
            "nvapi64.dll"
        } else {
            "nvapi.dll"
        })?;
        // SAFETY: nvapi_interface.h maps the two fixed IDs to zero-argument
        // NvAPI_Status functions. The DLL outlives all function pointers,
        // including the cleanup on Drop. Bind both before initialization.
        let (query, init, unload) = unsafe {
            let query = *dll.get::<QueryInterface>(b"nvapi_QueryInterface\0").ok()?;
            (
                query,
                transmute::<*mut c_void, Option<Control>>(query(0x0150_e828))?,
                transmute::<*mut c_void, Option<Control>>(query(0xd22b_dd7e))?,
            )
        };
        // SAFETY: the verified entry point belongs to the loaded library.
        if unsafe { init() } != 0 {
            return None;
        }
        Some(Self {
            _dll: dll,
            query,
            unload,
        })
    }

    fn resolve(&self, id: u32) -> *mut c_void {
        // SAFETY: the private query export accepts a scalar ID, returning
        // null for unsupported entry points. Callers must check the ABI.
        unsafe { (self.query)(id) }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: paired with exactly one successful NvAPI_Initialize.
        let _ = unsafe { (self.unload)() };
    }
}

pub(crate) fn enrich(report: &mut GpuAndDisplayReport) {
    if !report
        .adapters
        .iter()
        .any(|g| g.vendor_id == 0x10de && !g.is_software)
    {
        return;
    }
    let api = Session::open();
    thermal::enrich(api.as_ref(), &mut report.adapters);
    if let Some(api) = api
        && report.displays_complete == Some(true)
    {
        vrr::enrich(&api, report);
    }
}
