//! Controller-scoped PawnIO actor. Library, handles and bus guards are created,
//! used and destroyed on one worker. Only commands and owned data cross threads.
use crate::{DiagController, DiagEvent, TaskProgress};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use diag_model::{CpuDiagTelemetry, CpuTopologyMap};
use diag_model::{KernelSensorSnapshot, PawnioAdvisory, PawnioStatus, SystemSnapshot};
use diag_platform::kernel_sensors::PawnioSession;
use std::{
    io,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;
mod update;
mod worker;

#[derive(Debug, Default)]
pub(crate) struct Sensors {
    // No native work, service calls or reply waits under these locks.
    slot: Mutex<Slot>,
    events: Arc<Mutex<Events>>,
}

#[derive(Debug, Default)]
struct Slot {
    live: bool,
    updating: bool,
    worker: Option<Worker>,
}

#[derive(Debug, Default)]
struct Events {
    advisory: PawnioAdvisory,
    status: PawnioStatus,
    generation: u64,
    subscribers: Vec<Sender<DiagEvent>>,
}

fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(|p| p.into_inner())
}

impl Events {
    fn subscribe(&mut self) -> Receiver<DiagEvent> {
        let (tx, rx) = unbounded();
        if self.status != PawnioStatus::Disabled {
            let _ = tx.send(DiagEvent::KernelSensorStatusChanged(self.status.clone()));
        }
        self.subscribers.push(tx);
        rx
    }

    fn status(&mut self, status: PawnioStatus) {
        if status != self.status {
            self.generation = self.generation.wrapping_add(1);
        }
        self.status = status;
        self.subscribers.retain(|tx| {
            tx.send(DiagEvent::KernelSensorStatusChanged(self.status.clone()))
                .is_ok()
        });
    }

    fn sample(&mut self, sample: &KernelSensorSnapshot, periodic: bool) {
        // A sleeping UI may skip previews. Activation, manual reads and
        // safety transitions are always delivered in order.
        self.subscribers.retain(|tx| {
            (periodic && tx.len() >= 2)
                || tx
                    .send(DiagEvent::KernelSensorSample(Box::new(sample.clone())))
                    .is_ok()
        });
    }
}

type Reply = Sender<io::Result<PawnioStatus>>;
const CPU_WAIT: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    Manual,
    Periodic,
    // Update energy and rate baselines without exposing the paused interval.
    Prime,
}

#[derive(Debug)]
enum Command {
    Enable(bool, Option<Reply>),
    Poll(Option<Sender<Option<KernelSensorSnapshot>>>, Reading),
    Cpu(
        Arc<CpuTopologyMap>,
        Instant,
        Sender<io::Result<Option<CpuDiagTelemetry>>>,
    ),
    Live(bool),
}

#[derive(Debug)]
struct Worker {
    commands: Option<Sender<Command>>,
    stopping: Arc<AtomicBool>,
    join: Option<JoinHandle<io::Result<bool>>>,
}

fn disconnected() -> io::Error {
    io::Error::other("PawnIO:WorkerStopped")
}

impl Worker {
    fn start<S: worker::Session>(
        events: Arc<Mutex<Events>>,
        live: bool,
        interval: Duration,
        open: impl Fn(&mut PawnioAdvisory) -> Result<S, PawnioStatus> + Send + 'static,
    ) -> io::Result<Self> {
        let (tx, rx) = unbounded();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = stopping.clone();
        let join = thread::Builder::new()
            .name("diag-sensors".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    worker::run(&events, &rx, &stop, live, interval, open)
                }));
                result.unwrap_or_else(|_| {
                    lock(&events).status(PawnioStatus::LoadFailed {
                        reason: "PawnIO:WorkerPanic".into(),
                    });
                    Err(io::Error::other("PawnIO:WorkerPanic"))
                })
            })?;
        Ok(Self {
            commands: Some(tx),
            stopping,
            join: Some(join),
        })
    }

    fn send(&self, command: Command) -> io::Result<()> {
        self.commands
            .as_ref()
            .ok_or_else(disconnected)?
            .send(command)
            .map_err(|_| disconnected())
    }

    fn stop(&mut self) -> io::Result<bool> {
        // Disconnect wakes an idle worker. Outstanding commands must not
        // re-open the library once shutdown has begun.
        self.stopping.store(true, Ordering::Release);
        self.commands.take();
        match self.join.take() {
            Some(join) => join.join().map_err(|_| disconnected())?,
            None => Ok(false),
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl Sensors {
    pub(crate) fn identity(&self) -> (u64, PawnioStatus) {
        let current = lock(&self.events);
        (current.generation, current.status.clone())
    }
    pub(crate) fn sample(&self) -> Option<KernelSensorSnapshot> {
        self.read(Reading::Manual)
    }
    pub(crate) fn monitor_sample(&self) -> Option<KernelSensorSnapshot> {
        self.read(Reading::Periodic)
    }
    pub(crate) fn prime_monitor(&self) {
        let _ = self.read(Reading::Prime);
    }
    pub(crate) fn cpu_sample(
        &self,
        topology: &Arc<CpuTopologyMap>,
    ) -> io::Result<Option<CpuDiagTelemetry>> {
        let before = self.identity();
        if !before.1.is_active() {
            return Ok(None);
        }
        let queued = Instant::now();
        let (tx, rx) = bounded(1);
        lock(&self.slot)
            .worker
            .as_ref()
            .ok_or_else(disconnected)?
            .send(Command::Cpu(topology.clone(), queued, tx))?;
        // A missing optional provider is supported. A stalled active provider
        // must never silently remove the thermal guard, even on the first tick.
        let result = rx
            .recv_timeout(CPU_WAIT.saturating_sub(queued.elapsed()))
            .map_err(|e| match e {
                crossbeam_channel::RecvTimeoutError::Timeout => {
                    io::Error::from(io::ErrorKind::TimedOut)
                }
                crossbeam_channel::RecvTimeoutError::Disconnected => disconnected(),
            })??;
        if self.identity() != before {
            return Err(io::Error::other("PawnIO:SessionChanged"));
        }
        Ok(result)
    }
    fn read(&self, mode: Reading) -> Option<KernelSensorSnapshot> {
        if !lock(&self.events).status.is_active() {
            return None;
        }
        let (tx, rx) = bounded(1);
        lock(&self.slot)
            .worker
            .as_ref()?
            .send(Command::Poll(Some(tx), mode))
            .ok()?;
        rx.recv().ok().flatten()
    }
}

impl DiagController {
    /// Subscribe before sending asynchronous requests. Each subscriber receives
    /// its own events; this channel is independent of snapshot and scan jobs.
    pub fn kernel_sensor_events(&self) -> Receiver<DiagEvent> {
        lock(&self.sensors.events).subscribe()
    }

    pub fn pawnio_status(&self) -> PawnioStatus {
        lock(&self.sensors.events).status.clone()
    }

    pub fn pawnio_advisory(&self) -> PawnioAdvisory {
        lock(&self.sensors.events).advisory.clone()
    }

    /// Only the desktop startup path requests this. Inventory, snapshots and
    /// background UI views never implicitly start the driver.
    pub fn request_pawnio_startup(&self) -> io::Result<bool> {
        if !self.config.kernel_sensors.auto_enable {
            return Ok(false);
        }
        self.request_pawnio_enabled(true)?;
        Ok(true)
    }

    fn enable(&self, enabled: bool, reply: Option<Reply>) -> io::Result<()> {
        if enabled {
            self.config.validate()?;
        }
        let mut slot = lock(&self.sensors.slot);
        if slot.updating && enabled {
            return Err(io::Error::other("PawnIO:UpdateInProgress"));
        }
        if slot.worker.is_none() && enabled {
            let base = self.paths.base().to_owned();
            let strict = self.config.kernel_sensors.strict_module_hash_only;
            slot.worker = Some(Worker::start(
                self.sensors.events.clone(),
                slot.live,
                Duration::from_millis(self.config.kernel_sensors.poll_interval_ms),
                move |warnings| PawnioSession::open_with_policy(&base, strict, warnings),
            )?);
        }
        if let Some(worker) = &slot.worker {
            worker.send(Command::Enable(enabled, reply))
        } else {
            let mut events = lock(&self.sensors.events);
            events.advisory = PawnioAdvisory::default();
            events.status(PawnioStatus::Disabled);
            if let Some(tx) = reply {
                let _ = tx.send(Ok(PawnioStatus::Disabled));
            }
            Ok(())
        }
    }

    /// Synchronous CLI path. Disabling acknowledges only after native teardown.
    /// A denied activation is a diagnostic status, not a transport error.
    pub fn set_pawnio_enabled(&self, enabled: bool) -> io::Result<PawnioStatus> {
        let (tx, rx) = bounded(1);
        self.enable(enabled, Some(tx))?;
        rx.recv().map_err(|_| disconnected())?
    }

    /// UI path. A successful open also publishes the first reading.
    pub fn request_pawnio_enabled(&self, enabled: bool) -> io::Result<()> {
        self.enable(enabled, None)
    }

    /// Only controls refreshes. Showing a view cannot implicitly open PawnIO.
    pub fn set_kernel_sensor_polling(&self, live: bool) -> io::Result<()> {
        let mut slot = lock(&self.sensors.slot);
        if slot.updating && live {
            return Err(io::Error::other("PawnIO:UpdateInProgress"));
        }
        if live != slot.live {
            if let Some(worker) = &slot.worker {
                worker.send(Command::Live(live))?;
            }
            slot.live = live;
        }
        Ok(())
    }

    pub fn request_kernel_sensor_poll(&self) -> io::Result<()> {
        if let Some(worker) = &lock(&self.sensors.slot).worker {
            worker.send(Command::Poll(None, Reading::Manual))?;
        }
        Ok(())
    }

    pub fn poll_kernel_sensors_now(&self) -> Option<KernelSensorSnapshot> {
        self.sensors.sample()
    }

    /// Collect available modules without activating an idle driver.
    pub fn collect_full_snapshot(
        &self,
        progress: Option<Sender<TaskProgress>>,
    ) -> io::Result<SystemSnapshot> {
        let report = crate::capture::collect(
            &self.config,
            false,
            &AtomicBool::new(false),
            Some((&self.sensors, &self.tree, &self.devices)),
            |p| {
                if let Some(tx) = &progress {
                    let _ = tx.try_send(p);
                }
            },
        )?;
        Ok(self.ram.attach(self.cpu.attach(report)))
    }
}
