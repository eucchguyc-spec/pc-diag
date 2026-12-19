//! Release native resources before the updater touches installed files.
//! SCM calls can block longer than the polling interval, so the **caller**
//! also needs a deadline. A timed-out teardown has no access to the installer.
use super::{DiagController, Sensors, lock};
use crossbeam_channel::{RecvTimeoutError, bounded};
use diag_updater::service::{AttachedServiceOverwriteDecision, check_attached_service_path};
use std::{
    io,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const RELEASE_LIMIT: Duration = Duration::from_secs(3);
const SHARED_IN_USE: &str =
    "PawnIO:AbortSharedInUse. Close other PawnIO monitoring software and retry.";

struct Lease {
    sensors: Arc<Sensors>,
    armed: bool,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if self.armed {
            lock(&self.sensors.slot).updating = false;
        }
    }
}

impl DiagController {
    /// Keep all clones unable to activate PawnIO from the start of teardown
    /// until the process exits or a failed replacement explicitly releases it.
    pub fn prepare_sensors_for_update(&self, replaces_driver_files: bool) -> io::Result<()> {
        let base = self.paths.base().to_owned();
        self.sensors.prepare(RELEASE_LIMIT, move |was_active| {
            // Always confirm managed teardown. Only legacy packages which
            // can replace a driver image need to inspect external services.
            if !was_active && !replaces_driver_files {
                return Ok(());
            }
            let driver =
                diag_platform::kernel_sensors::service_after_shutdown(replaces_driver_files)
                    .map_err(io::Error::other)?;
            check_service(driver.as_deref(), &base)
        })
    }

    /// A failed install leaves all sensors disabled. Only an explicit request
    /// may start another session, including a fresh service advisory.
    pub fn resume_sensors_after_failed_update(&self) {
        lock(&self.sensors.slot).updating = false;
    }
}

pub(super) fn check_service(
    image: Option<&std::path::Path>,
    base: &std::path::Path,
) -> io::Result<()> {
    if let Some(image) = image {
        let decision = check_attached_service_path(image, base)
            .map_err(|_| io::Error::other("PawnIO:SharedImageUnverified"))?;
        if decision == AttachedServiceOverwriteDecision::AbortSharedInUse {
            return Err(io::Error::other(SHARED_IN_USE));
        }
    }
    Ok(())
}

impl Sensors {
    pub(super) fn prepare(
        self: &Arc<Self>,
        limit: Duration,
        check: impl FnOnce(bool) -> io::Result<()> + Send + 'static,
    ) -> io::Result<()> {
        let start = Instant::now();
        {
            let mut slot = lock(&self.slot);
            if slot.updating {
                return Err(io::Error::other("PawnIO:UpdateInProgress"));
            }
            slot.updating = true;
        }
        let lease = Lease {
            sensors: self.clone(),
            armed: true,
        };
        let (tx, rx) = bounded(1);
        thread::Builder::new()
            .name("diag-pawnio-release".into())
            .spawn(move || {
                let result = (|| {
                    let worker = {
                        let mut slot = lock(&lease.sensors.slot);
                        slot.live = false;
                        slot.worker.take()
                    };
                    // The owner thread itself drops all executors, the DLL,
                    // signed asset pins and SCM handles before the final query.
                    let was_active = match worker {
                        Some(mut worker) => worker.stop()?,
                        None => false,
                    };
                    check(was_active)
                })();
                match result {
                    Ok(()) => {
                        // If the updater has timed out, the failed send drops
                        // the lease, after the actual native release completed.
                        let _ = tx.send(Ok(lease));
                    }
                    Err(e) => {
                        drop(lease);
                        let _ = tx.send(Err(e));
                    }
                }
            })?;
        let mut lease = rx
            .recv_timeout(limit.saturating_sub(start.elapsed()))
            .map_err(|e| match e {
                RecvTimeoutError::Timeout => timeout(),
                RecvTimeoutError::Disconnected => io::Error::other("PawnIO:ReleaseWorkerStopped"),
            })??;
        if start.elapsed() >= limit {
            return Err(timeout());
        }
        // Keep the slot reserved. Drop the Arc without unlocking it here.
        lease.armed = false;
        Ok(())
    }
}

fn timeout() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "PawnIO:StopTimeout")
}
