//! Query only the local service control manager. No service control rights.
use super::{Probe, Service, VanguardServiceState};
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

fn open(manager: &Handle, name: PCWSTR, right: u32) -> windows::core::Result<Handle> {
    // SAFETY: local manager, fixed NUL-terminated name, read-only query
    // rights. The resulting handle is owned by a single Drop guard.
    unsafe { OpenServiceW(manager.0, name, right) }.map(Handle)
}

fn inspect(manager: &Handle, name: PCWSTR) -> Service {
    // Status and configuration can have different ACLs. Hold the first
    // handle until both observations are made to keep the same service.
    let current = match open(manager, name, SERVICE_QUERY_STATUS) {
        Err(err) if err.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => {
            return Service::Missing;
        }
        result => result.map_err(unavailable),
    };
    let config = open(manager, name, SERVICE_QUERY_CONFIG).map_err(unavailable);
    if let (Err(why), Err(_)) = (&current, &config) {
        return Service::Unknown(why.clone());
    }
    Service::Present {
        state: current.as_ref().map_err(Clone::clone).and_then(status),
        start: config.as_ref().map_err(Clone::clone).and_then(start_type),
    }
}

/// Keep status and startup mode independent when a restricted token can only read one.
pub(crate) fn bluetooth_service_state() -> (String, String) {
    // SAFETY: null names select the local active database. Only connect access is requested.
    let Ok(handle) =
        (unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) })
    else {
        return ("Unknown".into(), "Unknown".into());
    };
    match inspect(&Handle(handle), w!("bthserv")) {
        Service::Present { state, start } => (
            state.unwrap_or("Unknown").into(),
            start.unwrap_or("Unknown").into(),
        ),
        Service::Missing => ("Missing".into(), "Missing".into()),
        Service::Unknown(_) => ("Unknown".into(), "Unknown".into()),
    }
}

fn driver_status(manager: &Handle, name: PCWSTR) -> String {
    match open(manager, name, SERVICE_QUERY_STATUS) {
        Ok(service) => status(&service).map(str::to_owned).unwrap_or_else(|e| e),
        Err(err) if err.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => {
            "Not Installed".into()
        }
        Err(err) => unavailable(err),
    }
}

pub(super) fn vanguard_state(vgk: &Service, vgc: &Service) -> VanguardServiceState {
    use Service::*;
    fn parts(svc: &Service) -> (String, String) {
        match svc {
            Missing => ("Not Installed".into(), "—".into()),
            Unknown(err) => (err.clone(), "Unknown".into()),
            Present { state, start } => (
                state.as_ref().copied().unwrap_or_else(|s| s).into(),
                start.as_ref().copied().unwrap_or_else(|s| s).into(),
            ),
        }
    }
    let (vgk_status, vgk_start_type) = parts(vgk);
    let (vgc_status, vgc_start_type) = parts(vgc);
    VanguardServiceState {
        vgk_status,
        vgk_start_type,
        vgc_status,
        vgc_start_type,
        installed: matches!(vgk, Present { .. }) || matches!(vgc, Present { .. }),
    }
}

pub(super) fn read() -> (VanguardServiceState, String, String) {
    // SAFETY: both nulls select the local active database; connect access only.
    let manager =
        match unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) } {
            Ok(h) => Handle(h),
            Err(err) => {
                let why = unavailable(err);
                let failed = Service::Unknown(why.clone());
                return (vanguard_state(&failed, &failed), why.clone(), why);
            }
        };
    (
        vanguard_state(&inspect(&manager, w!("vgk")), &inspect(&manager, w!("vgc"))),
        driver_status(&manager, w!("PawnIO")),
        driver_status(&manager, w!("pc_diag_pawnio")),
    )
}
