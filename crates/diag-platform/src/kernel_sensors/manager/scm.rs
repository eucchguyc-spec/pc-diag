//! Service discovery uses query-only handles. A separate, revalidated handle
//! is required for a stopped local service. Never control a running peer.
mod recovery;
const LOCAL: &str = "pc_diag_pawnio";
pub(super) const CHANGED: &str = "PawnIO:ServiceChanged";
use super::{Control, Start, detect};
use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_CANNOT_ACCEPT_CTRL,
            ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_MARKED_FOR_DELETE,
            ERROR_SERVICE_NOT_ACTIVE,
        },
        Storage::FileSystem::DELETE,
        System::{
            Services::{
                ControlService, CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW,
                QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatusEx, SC_HANDLE,
                SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE, SC_STATUS_PROCESS_INFO,
                SERVICE_CONTROL_STOP, SERVICE_DEMAND_START, SERVICE_ERROR_NORMAL,
                SERVICE_KERNEL_DRIVER, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING,
                SERVICE_START, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE,
                SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
                StartServiceW,
            },
            SystemInformation::GetSystemWindowsDirectoryW,
        },
    },
    core::{Error, HSTRING, Owned, PCWSTR, w},
};

type Sc = Owned<SC_HANDLE>;

fn error(op: &str, err: Error) -> String {
    format!("PawnIO:{op}:0x{:08X}", err.code().0)
}

fn manager(access: u32) -> Result<Sc, String> {
    // SAFETY: both nulls select the local active database.
    let raw = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }
        .map_err(|e| error("OpenSCManager", e))?;
    // SAFETY: transfer unique ownership of the returned SCM handle.
    Ok(unsafe { Owned::new(raw) })
}

fn query(manager: &Sc, name: &str, rights: u32) -> Result<Option<Sc>, String> {
    let wide = HSTRING::from(name);
    // SAFETY: manager is live and the fixed service name is NUL terminated.
    match unsafe { OpenServiceW(**manager, &wide, SERVICE_QUERY_STATUS | rights) } {
        // SAFETY: sole ownership of this new service handle.
        Ok(raw) => Ok(Some(unsafe { Owned::new(raw) })),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
        Err(e) => Err(error(&format!("OpenService:{name}"), e)),
    }
}

fn state(handle: &Sc) -> Result<SERVICE_STATUS_CURRENT_STATE, String> {
    let mut status = SERVICE_STATUS_PROCESS::default();
    // Nine initialized DWORDs without padding.
    const _: () = assert!(size_of::<SERVICE_STATUS_PROCESS>() == 9 * size_of::<u32>());
    // SAFETY: exclusive byte view of the initialized structure until the call returns.
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(
            (&raw mut status).cast::<u8>(),
            size_of::<SERVICE_STATUS_PROCESS>(),
        )
    };
    let mut needed = 0;
    // SAFETY: every handle has SERVICE_QUERY_STATUS, output is live and aligned.
    unsafe { QueryServiceStatusEx(**handle, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed) }
        .map_err(|e| error("Status", e))?;
    Ok(status.dwCurrentState)
}

pub(super) fn detect_active_anticheat() -> Result<diag_model::PawnioAdvisory, String> {
    let scm = manager(SC_MANAGER_CONNECT)?;
    Ok(detect(|name| {
        let Some(service) = query(&scm, name, 0)? else {
            return Ok(false);
        };
        match state(&service)? {
            SERVICE_STOPPED => Ok(false),
            SERVICE_RUNNING => Ok(true),
            // A pending transition or paused service is not evidence of absence.
            s => Err(format!("state={}", s.0)),
        }
    }))
}

pub(super) fn attached_driver() -> Result<Option<PathBuf>, String> {
    let scm = manager(SC_MANAGER_CONNECT)?;
    if let Some(driver) = read_driver(&scm)? {
        return Ok(Some(driver));
    }
    // A PnP system installation need not expose a service named PawnIO.
    // A running peer under the private name also requires normal trust checks.
    if let Some(service) = query(&scm, LOCAL, SERVICE_QUERY_CONFIG)?
        && state(&service)? == SERVICE_RUNNING
    {
        return Ok(Some(config(&service)?.image));
    }
    Ok(None)
}

/// Only query the SCM after all handles owned by this instance have gone.
/// An identically named service still present, pending deletion or owned by
/// a second process cannot be treated as our disposable service.
pub fn service_after_shutdown(check_shared_image: bool) -> Result<Option<PathBuf>, String> {
    let scm = manager(SC_MANAGER_CONNECT)?;
    if let Some(peer) = query(&scm, LOCAL, SERVICE_QUERY_CONFIG)?
        && !is_system_image(&config(&peer)?.image)?
    {
        return Err("PawnIO:ManagedServiceStillPresent".into());
    }
    if !check_shared_image {
        return Ok(None);
    }
    read_driver(&scm)
}

fn read_driver(scm: &Sc) -> Result<Option<PathBuf>, String> {
    let Some(service) = query(scm, "PawnIO", SERVICE_QUERY_CONFIG)? else {
        return Ok(None);
    };
    match state(&service)? {
        SERVICE_STOPPED => return Ok(None),
        SERVICE_RUNNING => {}
        other => return Err(format!("PawnIO:ExternalTransition:{}", other.0)),
    }
    Ok(Some(config(&service)?.image))
}

#[derive(Debug, PartialEq, Eq)]
struct Config {
    image: PathBuf,
    demand: bool,
}

fn config(service: &Sc) -> Result<Config, String> {
    // QueryServiceConfigW's documented limit is 8 KiB including strings.
    #[repr(C)]
    struct Buffer {
        config: QUERY_SERVICE_CONFIGW,
        strings: [u16; (8192 - size_of::<QUERY_SERVICE_CONFIGW>()) / 2],
    }
    const _: () = assert!(size_of::<Buffer>() == 8192);
    let mut buf = Buffer {
        config: Default::default(),
        strings: [0; (8192 - size_of::<QUERY_SERVICE_CONFIGW>()) / 2],
    };
    let mut used = 0;
    // SAFETY: aligned writable allocation spanning the fixed header and strings.
    unsafe {
        QueryServiceConfigW(
            **service,
            Some((&raw mut buf).cast()),
            size_of::<Buffer>() as u32,
            &mut used,
        )
    }
    .map_err(|e| error("Config", e))?;
    if buf.config.dwServiceType != SERVICE_KERNEL_DRIVER {
        return Err("PawnIO:ExternalServiceType".into());
    }
    // Treat the returned address as an offset only. Never dereference a
    // service-supplied pointer or read beyond the caller's bounded storage.
    let field = |value: windows::core::PWSTR| {
        value
            .0
            .addr()
            .checked_sub(buf.strings.as_ptr().addr())
            .filter(|offset| offset.is_multiple_of(2))
            .and_then(|offset| buf.strings.get(offset / 2..))
            .and_then(|tail| tail.iter().position(|u| *u == 0).map(|end| &tail[..end]))
            .and_then(|wide| String::from_utf16(wide).ok())
    };
    let empty =
        |value: windows::core::PWSTR| value.is_null() || field(value).is_some_and(|s| s.is_empty());
    let text = field(buf.config.lpBinaryPathName).ok_or("PawnIO:ExternalImagePath")?;
    Ok(Config {
        image: normalize(&text)?,
        // Do not start a similarly named service with a custom load order or
        // dependencies. Our own registration uses the default display name.
        demand: buf.config.dwStartType == SERVICE_DEMAND_START
            && buf.config.dwErrorControl == SERVICE_ERROR_NORMAL
            && empty(buf.config.lpLoadOrderGroup)
            && empty(buf.config.lpDependencies)
            && (empty(buf.config.lpDisplayName)
                || field(buf.config.lpDisplayName)
                    .is_some_and(|name| name.eq_ignore_ascii_case(LOCAL))),
    })
}

fn official_image() -> Result<PathBuf, String> {
    super::super::trust::program_files()
        .map(|dir| dir.join(r"PawnIO\PawnIO.sys"))
        .map_err(|_| "PawnIO:ProgramFiles".to_owned())
}

fn is_system_image(path: &Path) -> Result<bool, String> {
    Ok(path
        .as_os_str()
        .eq_ignore_ascii_case(official_image()?.as_os_str()))
}

fn normalize(value: &str) -> Result<PathBuf, String> {
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value);
    let value = value
        .strip_prefix(r"\??\")
        .or_else(|| value.strip_prefix(r"\\?\"))
        .unwrap_or(value);
    if value.eq_ignore_ascii_case(r"%ProgramFiles%\PawnIO\PawnIO.sys") {
        return official_image();
    }
    let path = if let Some(tail) = [r"\SystemRoot\", r"%SystemRoot%\", r"%windir%\"]
        .into_iter()
        .find_map(|prefix| {
            value
                .get(..prefix.len())
                .filter(|s| s.eq_ignore_ascii_case(prefix))
                .map(|_| &value[prefix.len()..])
        }) {
        let mut buf = [0u16; 1024];
        // SAFETY: length is derived from the live, writable slice.
        let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
        if n == 0 || n >= buf.len() {
            return Err("PawnIO:SystemRoot".into());
        }
        let root = String::from_utf16(&buf[..n]).map_err(|_| "PawnIO:SystemRoot")?;
        format!(r"{root}\{tail}")
    } else {
        value.to_owned()
    };
    let bytes = path.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic)
        || bytes.get(1..3) != Some(br":\")
        || path.contains(['"', '/', '%'])
        || path.chars().any(char::is_control)
        || path[3..].contains(':')
        || path[3..]
            .split('\\')
            .any(|s| s.is_empty() || s.ends_with([' ', '.']))
        || !path.to_ascii_lowercase().ends_with(r"\pawnio.sys")
    {
        return Err("PawnIO:InvalidImagePath".into());
    }
    Ok(PathBuf::from(path))
}

pub(super) struct Managed {
    handle: Sc,
    image: PathBuf,
    started: bool,
}

// On return from ControlService the transition can still be pending.
// Keep the status check and deadline deterministic in the mock tests.
fn wait_stopped(
    mut request_stop: impl FnMut() -> Result<bool, String>,
    mut status: impl FnMut() -> Result<SERVICE_STATUS_CURRENT_STATE, String>,
    elapsed: impl Fn() -> Duration,
    mut wait: impl FnMut(Duration),
) -> Result<(), String> {
    let limit = Duration::from_secs(3);
    let mut sent = false;
    loop {
        if elapsed() >= limit {
            return Err("PawnIO:StopTimeout".into());
        }
        if !sent {
            sent = request_stop()?;
        }
        match status()? {
            SERVICE_STOPPED if elapsed() < limit => return Ok(()),
            SERVICE_STOPPED => return Err("PawnIO:StopTimeout".into()),
            SERVICE_STOP_PENDING => sent = true,
            SERVICE_RUNNING | SERVICE_START_PENDING => {}
            s => return Err(format!("PawnIO:Stop:state={}", s.0)),
        }
        wait(Duration::from_millis(25).min(limit.saturating_sub(elapsed())));
    }
}

impl Managed {
    fn create(driver: &Path) -> Result<Self, String> {
        // The image is a pinned DOS path to a verified kernel image. It is a
        // file name, never a user-mode command line or expandable string.
        let path = normalize(driver.to_str().ok_or("PawnIO:DriverPath")?)?;
        let path = HSTRING::from(path.as_os_str());
        let scm = manager(SC_MANAGER_CREATE_SERVICE)?;
        // SAFETY: strings live through the SCM call. No dependencies, account,
        // inherited handle or arguments. A racing creator is handled by recovery.
        let raw = unsafe {
            CreateServiceW(
                *scm,
                w!("pc_diag_pawnio"),
                PCWSTR::null(),
                SERVICE_QUERY_STATUS
                    | SERVICE_QUERY_CONFIG
                    | SERVICE_START
                    | SERVICE_STOP
                    | DELETE.0,
                SERVICE_KERNEL_DRIVER,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                &path,
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )
        }
        .map_err(|e| error("CreateService", e))?;
        // SAFETY: sole ownership of this newly created service handle.
        let handle = unsafe { Owned::new(raw) };
        Ok(Self {
            handle,
            image: driver.to_owned(),
            started: false,
        })
    }

    fn recheck(&self) -> Result<(), String> {
        // A service handle prevents name substitution but not reconfiguration.
        let cfg = config(&self.handle)?;
        if !cfg.demand
            || !cfg
                .image
                .as_os_str()
                .eq_ignore_ascii_case(self.image.as_os_str())
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }
}

impl Control for Managed {
    fn start(&self) -> Result<Start, String> {
        self.recheck()?;
        // Recovery returns a handle only for a local driver we already started.
        if !self.started {
            // SAFETY: managed, verified driver handle grants SERVICE_START.
            match unsafe { StartServiceW(*self.handle, None) } {
                Ok(()) => {}
                Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => {
                    return Ok(Start::StartedByPeer);
                }
                Err(e) => return Err(error("StartService", e)),
            }
        }
        // For driver services successful StartService waits for initialization.
        if state(&self.handle)? != SERVICE_RUNNING {
            return Err("PawnIO:DriverNotRunning".into());
        }
        Ok(Start::Owned)
    }

    fn reopen_shared(self) -> Result<(), String> {
        drop(self.handle);
        let scm = manager(SC_MANAGER_CONNECT)?;
        let peer = query(&scm, LOCAL, SERVICE_QUERY_CONFIG)?.ok_or(CHANGED)?;
        if state(&peer)? != SERVICE_RUNNING
            || !config(&peer)?
                .image
                .as_os_str()
                .eq_ignore_ascii_case(self.image.as_os_str())
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), String> {
        let begin = Instant::now();
        let mut status = SERVICE_STATUS::default();
        wait_stopped(
            || {
                self.recheck()?;
                // SAFETY: live locally managed service with SERVICE_STOP rights.
                match unsafe { ControlService(*self.handle, SERVICE_CONTROL_STOP, &mut status) } {
                    Ok(()) => Ok(true),
                    Err(e) if e.code() == ERROR_SERVICE_NOT_ACTIVE.to_hresult() => Ok(true),
                    Err(e) if e.code() == ERROR_SERVICE_CANNOT_ACCEPT_CTRL.to_hresult() => {
                        Ok(false)
                    }
                    Err(e) => Err(error("Stop", e)),
                }
            },
            || state(&self.handle),
            || begin.elapsed(),
            thread::sleep,
        )
    }

    fn delete(&self) -> Result<(), String> {
        self.recheck()?;
        // SAFETY: this handle is a locally managed service with DELETE rights.
        match unsafe { DeleteService(*self.handle) } {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERROR_SERVICE_MARKED_FOR_DELETE.to_hresult() => Ok(()),
            Err(e) => Err(error("DeleteService", e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_stop_waits_for_status_and_times_out_at_three_seconds() {
        use std::cell::Cell;
        let now = Cell::new(Duration::ZERO);
        let mut sends = 0;
        let mut states = [SERVICE_RUNNING, SERVICE_STOP_PENDING, SERVICE_STOPPED].into_iter();
        wait_stopped(
            || {
                sends += 1;
                Ok(true)
            },
            || Ok(states.next().unwrap()),
            || now.get(),
            |step| now.set(now.get() + step),
        )
        .unwrap();
        assert_eq!(sends, 1);
        assert_eq!(now.get(), Duration::from_millis(50));
        now.set(Duration::ZERO);
        let result = wait_stopped(
            || Ok(false),
            || Ok(SERVICE_STOP_PENDING),
            || now.get(),
            |step| now.set(now.get() + step),
        );
        assert_eq!(result.unwrap_err(), "PawnIO:StopTimeout");
        assert_eq!(now.get(), Duration::from_secs(3));
    }

    #[test]
    fn driver_paths_reject_commands_network_and_aliases() {
        let dos = PathBuf::from(r"C:\Program Files\PawnIO\PawnIO.sys");
        for path in [
            r"\??\C:\Program Files\PawnIO\PawnIO.sys",
            r"\\?\C:\Program Files\PawnIO\PawnIO.sys",
            r#""C:\Program Files\PawnIO\PawnIO.sys""#,
        ] {
            assert_eq!(normalize(path).unwrap(), dos);
        }
        for path in [
            r"C:\temp\PawnIO.sys /arg",
            r"C:\temp\fake.sys",
            r"\\server\share\PawnIO.sys",
            r"\\?\GLOBALROOT\Device\PawnIO.sys",
            r"%VAR%\PawnIO.sys",
            r"C:\bad\..\PawnIO.sys",
            r"C:\temp:ads\PawnIO.sys",
        ] {
            assert!(normalize(path).is_err(), "{path}");
        }
    }
}
