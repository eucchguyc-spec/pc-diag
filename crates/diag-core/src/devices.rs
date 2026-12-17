//! Single owner of desktop device scans, native subscription and live history.
//! No polling timer. The native notification callback only wakes its debouncer.
mod history;
#[cfg(test)]
mod tests;
use crate::{DiagController, DiagEvent};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use diag_model::DevicesDriversReport as Report;
use diag_platform::devices::{DeviceChangeWatcher, enumerate_devices_and_drivers};
use history::History;
use std::{
    io,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

type Shared = Arc<Report>;
type Latest = Arc<Mutex<Option<Shared>>>;
type Reply = Sender<io::Result<Shared>>;
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}
fn stopped() -> io::Error {
    io::Error::other("Devices:WorkerStopped")
}

fn scan(history: &mut History, enabled: bool) -> io::Result<Shared> {
    let mut report = enumerate_devices_and_drivers()?;
    report.auto_refresh_enabled = enabled;
    let evidence = diag_events::collect_recent_usb_pnp_anomalies();
    Ok(history.merge(report, evidence, enabled))
}

/// A CLI or non-interactive snapshot is never a live listener.
pub fn collect_devices_drivers() -> io::Result<Report> {
    scan(&mut History::default(), false).map(Arc::unwrap_or_clone)
}

struct Subscriber {
    events: Sender<DiagEvent>,
    wake: Box<dyn Fn() + Send + Sync>,
}

enum Command {
    Subscribe(Subscriber),
    Enable(bool),
    Refresh,
    Snapshot(Reply),
    Changed(u64),
    Stop,
}

#[derive(Default)]
pub(crate) struct DeviceMonitor {
    worker: Mutex<Option<Worker>>,
}
impl std::fmt::Debug for DeviceMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceMonitor")
    }
}

struct Worker {
    queue: Sender<Command>,
    latest: Latest,
    stopping: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = self.queue.send(Command::Stop);
        if let Some(join) = self.join.take()
            && join.thread().id() != thread::current().id()
        {
            let _ = join.join();
        }
    }
}

impl Worker {
    fn start() -> io::Result<Self> {
        let (queue, rx) = unbounded();
        let latest = Latest::default();
        let stopping = Arc::new(AtomicBool::new(false));
        let (channel, cache, stop) = (queue.clone(), latest.clone(), stopping.clone());
        let join = thread::Builder::new()
            .name("pc-diag-pnp-refresh".into())
            .spawn(move || {
                let mut actor = Actor::new(channel, cache, stop);
                actor.run(rx, DeviceChangeWatcher::start, scan);
            })?;
        Ok(Self {
            queue,
            latest,
            stopping,
            join: Some(join),
        })
    }
}

impl DeviceMonitor {
    fn send(&self, command: Command) -> io::Result<()> {
        let mut worker = lock(&self.worker);
        if worker.is_none() {
            *worker = Some(Worker::start()?);
        }
        worker
            .as_ref()
            .ok_or_else(stopped)?
            .queue
            .send(command)
            .map_err(|_| stopped())
    }
    pub(crate) fn capture(&self) -> io::Result<Report> {
        let queue = lock(&self.worker).as_ref().map(|w| w.queue.clone());
        let Some(queue) = queue else {
            return collect_devices_drivers();
        };
        // Never wait for a reply while holding the monitor management lock.
        let (tx, rx) = bounded(1);
        queue.send(Command::Snapshot(tx)).map_err(|_| stopped())?;
        rx.recv().map_err(|_| stopped())?.map(|r| (*r).clone())
    }
}

impl DiagController {
    /// Subscribe before the first full desktop snapshot. The initial inventory
    /// is then shared by the page and that snapshot, even during registration.
    pub fn start_device_monitor(
        &self,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Receiver<DiagEvent>> {
        let (events, rx) = unbounded();
        self.devices.send(Command::Subscribe(Subscriber {
            events,
            wake: Box::new(wake),
        }))?;
        Ok(rx)
    }
    pub fn set_device_auto_refresh(&self, enabled: bool) -> io::Result<()> {
        self.devices.send(Command::Enable(enabled))
    }
    pub fn refresh_devices_drivers(&self) -> io::Result<()> {
        self.devices.send(Command::Refresh)
    }
    pub fn latest_devices_drivers(&self) -> Option<Shared> {
        lock(&self.devices.worker)
            .as_ref()
            .and_then(|w| lock(&w.latest).clone())
    }
    pub fn stop_device_monitor(&self) {
        let worker = lock(&self.devices.worker).take();
        drop(worker);
    }
}

struct Actor<W> {
    history: History,
    queue: Sender<Command>,
    latest: Latest,
    stopping: Arc<AtomicBool>,
    listeners: Vec<Subscriber>,
    watcher: Option<W>,
    epoch: u64,
    queued: Arc<AtomicBool>,
    initial: bool,
    requested: bool,
    registration_error: Option<String>,
}

trait Subscription {
    fn unregister(self) -> io::Result<()>;
}
impl Subscription for DeviceChangeWatcher {
    fn unregister(self) -> io::Result<()> {
        self.close()
    }
}

impl<W: Subscription> Actor<W> {
    fn new(queue: Sender<Command>, latest: Latest, stopping: Arc<AtomicBool>) -> Self {
        Self {
            history: History::default(),
            queue,
            latest,
            stopping,
            listeners: vec![],
            watcher: None,
            epoch: 0,
            queued: Arc::new(AtomicBool::new(false)),
            initial: true,
            requested: true,
            registration_error: None,
        }
    }

    fn register(&mut self, register: &mut impl FnMut(Box<dyn Fn() + Send>) -> io::Result<W>) {
        self.epoch = self.epoch.wrapping_add(1);
        self.history.clear_pending();
        self.registration_error = self
            .watcher
            .take()
            .and_then(|w| w.unregister().err())
            .map(|err| format!("Devices:Notifications:{err}"));
        if !self.requested {
            return;
        }
        let tx = self.queue.clone();
        let epoch = self.epoch;
        let queued = Arc::new(AtomicBool::new(false));
        self.queued = queued.clone();
        // At most one refresh waiting behind an active scan. New transitions
        // arriving during enumeration can still schedule the next scan.
        match register(Box::new(move || {
            if !queued.swap(true, Ordering::AcqRel) {
                let _ = tx.try_send(Command::Changed(epoch));
            }
        })) {
            Ok(w) => self.watcher = Some(w),
            Err(e) => self.registration_error = Some(format!("Devices:Notifications:{e}")),
        }
    }

    fn publish(&mut self, result: io::Result<Shared>, reply: Option<Reply>) {
        let mut output = result;
        if let Ok(r) = &mut output {
            if let Some(note) = &self.registration_error {
                let data = Arc::make_mut(r);
                if !data.warnings.contains(note) {
                    data.warnings.push(note.clone());
                }
            }
            *lock(&self.latest) = Some(r.clone());
        }
        let error = output
            .as_ref()
            .err()
            .map(|e| format!("Devices:Refresh:{e}"));
        if let Some(reply) = reply {
            let _ = reply.send(
                output
                    .as_ref()
                    .cloned()
                    .map_err(|e| io::Error::new(e.kind(), e.to_string())),
            );
        }
        self.listeners.retain(|listener| {
            let event = match &output {
                Ok(report) => DiagEvent::DevicesDriversUpdated(report.clone()),
                Err(_) => DiagEvent::Failed(error.clone().unwrap_or_default()),
            };
            // Sleeping UIs can always read the latest Arc on their next wake.
            // A stream of hot-plug events cannot grow the queue indefinitely.
            if listener.events.len() < 8 && listener.events.send(event).is_err() {
                return false;
            }
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (listener.wake)())).is_ok()
        });
    }

    fn run(
        &mut self,
        rx: Receiver<Command>,
        mut register: impl FnMut(Box<dyn Fn() + Send>) -> io::Result<W>,
        mut collect: impl FnMut(&mut History, bool) -> io::Result<Shared>,
    ) {
        while let Ok(cmd) = rx.recv() {
            if self.stopping.load(Ordering::Acquire) {
                break;
            }
            let mut reply = None;
            match cmd {
                Command::Stop => break,
                Command::Subscribe(subscriber) => {
                    self.listeners.push(subscriber);
                    if self.requested && self.watcher.is_none() {
                        self.register(&mut register);
                    } else {
                        let latest = lock(&self.latest).clone();
                        if let Some(report) = latest {
                            self.publish(Ok(report), None);
                            continue;
                        }
                    }
                }
                Command::Enable(on) => {
                    self.requested = on;
                    if self.watcher.is_some() != on || self.registration_error.is_some() {
                        self.register(&mut register);
                    }
                    if !on {
                        let latest = lock(&self.latest).clone();
                        if let Some(mut latest) = latest {
                            let report = Arc::make_mut(&mut latest);
                            report.auto_refresh_enabled = false;
                            report.live_delta = None;
                            report
                                .warnings
                                .retain(|w| !w.starts_with("Devices:Notifications:"));
                            self.publish(Ok(latest), None);
                            continue;
                        }
                    }
                }
                Command::Snapshot(tx) => {
                    if self.initial {
                        self.initial = false;
                        let latest = lock(&self.latest).clone();
                        if let Some(report) = latest {
                            let _ = tx.send(Ok(report));
                            continue;
                        }
                    }
                    reply = Some(tx);
                }
                Command::Changed(epoch) => {
                    if self.epoch != epoch || self.watcher.is_none() {
                        continue;
                    }
                    self.queued.store(false, Ordering::Release);
                }
                Command::Refresh => {}
            }
            let report = collect(&mut self.history, self.watcher.is_some());
            if self.stopping.load(Ordering::Acquire) {
                break;
            }
            self.publish(report, reply);
        }
        // Native callbacks and debounce thread stop before the receiver closes.
        self.watcher.take();
    }
}
