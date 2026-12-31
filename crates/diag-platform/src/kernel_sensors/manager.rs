//! One worker owns one opt-in session. Only newly created services or verified
//! stopped local services successfully started here enter managed cleanup.
mod ffi;
mod locks;
mod scm;
pub use scm::service_after_shutdown;

use super::{decoders::Decoders, trust::Assets};
use diag_model::{KernelSensorSnapshot, PawnioAdvisory, PawnioStatus};
pub(super) use ffi::Modules;
pub(super) use locks::IsabusMutexGuard;
use std::{path::Path, time::SystemTime};

const MONITORED_SERVICES: [&str; 8] = [
    "vgk",
    "vgc",
    "EasyAntiCheat",
    "EasyAntiCheat_EOS",
    "BEService",
    "BEDaisy",
    "FACEIT",
    "ACE-BASE",
];

fn detect(mut query: impl FnMut(&str) -> Result<bool, String>) -> PawnioAdvisory {
    let mut report = PawnioAdvisory::default();
    let mut gaps = Vec::new();
    for name in MONITORED_SERVICES {
        match query(name) {
            Ok(true) => report.detected_anti_cheats.push(name.to_owned()),
            Ok(false) => {}
            Err(reason) => gaps.push(format!("{name} ({reason})")),
        }
    }
    // A running service and a different, inaccessible service can coexist.
    report.detection_error = (!gaps.is_empty()).then(|| gaps.join(" / "));
    report
}

fn failed(reason: String) -> PawnioStatus {
    if reason.ends_with(":0x80070005") || reason.ends_with(":0x800702E4") {
        return PawnioStatus::RequiresElevation;
    }
    PawnioStatus::LoadFailed { reason }
}

/// Read service status only. Neither matches nor incomplete coverage are a
/// substitute for the operating system's actual device access decision.
pub fn pawnio_advisory() -> PawnioAdvisory {
    scm::detect_active_anticheat().unwrap_or_else(|reason| PawnioAdvisory {
        detection_error: Some(reason),
        ..Default::default()
    })
}

enum Start {
    Owned,
    StartedByPeer,
}
trait Control {
    fn start(&self) -> Result<Start, String>;
    fn reopen_shared(self) -> Result<(), String>;
    fn stop(&self) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}
trait Connection {
    fn connect(&mut self) -> Result<(), String>;
    fn disconnect(&mut self) -> Result<(), String>;
}

// Never derive ownership from a status string, service name or service lookup.
// Attached sessions hold no service-control capability.
struct Activation<S: Control, C: Connection> {
    owner: Option<S>,
    connection: Option<C>,
    status: PawnioStatus,
}

impl<S: Control, C: Connection> Activation<S, C> {
    fn open(
        warnings: &mut PawnioAdvisory,
        check: impl FnOnce() -> PawnioAdvisory,
        prepare: impl FnOnce() -> Result<(Option<S>, C), PawnioStatus>,
    ) -> Result<Self, PawnioStatus> {
        *warnings = check();
        let (owner, connection) = prepare()?;
        // Establish Drop before the first fallible operation on a new service.
        let mut this = Self {
            status: if owner.is_some() {
                PawnioStatus::ActiveManaged
            } else {
                PawnioStatus::ActiveAttached
            },
            owner,
            connection: Some(connection),
        };
        let opened = (|| {
            if let Some(service) = &this.owner
                && matches!(service.start().map_err(failed)?, Start::StartedByPeer)
            {
                // Relinquish teardown rights *before* any fallible re-probe.
                // A losing creator must never stop another session's driver.
                let control = this
                    .owner
                    .take()
                    .ok_or_else(|| failed(scm::CHANGED.into()))?;
                control.reopen_shared().map_err(failed)?;
                this.status = PawnioStatus::ActiveAttached;
            }
            this.connection
                .as_mut()
                .ok_or_else(|| failed("PawnIO:ConnectionClosed".into()))?
                .connect()
                .map_err(failed)
        })();
        if let Err(reason) = opened {
            this.shutdown().map_err(failed)?;
            return Err(reason);
        }
        Ok(this)
    }

    fn shutdown(&mut self) -> Result<(), String> {
        let Some(mut connection) = self.connection.take() else {
            return Ok(());
        };
        self.status = PawnioStatus::Disabled;
        // Always drain executors before STOP and attempt DeleteService even
        // after failure. Keep the signed files pinned throughout teardown.
        let mut failures = Vec::new();
        if let Err(e) = connection.disconnect() {
            failures.push(e);
        }
        if let Some(driver) = self.owner.take() {
            if let Err(e) = driver.stop() {
                failures.push(e);
            }
            if let Err(e) = driver.delete() {
                failures.push(e);
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join(" / "))
        }
    }
}

impl<S: Control, C: Connection> Drop for Activation<S, C> {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

pub struct PawnioSession {
    active: Activation<scm::Managed, Modules>,
    decoders: Decoders,
    warnings: PawnioAdvisory,
    checked: std::time::Instant,
}

/// Passive UI inventory never maps a DLL, opens a device or starts a service.
pub fn inspect_pawnio(exe_dir: &Path) -> PawnioStatus {
    let inventory = || {
        let attached = scm::attached_driver().map_err(failed)?;
        let assets = Assets::discover(exe_dir, attached.as_deref())?;
        Ok(assets.readiness(true))
    };
    inventory().unwrap_or_else(|status| status)
}

fn prepare_connection(assets: Assets, attached: Option<&Path>) -> Result<Modules, PawnioStatus> {
    // Discovery may take time. Recheck the selected service image
    // immediately before mapping the verified library.
    if scm::attached_driver().map_err(failed)?.as_deref() != attached {
        return Err(failed(scm::CHANGED.into()));
    }
    Modules::prepare(assets).map_err(failed)
}

fn check_endpoint(assets: Assets, attached: Option<&Path>) -> Result<(), PawnioStatus> {
    if assets.managed_driver().is_some() {
        return Ok(());
    }
    let mut modules = prepare_connection(assets, attached)?;
    probe_connection(&mut modules)
}

fn probe_connection(connection: &mut impl Connection) -> Result<(), PawnioStatus> {
    let result = connection.connect();
    connection.disconnect().map_err(failed)?;
    result.map_err(failed)
}

/// Explicit CLI check of the installed endpoint only. No module load,
/// sensor I/O, portable service creation, stop or delete.
pub fn probe_pawnio(exe_dir: &Path) -> PawnioStatus {
    let probe = || {
        let attached = scm::attached_driver().map_err(failed)?;
        let assets = Assets::discover(exe_dir, attached.as_deref())?;
        let status = assets.readiness(true);
        check_endpoint(assets, attached.as_deref())?;
        Ok(status)
    };
    probe().unwrap_or_else(|status| status)
}

impl PawnioSession {
    pub fn open(exe_dir: &Path) -> Result<Self, PawnioStatus> {
        Self::open_with_policy(exe_dir, false, &mut PawnioAdvisory::default())
    }

    pub fn open_with_policy(
        exe_dir: &Path,
        strict: bool,
        warnings: &mut PawnioAdvisory,
    ) -> Result<Self, PawnioStatus> {
        let mut system = None;
        let mut custom = Vec::new();
        let mut prepare = || {
            let attached = scm::attached_driver().map_err(failed)?;
            let assets = Assets::discover(exe_dir, attached.as_deref())?;
            custom = assets.custom_modules();
            match assets.readiness(strict) {
                PawnioStatus::ReadySystem { .. } | PawnioStatus::ReadyPortableLocal { .. } => {}
                status => {
                    check_endpoint(assets, attached.as_deref())?;
                    return Err(status);
                }
            }
            system = assets.active_system();
            let driver = assets.managed_driver().map(Path::to_owned);
            let connection = prepare_connection(assets, attached.as_deref())?;
            let owner = match driver {
                Some(path) => scm::Managed::acquire(&path).map_err(failed)?,
                None => None,
            };
            Ok((owner, connection))
        };
        let active = Activation::open(warnings, pawnio_advisory, || {
            // A concurrent creator may publish a new system endpoint. Never
            // carry over an earlier DLL, image trust decision or service handle.
            match prepare() {
                Err(PawnioStatus::LoadFailed { reason })
                    if reason == scm::CHANGED || reason.ends_with(":0x80070430") =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    prepare()
                }
                result => result,
            }
        });
        warnings.custom_modules = custom;
        let mut active = active?;
        if let Some(status) = system {
            active.status = status;
        }
        Ok(Self {
            active,
            decoders: Decoders::default(),
            warnings: warnings.clone(),
            checked: std::time::Instant::now(),
        })
    }

    pub fn status(&self) -> PawnioStatus {
        self.active.status.clone()
    }

    pub fn advisory(&self) -> &PawnioAdvisory {
        &self.warnings
    }

    /// Refresh an advisory periodically, including when sampling is paused.
    pub fn refresh_advisory(&mut self) -> PawnioStatus {
        if self.checked.elapsed() >= std::time::Duration::from_secs(1) {
            let mut current = pawnio_advisory();
            current.custom_modules = std::mem::take(&mut self.warnings.custom_modules);
            self.warnings = current;
            self.checked = std::time::Instant::now();
        }
        self.status()
    }

    pub fn poll(&mut self) -> KernelSensorSnapshot {
        let mut snapshot = KernelSensorSnapshot {
            status: self.refresh_advisory(),
            advisory: self.warnings.clone(),
            sampled_at_utc: SystemTime::now().into(),
            ..Default::default()
        };
        if snapshot.status.is_active()
            && let Some(modules) = self.active.connection.as_mut()
        {
            self.decoders.sample(modules, &mut snapshot);
            // A busy bus makes no load attempt. Only a real failure of every
            // attempted module can invalidate an otherwise open connection.
            if let Some(reason) = modules.load_failure() {
                let failure = self.active.shutdown().err().unwrap_or(reason);
                self.active.status = failed(failure);
                return KernelSensorSnapshot {
                    status: self.active.status.clone(),
                    sampled_at_utc: snapshot.sampled_at_utc,
                    ..Default::default()
                };
            }
        }
        snapshot
    }

    pub fn close(&mut self) -> Result<(), String> {
        self.active.shutdown()
    }

    /// Read only processor registers through this existing session. No bus
    /// discovery, fan-controller probing, disk queries or implicit activation.
    pub fn poll_cpu(
        &mut self,
        map: &diag_model::CpuTopologyMap,
    ) -> Option<diag_model::CpuDiagTelemetry> {
        if !self.refresh_advisory().is_active() {
            return None;
        }
        let modules = self.active.connection.as_mut()?;
        let result = self.decoders.diagnostic(modules, map);
        if let Some(reason) = modules.load_failure() {
            let failure = self.active.shutdown().err().unwrap_or(reason);
            self.active.status = failed(failure);
            return None;
        }
        Some(result)
    }
}

#[cfg(test)]
mod tests;
