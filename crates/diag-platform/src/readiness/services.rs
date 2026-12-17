//! Query only the local service control manager. No service control rights.
use super::{Probe, Service};
use windows::{
    Win32::{
        Foundation::ERROR_SERVICE_DOES_NOT_EXIST,
        System::Services::{
            CloseServiceHandle, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
            QueryServiceConfigW, QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT,
            SERVICE_AUTO_START, SERVICE_BOOT_START, SERVICE_CONTINUE_PENDING, SERVICE_DEMAND_START,
            SERVICE_DISABLED, SERVICE_PAUSE_PENDING, SERVICE_PAUSED, SERVICE_QUERY_CONFIG,
            SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
            SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_SYSTEM_START,
        },
    },
    core::{Error, PCWSTR, w},
};

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: constructed only from a successful SCM or service open.
        // The wrapper is not Clone and no other owner closes this handle.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn unavailable(e: Error) -> String {
    format!("Unavailable 0x{:08X}", e.code().0)
}

fn status(handle: &Handle) -> Probe<&'static str> {
    let mut state = SERVICE_STATUS::default();
    // SAFETY: live handle with SERVICE_QUERY_STATUS and exact output type.
    unsafe { QueryServiceStatus(handle.0, &mut state) }.map_err(unavailable)?;
    match state.dwCurrentState {
        SERVICE_RUNNING => Ok("Running"),
        SERVICE_STOPPED => Ok("Stopped"),
        SERVICE_START_PENDING => Ok("StartPending"),
        SERVICE_STOP_PENDING => Ok("StopPending"),
        SERVICE_CONTINUE_PENDING => Ok("ContinuePending"),
        SERVICE_PAUSED => Ok("Paused"),
        SERVICE_PAUSE_PENDING => Ok("PausePending"),
        code => Err(format!("Unknown({})", code.0)),
    }
}

fn start_type(handle: &Handle) -> Probe<&'static str> {
    // QueryServiceConfigW has an 8 KiB upper bound, including variable strings.
    // Keep the structure at the start and use only its fixed dwStartType.
    #[repr(C)]
    struct Buffer {
        config: QUERY_SERVICE_CONFIGW,
        extra: [u8; 8192 - size_of::<QUERY_SERVICE_CONFIGW>()],
    }
    const _: () = assert!(size_of::<Buffer>() == 8192);
    let mut buf = Buffer {
        config: Default::default(),
        extra: [0; 8192 - size_of::<QUERY_SERVICE_CONFIGW>()],
    };
    let mut required = 0;
    // SAFETY: pointer spans the entire naturally aligned Buffer. Returned
    // pointers to its trailing strings are never dereferenced or retained.
    unsafe {
        QueryServiceConfigW(
            handle.0,
            Some((&raw mut buf).cast()),
            size_of::<Buffer>() as u32,
            &mut required,
        )
    }
    .map_err(unavailable)?;
    match buf.config.dwStartType {
        SERVICE_BOOT_START => Ok("Boot"),
        SERVICE_SYSTEM_START => Ok("System"),
        SERVICE_AUTO_START => Ok("Automatic"),
        SERVICE_DEMAND_START => Ok("Manual"),
        SERVICE_DISABLED => Ok("Disabled"),
        code => Err(format!("Unknown({})", code.0)),
    }
}

fn inspect(manager: &Handle, name: PCWSTR) -> Service {
    // SAFETY: local manager, static NUL-terminated name, status and config
    // queries only. The resulting handle is owned by a single Drop guard.
    let service =
        match unsafe { OpenServiceW(manager.0, name, SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS) }
        {
            Ok(h) => Handle(h),
            Err(err) if err.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => {
                return Service::Missing;
            }
            Err(err) => return Service::Unknown(unavailable(err)),
        };
    Service::Present {
        state: status(&service),
        start: start_type(&service),
    }
}

pub(super) fn read() -> (Service, Service) {
    // SAFETY: both nulls select the local active database; connect access only.
    let manager =
        match unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) } {
            Ok(h) => Handle(h),
            Err(err) => {
                let failed = Service::Unknown(unavailable(err));
                return (failed.clone(), failed);
            }
        };
    (inspect(&manager, w!("vgk")), inspect(&manager, w!("vgc")))
}
