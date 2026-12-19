use super::{Command, Events, KernelSensorSnapshot, PawnioSession, PawnioStatus, Reading, lock};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use diag_model::{CpuDiagTelemetry, CpuTopologyMap, PawnioAdvisory};
use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// Independent from the visibility of telemetry cards and the sample rate.
const ADVISORY_PERIOD: Duration = Duration::from_secs(1);

pub(super) trait Session: 'static {
    fn status(&self) -> PawnioStatus;
    fn refresh_advisory(&mut self) -> PawnioStatus;
    fn advisory(&self) -> PawnioAdvisory;
    fn poll(&mut self) -> KernelSensorSnapshot;
    fn poll_cpu(&mut self, map: &CpuTopologyMap) -> Option<CpuDiagTelemetry>;
    fn close(&mut self) -> Result<(), String>;
}

impl Session for PawnioSession {
    fn status(&self) -> PawnioStatus {
        PawnioSession::status(self)
    }
    fn refresh_advisory(&mut self) -> PawnioStatus {
        PawnioSession::refresh_advisory(self)
    }
    fn advisory(&self) -> PawnioAdvisory {
        PawnioSession::advisory(self).clone()
    }
    fn poll(&mut self) -> KernelSensorSnapshot {
        PawnioSession::poll(self)
    }
    fn poll_cpu(&mut self, map: &CpuTopologyMap) -> Option<CpuDiagTelemetry> {
        PawnioSession::poll_cpu(self, map)
    }
    fn close(&mut self) -> Result<(), String> {
        PawnioSession::close(self)
    }
}

struct Actor<'a, S> {
    events: &'a Mutex<Events>,
    session: Option<S>,
    // Relative timeouts prevent catch-up bursts after suspend or a slow bus.
    interval: Duration,
    live: bool,
    last_poll: Option<Instant>,
    last_check: Instant,
}

impl<S: Session> Actor<'_, S> {
    fn close(&mut self, status: PawnioStatus) -> io::Result<PawnioStatus> {
        self.last_poll = None;
        if let Some(mut session) = self.session.take()
            && let Err(reason) = session.close()
        {
            lock(self.events).status(PawnioStatus::LoadFailed {
                reason: reason.clone(),
            });
            return Err(io::Error::other(reason));
        }
        let mut events = lock(self.events);
        if status == PawnioStatus::Disabled {
            events.advisory = PawnioAdvisory::default();
        }
        events.status(status.clone());
        Ok(status)
    }

    fn open(
        &mut self,
        open: &impl Fn(&mut PawnioAdvisory) -> Result<S, PawnioStatus>,
    ) -> PawnioStatus {
        let mut warnings = PawnioAdvisory::default();
        let status = if let Some(s) = self.session.as_mut() {
            let status = s.refresh_advisory();
            warnings = s.advisory();
            status
        } else {
            match open(&mut warnings) {
                Ok(session) => {
                    let status = session.status();
                    self.session = Some(session);
                    status
                }
                Err(status) => status,
            }
        };
        self.last_check = Instant::now();
        if !status.is_active() {
            self.session.take();
        }
        let mut events = lock(self.events);
        events.advisory = warnings;
        events.status(status.clone());
        status
    }

    fn read(&mut self, mode: Reading) -> Option<KernelSensorSnapshot> {
        let session = self.session.as_mut()?;
        let sample = session.poll();
        lock(self.events).advisory = session.advisory();
        self.last_check = Instant::now();
        if !sample.status.is_active() {
            // Never publish a stale measurement after an I/O failure.
            let _ = self.close(sample.status);
            return None;
        }
        self.last_poll = Some(self.last_check);
        if mode != Reading::Prime {
            lock(self.events).sample(&sample, mode == Reading::Periodic);
        }
        Some(sample)
    }

    fn next_poll(&self) -> Option<Duration> {
        self.live.then(|| {
            self.last_poll.map_or(Duration::ZERO, |last| {
                self.interval.saturating_sub(last.elapsed())
            })
        })
    }

    fn next(&mut self, rx: &Receiver<Command>) -> Result<Command, RecvTimeoutError> {
        if self.session.is_none() {
            return rx.recv().map_err(|_| RecvTimeoutError::Disconnected);
        }
        let refresh = ADVISORY_PERIOD.saturating_sub(self.last_check.elapsed());
        let wait = self.next_poll().map_or(refresh, |p| p.min(refresh));
        rx.recv_timeout(wait)
    }

    fn tick(&mut self) {
        if self.next_poll() == Some(Duration::ZERO) {
            self.read(Reading::Periodic);
        } else if self.last_check.elapsed() >= ADVISORY_PERIOD
            && let Some(s) = &mut self.session
        {
            let status = s.refresh_advisory();
            lock(self.events).advisory = s.advisory();
            self.last_check = Instant::now();
            if !status.is_active() {
                let _ = self.close(status);
            }
        }
    }
}

pub(super) fn run<S: Session>(
    events: &Mutex<Events>,
    rx: &Receiver<Command>,
    stop: &AtomicBool,
    live: bool,
    interval: Duration,
    open: impl Fn(&mut PawnioAdvisory) -> Result<S, PawnioStatus>,
) -> io::Result<bool> {
    let mut actor = Actor {
        events,
        session: None,
        interval,
        live,
        last_poll: None,
        last_check: Instant::now(),
    };
    loop {
        let event = actor.next(rx);
        if stop.load(Ordering::Acquire) {
            break;
        }
        match event {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Command::Enable(enabled, reply)) => {
                let result = if enabled {
                    Ok(actor.open(&open))
                } else {
                    actor.close(PawnioStatus::Disabled)
                };
                if let Some(tx) = reply {
                    let _ = tx.send(result);
                } else if enabled && !stop.load(Ordering::Acquire) {
                    actor.read(Reading::Manual);
                }
            }
            Ok(Command::Live(enabled)) => {
                if !enabled {
                    actor.last_poll = None;
                } else if !actor.live && actor.last_poll.is_none() && actor.session.is_some() {
                    // The previous energy counter can precede a long pause.
                    // Discard the bridging delta and publish on the next tick.
                    actor.read(Reading::Prime);
                }
                actor.live = enabled;
            }
            Ok(Command::Cpu(_, queued, reply)) if queued.elapsed() >= super::CPU_WAIT => {
                // An expired watchdog request must not turn into native I/O
                // once a blocked sensor query finally returns.
                let _ = reply.try_send(Err(io::ErrorKind::TimedOut.into()));
            }
            Ok(Command::Cpu(map, _, reply)) => {
                let mut data = None;
                if let Some(session) = actor.session.as_mut() {
                    data = session.poll_cpu(&map);
                    lock(events).advisory = session.advisory();
                    let status = session.status();
                    actor.last_check = Instant::now();
                    if !status.is_active() {
                        data = None;
                        let _ = actor.close(status);
                    }
                }
                let _ = reply.send(Ok(data));
            }
            Ok(Command::Poll(reply, mode)) => {
                let reading = actor.read(mode);
                if let Some(tx) = reply {
                    let _ = tx.send(reading);
                }
            }
        }
        // Also enforce deadlines under a continuous stream of UI commands.
        if actor.session.is_some() && !stop.load(Ordering::Acquire) {
            actor.tick();
        }
    }
    let was_active = actor.session.is_some();
    if was_active {
        actor.close(PawnioStatus::Disabled)?;
    }
    Ok(was_active)
}
