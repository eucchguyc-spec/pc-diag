//! Native, non-elevated IPv4 diagnostics. An ordered queue of overlapping
//! event-based probes keeps slow/unresponsive targets off the send clock.

mod cpu;
mod echo;
mod local;
mod route;
pub use route::{detect, preview};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use diag_model::{ActiveNetworkMedium, PingLocalSnapshot, PingRoute, PingSample, PingTestConfig};
use echo::Echo;
use std::{
    collections::VecDeque,
    net::Ipv4Addr,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A gateway can answer before the NIC worker runs. Keep its one-shot
/// observation channel through multiple poll slices, never beyond the
/// shortest supported sample interval. A dropped query means unknown.
struct Observation {
    rx: Receiver<PingLocalSnapshot>,
    expires: Instant,
}

impl Observation {
    fn poll(&self, end: Instant) -> Option<PingLocalSnapshot> {
        let wait = end
            .min(self.expires)
            .saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(wait) {
            Ok(snapshot) => Some(snapshot),
            Err(RecvTimeoutError::Timeout) if Instant::now() < self.expires => None,
            Err(_) => Some(PingLocalSnapshot::default()),
        }
    }
}

struct Sweep {
    echoes: Vec<Echo>,
    sample: PingSample,
    local: Option<Observation>,
    cpu: (Option<f64>, Option<f64>),
}

impl Sweep {
    fn new(targets: &[Ipv4Addr]) -> Result<Self, String> {
        let echoes = targets
            .iter()
            .copied()
            .map(Echo::open)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            echoes,
            sample: PingSample::default(),
            local: None,
            cpu: (None, None),
        })
    }

    fn start(
        &mut self,
        seq: u64,
        timeout: u32,
        cpu: &mut cpu::Cpu,
        requests: &Sender<local::Request>,
    ) -> Result<(), String> {
        let sent = Instant::now();
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        for echo in &mut self.echoes {
            echo.start(seq, timeout)?;
        }
        self.sample = PingSample {
            seq,
            timestamp_ms,
            ..Default::default()
        };
        let (tx, rx) = bounded(1);
        self.local = requests.try_send((sent, tx)).ok().map(|()| Observation {
            rx,
            expires: sent + Duration::from_millis(80),
        });
        self.cpu = cpu.sample();
        Ok(())
    }

    fn collect(&mut self, wait: Duration) -> Result<Option<PingLocalSnapshot>, String> {
        let end = Instant::now() + wait;
        for echo in &mut self.echoes {
            let remaining = end.saturating_duration_since(Instant::now());
            // Round up the final sub-millisecond wait instead of busy-polling.
            if !echo.poll(remaining.as_nanos().div_ceil(1_000_000) as u32)? {
                return Ok(None);
            }
        }
        self.sample.gateway_rtt_ms = self.echoes[0].rtt;
        self.sample.public_rtt_ms = self.echoes[1].rtt;
        self.sample.custom_rtt_ms = self.echoes.get(2).and_then(|e| e.rtt);
        let mut snapshot = match &self.local {
            Some(local) => match local.poll(end) {
                Some(snapshot) => snapshot,
                None => return Ok(None),
            },
            None => PingLocalSnapshot::default(),
        };
        self.local = None;
        (snapshot.cpu_total_pct, snapshot.cpu_max_core_pct) = self.cpu;
        Ok(Some(snapshot))
    }
}

fn window(config: &PingTestConfig) -> usize {
    // Two spare slots accommodate timer rounding and scheduler jitter.
    (config.timeout_ms().div_ceil(config.interval_ms) + 2) as usize
}

fn next_tick(due: Instant, now: Instant, period: Duration) -> Instant {
    if now.duration_since(due) >= period {
        now + period
    } else {
        due + period
    }
}

/// Each row describes the instant of submission, not a later timeout.
/// Finishing drains replies, whereas cancelling discards outstanding rows.
/// Zero duration captures continuously. At most 30 endpoints are active.
pub fn capture(
    config: &PingTestConfig,
    route: &PingRoute,
    duration_secs: u64,
    cancel: &AtomicBool,
    finish: &AtomicBool,
    mut emit: impl FnMut(PingSample, PingLocalSnapshot),
) -> Result<(), String> {
    config.validate().map_err(|e| e.to_string())?;
    if cancel.load(Ordering::Acquire) || finish.load(Ordering::Acquire) {
        return Ok(());
    }
    let primary = [
        route::address(&route.gateway)?,
        route::address(&route.public_ip)?,
    ];
    let mut targets = primary.to_vec();
    if let Some(ip) = &route.custom_ip {
        targets.push(route::address(ip)?);
    }
    let interval = Duration::from_millis(u64::from(config.interval_ms));
    let duration = Duration::from_secs(duration_secs);
    let mut cpu = cpu::Cpu::new();
    let mut idle = (0..window(config))
        .map(|_| Sweep::new(&targets))
        .collect::<Result<Vec<_>, _>>()?;
    let mut active = VecDeque::with_capacity(idle.len());
    thread::scope(|scope| {
        let (tx, rx) = bounded(1);
        // A slow radio provider may drop an observation. It never delays
        // the next echo. The scoped worker exits as soon as tx drops.
        thread::Builder::new()
            .name("diag-ping-interface".into())
            .spawn_scoped(scope, move || local::observe(route, primary, rx, interval))
            .map_err(|e| e.to_string())?;
        // Prime CPU deltas before starting the test clock.
        thread::sleep(Duration::from_millis(80));
        let start = Instant::now();
        let mut due = start;
        let mut seq = 0;
        while !cancel.load(Ordering::Acquire) {
            let now = Instant::now();
            let drain = finish.load(Ordering::Acquire)
                || (!duration.is_zero() && now.duration_since(start) >= duration);
            if !drain
                && now >= due
                && let Some(mut sweep) = idle.pop()
            {
                seq += 1;
                sweep.start(seq, config.timeout_ms(), &mut cpu, &tx)?;
                active.push_back(sweep);
                due = next_tick(due, now, interval);
            }
            let mut wait = Duration::from_millis(20);
            if !drain && !idle.is_empty() {
                wait = wait.min(due.saturating_duration_since(Instant::now()));
            }
            if let Some(mut oldest) = active.pop_front() {
                if let Some(snapshot) = oldest.collect(wait)? {
                    if !cancel.load(Ordering::Acquire) {
                        emit(std::mem::take(&mut oldest.sample), snapshot);
                    }
                    idle.push(oldest);
                } else {
                    active.push_front(oldest);
                }
            } else if drain {
                break;
            } else {
                thread::sleep(wait);
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_overlapping_windows_for_all_supported_intervals() {
        for (interval, timeout, rows) in [
            (100, 800, 10),
            (200, 800, 6),
            (500, 1500, 5),
            (1000, 1500, 4),
        ] {
            let cfg = PingTestConfig {
                interval_ms: interval,
                ..Default::default()
            };
            assert_eq!(cfg.timeout_ms(), timeout);
            assert_eq!(window(&cfg), rows);
        }
    }

    #[test]
    fn timer_lateness_does_not_accumulate_or_cause_a_catch_up_burst() {
        let tick = Instant::now();
        let dt = Duration::from_millis(100);
        assert_eq!(
            next_tick(tick, tick + Duration::from_millis(3), dt),
            tick + dt
        );
        assert_eq!(next_tick(tick, tick + dt * 5, dt), tick + dt * 6);
    }

    #[test]
    fn immediate_echo_keeps_the_same_sweeps_late_radio_sample() {
        let (tx, rx) = bounded(1);
        let observation = Observation {
            rx,
            expires: Instant::now() + Duration::from_secs(30),
        };
        assert!(observation.poll(Instant::now()).is_none());
        let medium = ActiveNetworkMedium::Wifi {
            name: "Wi-Fi".into(),
            ssid: None,
            rssi_dbm: Some(-61),
            link_speed_mbps: Some(866),
        };
        tx.send(PingLocalSnapshot {
            medium: medium.clone(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(observation.poll(Instant::now()).unwrap().medium, medium);
        let (_tx, rx) = bounded(1);
        let expired = Observation {
            rx,
            expires: Instant::now(),
        };
        assert_eq!(
            expired.poll(Instant::now()),
            Some(PingLocalSnapshot::default())
        );
    }

    #[test]
    fn cancellation_before_start_creates_no_native_endpoint() {
        capture(
            &PingTestConfig::default(),
            &PingRoute::default(),
            0,
            &AtomicBool::new(true),
            &AtomicBool::new(false),
            |_, _| panic!("cancelled"),
        )
        .unwrap();
    }
}
