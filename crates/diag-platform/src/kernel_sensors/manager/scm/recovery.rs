//! Acquire the portable service only after the SYS, DLL and modules are pinned.
//! Neither an SCM name nor a matching filename alone proves ownership.
use super::*;
use crate::kernel_sensors::trust::verified_missing_local_driver;

const EXISTS: &str = "PawnIO:CreateService:0x80070431";

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Start,
    Attach,
    Rediscover,
    RemoveStale,
    Wait,
    Refuse,
}

fn decide(
    service: &Config,
    status: SERVICE_STATUS_CURRENT_STATE,
    local: &Path,
    missing: impl FnOnce(&Path) -> bool,
) -> Action {
    let image = &service.image;
    let exact = image.as_os_str().eq_ignore_ascii_case(local.as_os_str());
    match status {
        SERVICE_RUNNING if exact => Action::Attach,
        // A new peer might have installed the official version during discovery.
        // Discard the prepared DLL and re-enter discovery and signature checks.
        SERVICE_RUNNING => Action::Rediscover,
        SERVICE_START_PENDING | SERVICE_STOP_PENDING => Action::Wait,
        SERVICE_STOPPED if service.demand && exact => Action::Start,
        SERVICE_STOPPED
            if service.demand
                && image.as_os_str().to_str().is_some_and(|s| {
                    s.to_ascii_lowercase()
                        .ends_with(r"\drivers\pawnio\pawnio.sys")
                })
                && missing(image) =>
        {
            Action::RemoveStale
        }
        _ => Action::Refuse,
    }
}

enum Probe<T> {
    Absent,
    Started(T),
    Shared,
    Retry,
}

fn inspect(scm: &Sc, driver: &Path) -> Result<Probe<Managed>, String> {
    let Some(read) = query(scm, LOCAL, SERVICE_QUERY_CONFIG)? else {
        return Ok(Probe::Absent);
    };
    let cfg = config(&read)?;
    let action = decide(&cfg, state(&read)?, driver, verified_missing_local_driver);
    let rights = match action {
        Action::Attach => return Ok(Probe::Shared),
        Action::Rediscover => return Err(CHANGED.into()),
        Action::Wait => return Ok(Probe::Retry),
        Action::Refuse => return Err(EXISTS.into()),
        Action::Start => SERVICE_START | SERVICE_STOP | DELETE.0,
        Action::RemoveStale => DELETE.0,
    };
    // Retain the read handle to prevent substitution by deleting and
    // recreating the name. Revalidate both configuration and stop state
    // on the newly opened handle with the minimum required extra rights.
    let Some(handle) = query(scm, LOCAL, SERVICE_QUERY_CONFIG | rights)? else {
        return Ok(Probe::Retry);
    };
    if config(&handle)? != cfg
        || decide(&cfg, state(&handle)?, driver, verified_missing_local_driver) != action
    {
        return Ok(Probe::Retry);
    }
    if action == Action::RemoveStale {
        // SAFETY: this is a stopped local template with a missing old SYS,
        // rechecked above. The handle has DELETE rights and never receives STOP.
        unsafe { DeleteService(*handle) }.map_err(|e| error("DeleteStale", e))?;
        return Ok(Probe::Retry);
    }

    // SAFETY: only the verified, pinned local image in its original stopped
    // kernel service can reach this call. The service takes no arguments.
    match unsafe { StartServiceW(*handle, None) } {
        Ok(()) => Ok(Probe::Started(Managed {
            handle,
            image: driver.to_owned(),
            started: true,
        })),
        Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(Probe::Retry),
        Err(e) => Err(error("StartService", e)),
    }
}

// None means read-only reuse. Only an actual create or successful start may
// transfer a service-control handle into Activation's shutdown path.
fn acquire<T>(
    mut open: impl FnMut() -> Result<Probe<T>, String>,
    mut create: impl FnMut() -> Result<T, String>,
    mut wait: impl FnMut(),
) -> Result<Option<T>, String> {
    let mut last = "PawnIO:ServiceTransitionTimeout".to_owned();
    for _ in 0..12 {
        match open() {
            Ok(Probe::Shared) => return Ok(None),
            Ok(Probe::Started(handle)) => return Ok(Some(handle)),
            Ok(Probe::Absent) => match create() {
                Ok(handle) => return Ok(Some(handle)),
                Err(e) if e == EXISTS => {
                    // 1073 between OpenService and CreateService: re-probe now.
                    last = e;
                    continue;
                }
                Err(e) if e.ends_with(":0x80070430") => last = e,
                Err(e) => return Err(e),
            },
            Ok(Probe::Retry) => {}
            Err(e) if e.ends_with(":0x80070430") => last = e,
            Err(e) => return Err(e),
        }
        // All transient handles have been released before waiting on SCM.
        wait();
    }
    Err(last)
}

impl Managed {
    pub(in crate::kernel_sensors::manager) fn acquire(
        driver: &Path,
    ) -> Result<Option<Self>, String> {
        let path = normalize(driver.to_str().ok_or("PawnIO:DriverPath")?)?;
        let scm = manager(SC_MANAGER_CONNECT)?;
        acquire(
            || inspect(&scm, &path),
            || Self::create(&path),
            || thread::sleep(Duration::from_millis(50)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const LOCAL_SYS: &str = r"D:\pc-diag\drivers\pawnio\PawnIO.sys";

    fn action(path: &str, status: SERVICE_STATUS_CURRENT_STATE, missing: bool) -> Action {
        decide(
            &Config {
                image: normalize(path).unwrap(),
                demand: true,
            },
            status,
            Path::new(LOCAL_SYS),
            |_| missing,
        )
    }

    #[test]
    fn same_local_image_starts_only_when_stopped() {
        assert_eq!(action(LOCAL_SYS, SERVICE_RUNNING, false), Action::Attach);
        assert_eq!(action(LOCAL_SYS, SERVICE_STOPPED, false), Action::Start);
        assert_eq!(action(LOCAL_SYS, SERVICE_STOP_PENDING, false), Action::Wait);
        let mut cfg = Config {
            image: normalize(LOCAL_SYS).unwrap(),
            demand: false,
        };
        assert_eq!(
            decide(&cfg, SERVICE_STOPPED, Path::new(LOCAL_SYS), |_| true),
            Action::Refuse
        );
        cfg.demand = true;
        assert_eq!(
            decide(&cfg, SERVICE_RUNNING, Path::new(LOCAL_SYS), |_| panic!()),
            Action::Attach
        );
    }

    #[test]
    fn official_and_external_images_never_receive_management_rights() {
        for path in [
            r"C:\Program Files\PawnIO\PawnIO.sys",
            r"E:\other\PawnIO.sys",
        ] {
            assert_eq!(action(path, SERVICE_RUNNING, false), Action::Rediscover);
            assert_eq!(action(path, SERVICE_STOPPED, true), Action::Refuse);
        }
        let previous = r"E:\old\drivers\pawnio\PawnIO.sys";
        assert_eq!(action(previous, SERVICE_STOPPED, false), Action::Refuse);
        assert_eq!(action(previous, SERVICE_STOPPED, true), Action::RemoveStale);
        assert_eq!(action(previous, SERVICE_RUNNING, true), Action::Rediscover);
    }

    #[test]
    fn create_race_immediately_reopens_and_attaches_or_starts_without_recreate() {
        for started in [false, true] {
            let calls = Cell::new(0);
            let service = acquire(
                || match calls.replace(calls.get() + 1) {
                    0 => Ok(Probe::Absent),
                    2 if started => Ok(Probe::Started(1)),
                    2 => Ok(Probe::Shared),
                    _ => panic!("unexpected OpenService"),
                },
                || {
                    assert_eq!(calls.replace(2), 1);
                    Err("PawnIO:CreateService:0x80070431".to_owned())
                },
                || panic!("must reopen immediately"),
            )
            .unwrap();
            assert_eq!(service, started.then_some(1));
            assert_eq!(calls.get(), 3);
        }
    }

    #[test]
    fn pending_delete_is_bounded_and_denial_never_creates() {
        const RELEASING: &str = "PawnIO:OpenService:pc_diag_pawnio:0x80070430";
        let mut waits = 0;
        let result = acquire::<()>(|| Err(RELEASING.into()), || panic!(), || waits += 1);
        assert_eq!(result.unwrap_err(), RELEASING);
        assert_eq!(waits, 12);
        let denied = "PawnIO:OpenService:pc_diag_pawnio:0x80070005";
        assert_eq!(
            acquire::<()>(|| Err(denied.into()), || panic!(), || panic!()).unwrap_err(),
            denied
        );
        let mut open = [Probe::Retry, Probe::Absent].into_iter();
        assert_eq!(
            acquire(|| Ok(open.next().unwrap()), || Ok(2), || {}).unwrap(),
            Some(2)
        );
    }
}
