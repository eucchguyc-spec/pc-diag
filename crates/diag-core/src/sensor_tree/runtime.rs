//! Latest-only publication keeps rendering independent of slow devices.
//! No hardware handle is cloned or sent between threads.
use super::{SensorTreeCollector, devices::Devices};
use crate::{DiagController, kernel_sensors::Sensors};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};
use diag_model::{PawnioStatus, UnifiedSensorTreeReport as Report};
use std::{
    io,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

fn lock<T>(v: &Mutex<T>) -> MutexGuard<'_, T> {
    v.lock().unwrap_or_else(|e| e.into_inner())
}
fn stopped() -> io::Error {
    io::Error::other("Sensors:WorkerStopped")
}

#[derive(Default)]
struct Published {
    history: SensorTreeCollector,
    latest: Option<Arc<Report>>,
    generation: u64,
    period: Option<Duration>,
    revision: u64,
}
impl Published {
    fn sync(&mut self, id: (u64, PawnioStatus)) {
        if self.generation != id.0 {
            self.generation = id.0;
            self.history.discard_pawnio();
            if let Some(r) = &mut self.latest {
                Arc::make_mut(r).invalidate_kernel(id.1)
            }
        }
    }
    fn reset(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        if let Some(r) = &mut self.latest {
            self.history.seed(Arc::make_mut(r));
        } else {
            self.history.reset_sensor_min_max();
        }
    }
}

#[derive(Default)]
pub(crate) struct TreeMonitor {
    state: Arc<Mutex<Published>>,
    worker: Mutex<Option<Worker>>,
}
impl std::fmt::Debug for TreeMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TreeMonitor")
    }
}

enum Request {
    Schedule { paused: bool },
    Once(Sender<Arc<Report>>),
}
struct Worker {
    tx: Sender<Request>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.tx.send(Request::Schedule { paused: true });
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl TreeMonitor {
    fn sender(&self, sensors: &Arc<Sensors>) -> io::Result<Sender<Request>> {
        let mut slot = lock(&self.worker);
        if let Some(worker) = slot.as_ref()
            && worker.join.as_ref().is_some_and(|j| !j.is_finished())
        {
            return Ok(worker.tx.clone());
        }
        let (tx, rx) = unbounded();
        let state = self.state.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let sensors = sensors.clone();
        let join = thread::Builder::new()
            .name("diag-monitor".into())
            .spawn(move || run(rx, &state, &sensors, &flag))?;
        *slot = Some(Worker {
            tx: tx.clone(),
            stop,
            join: Some(join),
        });
        Ok(tx)
    }

    pub(crate) fn latest(&self, sensors: &Sensors) -> Option<Arc<Report>> {
        let mut state = lock(&self.state);
        state.sync(sensors.identity());
        state.latest.clone()
    }
}

fn run(rx: Receiver<Request>, state: &Mutex<Published>, sensors: &Sensors, stop: &AtomicBool) {
    let mut devices = None;
    let mut last = None::<Instant>;
    while !stop.load(Ordering::Acquire) {
        let period = lock(state).period;
        let msg = match period {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(period) => {
                rx.recv_timeout(last.map_or(Duration::ZERO, |t| period.saturating_sub(t.elapsed())))
            }
        };
        let reply = match msg {
            Err(RecvTimeoutError::Disconnected) => break,
            Ok(Request::Schedule { paused }) => {
                // Retire PDH baselines and GPU handles on their owner thread.
                // Read the specific queued edge, since a quick resume may
                // already have changed state.period before this is processed.
                if paused {
                    devices = None;
                }
                last = None;
                continue;
            }
            Ok(Request::Once(tx)) => Some(tx),
            Err(RecvTimeoutError::Timeout) => None,
        };
        if stop.load(Ordering::Acquire) {
            break;
        }
        let rev = {
            let s = lock(state);
            if reply.is_none() && s.period.is_none() {
                continue;
            }
            s.revision
        };
        let begin = Instant::now();
        let sources = devices.get_or_insert_with(|| Devices::open(sensors));
        if stop.load(Ordering::Acquire) {
            break;
        }
        sources.read(sensors, |mut inputs, generation| {
            let mut s = lock(state);
            // A late sample cannot undo a pause or resurrect pre-reset peaks.
            if reply.is_none() && (s.revision != rev || s.period.is_none()) {
                return;
            }
            let id = sensors.identity();
            if id.0 != generation {
                inputs.kernel = None;
                inputs.status = id.1.clone();
            }
            s.sync(id);
            let report = Arc::new(s.history.collect(inputs));
            s.latest = Some(report.clone());
            if let Some(tx) = &reply {
                let _ = tx.try_send(report);
            }
        });
        // No catch-up loop when a device query takes longer than one interval.
        last = Some(
            if last.is_none() || period.is_some_and(|p| begin.elapsed() >= p) {
                Instant::now()
            } else {
                begin
            },
        );
    }
}

impl DiagController {
    /// Only the Sensors page explicitly starts this sampler. None pauses it
    /// without losing the current sample or extrema.
    pub fn set_sensor_poll_interval_ms(&self, ms: Option<u64>) -> io::Result<()> {
        if !matches!(ms, None | Some(500 | 1000 | 2000)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Sensors:Interval",
            ));
        }
        let period = ms.map(Duration::from_millis);
        if lock(&self.tree.state).period == period {
            return Ok(());
        }
        let tx = self.tree.sender(&self.sensors)?;
        let mut s = lock(&self.tree.state);
        s.period = period;
        s.revision = s.revision.wrapping_add(1);
        tx.send(Request::Schedule {
            paused: period.is_none(),
        })
        .map_err(|_| stopped())
    }
    pub fn latest_sensor_tree(&self) -> Option<Arc<Report>> {
        self.tree.latest(&self.sensors)
    }
    pub fn reset_sensor_min_max(&self) -> Option<Arc<Report>> {
        let mut s = lock(&self.tree.state);
        s.sync(self.sensors.identity());
        s.reset();
        s.latest.clone()
    }
    /// Synchronous request for the CLI. The UI only reads the published Arc.
    pub fn poll_sensor_tree_now(&self) -> io::Result<Arc<Report>> {
        let (tx, rx) = bounded(1);
        self.tree
            .sender(&self.sensors)?
            .send(Request::Once(tx))
            .map_err(|_| stopped())?;
        rx.recv().map_err(|_| stopped())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diag_model::{HardwareSensorNode, SensorGroup, SensorRow, SensorSourceTier};

    #[test]
    fn paused_reset_reseeds_current_values_and_revoked_sessions_cannot_leak() {
        let ctrl = DiagController::new(Default::default(), crate::PortablePaths::new("."));
        let report = Report {
            nodes: vec![HardwareSensorNode {
                groups: vec![SensorGroup {
                    rows: vec![
                        SensorRow {
                            id: "cpu.load.total".into(),
                            min: Some(1.),
                            value: Some(23.),
                            max: Some(86.),
                            ..Default::default()
                        },
                        SensorRow {
                            id: "mb.fan.0".into(),
                            source_tier: SensorSourceTier::PawnIo,
                            min: Some(111.),
                            value: Some(112.),
                            max: Some(145.),
                            is_alert: true,
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            pawnio_status: PawnioStatus::ActiveAttached,
            ..Default::default()
        };
        let old = Arc::new(report);
        {
            let mut s = lock(&ctrl.tree.state);
            s.latest = Some(old.clone());
            s.generation = 1;
        }
        ctrl.set_sensor_poll_interval_ms(None).unwrap();
        let latest = ctrl.reset_sensor_min_max().unwrap();
        let rows = &latest.nodes[0].groups[0].rows;
        assert_eq!((rows[0].min, rows[0].max), (Some(23.), Some(23.)));
        assert_eq!(
            (rows[1].min, rows[1].value, rows[1].max),
            (None, None, None)
        );
        assert!(!rows[1].is_alert);
        assert_eq!(old.nodes[0].groups[0].rows[0].min, Some(1.));
        assert!(ctrl.set_sensor_poll_interval_ms(Some(0)).is_err());
        assert!(lock(&ctrl.tree.worker).is_none());
    }
}
