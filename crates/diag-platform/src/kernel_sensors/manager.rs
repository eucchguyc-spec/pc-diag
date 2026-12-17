//! One worker owns one opt-in session. Only the exact service handle returned
//! by CreateServiceW can enter the managed cleanup path.
mod ffi;
mod locks;
mod scm;
pub use scm::service_after_shutdown;

use super::{decoders::Decoders, trust::Assets};
use diag_model::{KernelSensorSnapshot, PawnioStatus};
pub(super) use ffi::Modules;
pub(super) use locks::IsabusMutexGuard;
use std::{path::Path, time::SystemTime};

const BLOCKERS: [&str; 8] = [
    "vgk",
    "vgc",
    "EasyAntiCheat",
    "EasyAntiCheat_EOS",
    "BEService",
    "BEDaisy",
    "FACEIT",
    "ACE-BASE",
];

fn detect(mut query: impl FnMut(&str) -> Result<bool, String>) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut failure = None;
    for name in BLOCKERS {
        match query(name) {
            Ok(true) => found.push(name.to_owned()),
            Ok(false) => {}
            Err(reason) => {
                failure.get_or_insert(reason);
            }
        }
    }
    // A confirmed match should still be reported if another query was denied.
    if found.is_empty()
        && let Some(reason) = failure
    {
        return Err(reason);
    }
    Ok(found)
}

pub fn detect_active_anticheat() -> Result<Vec<String>, String> {
    scm::detect_active_anticheat()
}

fn failed(reason: String) -> PawnioStatus {
    PawnioStatus::LoadFailed { reason }
}

fn gate(result: Result<Vec<String>, String>) -> Result<(), PawnioStatus> {
    let detected = result.map_err(failed)?;
    if detected.is_empty() {
        Ok(())
    } else {
        Err(PawnioStatus::BlockedByAntiCheat { detected })
    }
}

trait Control {
    fn start(&self) -> Result<(), String>;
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
        mut check: impl FnMut() -> Result<Vec<String>, String>,
        prepare: impl FnOnce() -> Result<(Option<S>, C), PawnioStatus>,
    ) -> Result<Self, PawnioStatus> {
        gate(check())?;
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
            gate(check())?;
            if let Some(service) = &this.owner {
                service.start().map_err(failed)?;
                gate(check())?;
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

    fn recheck(&mut self, check: impl FnOnce() -> Result<Vec<String>, String>) -> PawnioStatus {
        if self.status.is_active()
            && let Err(reason) = gate(check())
        {
            self.status = match self.shutdown() {
                Ok(()) => reason,
                Err(e) => failed(e),
            };
        }
        self.status.clone()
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
    active: Activation<scm::Created, Modules>,
    decoders: Decoders,
}

impl PawnioSession {
    pub fn open(exe_dir: &Path) -> Result<Self, PawnioStatus> {
        let active = Activation::open(detect_active_anticheat, || {
            let attached = scm::attached_driver().map_err(failed)?;
            let assets = Assets::open(exe_dir, attached.as_deref())?;
            let driver = assets.driver_path().to_owned();
            // Signature verification can take time. Recheck before DLL load
            // and reject service-image changes during validation.
            gate(detect_active_anticheat())?;
            if scm::attached_driver().map_err(failed)? != attached {
                return Err(failed("PawnIO:ServiceChanged".into()));
            }
            let connection = Modules::prepare(assets).map_err(failed)?;
            let owner = if attached.is_none() {
                Some(scm::Created::create(&driver).map_err(failed)?)
            } else {
                None
            };
            Ok((owner, connection))
        })?;
        Ok(Self {
            active,
            decoders: Decoders::default(),
        })
    }

    pub fn status(&self) -> PawnioStatus {
        self.active.status.clone()
    }

    /// A service-only check also runs when live sensor sampling is paused.
    pub fn check_gate(&mut self) -> PawnioStatus {
        self.active.recheck(detect_active_anticheat)
    }

    pub fn poll(&mut self) -> KernelSensorSnapshot {
        let mut snapshot = KernelSensorSnapshot {
            status: self.check_gate(),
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
        if !self.check_gate().is_active() {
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
