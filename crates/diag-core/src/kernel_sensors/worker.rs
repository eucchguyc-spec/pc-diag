use super::{Command, Events, KernelSensorSnapshot, PawnioSession, PawnioStatus, Reading, lock};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use diag_model::{CpuDiagTelemetry, CpuTopologyMap};
use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// Independent from the visibility of telemetry cards and the sample rate.
const GUARD_PERIOD: Duration = Duration::from_secs(1);

pub(super) trait Session: 'static {
    fn status(&self) -> PawnioStatus;
    fn check_gate(&mut self) -> PawnioStatus;
    fn poll(&mut self) -> KernelSensorSnapshot;
    fn poll_cpu(&mut self, map: &CpuTopologyMap) -> Option<CpuDiagTelemetry>;
    fn close(&mut self) -> Result<(), String>;
}

impl Session for PawnioSession {
    fn status(&self) -> PawnioStatus {
        PawnioSession::status(self)
    }
    fn check_gate(&mut self) -> PawnioStatus {
        PawnioSession::check_gate(self)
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
        lock(self.events).status(status.clone());
        Ok(status)
    }

    fn open(&mut self, open: &impl Fn() -> Result<S, PawnioStatus>) -> PawnioStatus {
        let status = if let Some(s) = self.session.as_mut() {
            s.check_gate()
        } else {
            match open() {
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
        lock(self.events).status(status.clone());
        status
    }

    fn read(&mut self, mode: Reading) -> Option<KernelSensorSnapshot> {
        let sample = self.session.as_mut()?.poll();
        self.last_check = Instant::now();
        if !sample.status.is_active() {
            // The native gate closed the session. Never emit a stale reading
            // or silently retry a blocked driver when the gate later clears.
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
        let gate = GUARD_PERIOD.saturating_sub(self.last_check.elapsed());
        let wait = self.next_poll().map_or(gate, |p| p.min(gate));
        rx.recv_timeout(wait)
    }

    fn tick(&mut self) {
        if self.next_poll() == Some(Duration::ZERO) {
            self.read(Reading::Periodic);
        } else if self.last_check.elapsed() >= GUARD_PERIOD
            && let Some(s) = &mut self.session
        {
            let status = s.check_gate();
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
    open: impl Fn() -> Result<S, PawnioStatus>,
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
