//! A pass transfers exactly one test range, split across scoped workers.
//! Startup, allocations, shaping the data and draining on error are untimed.
use super::{
    Random, cancelled,
    iocp::{Queue, Slots, Target},
};
use crate::grading::Reservoir;
use crossbeam_channel::{RecvTimeoutError, bounded};
use diag_model::{BenchDataPattern, BenchMetric, BenchProfileKind};
use std::{
    io,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(super) struct Pass {
    pub profile: BenchProfileKind,
    pub writing: bool,
    pub bytes: u64,
    pub pattern: BenchDataPattern,
    pub seed: u64,
    pub threads: u32,
    #[cfg(test)]
    pub cancel_on_full_queue: bool,
}

impl Pass {
    fn blocks(self) -> u64 {
        self.bytes / u64::from(self.profile.block_bytes())
    }

    fn worker_count(self, worker: u32) -> u64 {
        let n = u64::from(self.threads);
        self.blocks() / n + u64::from(u64::from(worker) < self.blocks() % n)
    }

    pub(super) fn offsets(self, worker: u32) -> impl Iterator<Item = u64> {
        let mut rng = Random::new(self.seed, worker);
        (0..self.worker_count(worker)).map(move |index| {
            let block = if self.profile.is_random() {
                // Each worker samples over the whole range, not a local shard.
                rng.next() % self.blocks()
            } else {
                index * u64::from(self.threads) + u64::from(worker)
            };
            block * u64::from(self.profile.block_bytes())
        })
    }
}

struct Control<'a> {
    cancel: &'a AtomicBool,
    stopped: AtomicBool,
    paused: AtomicBool,
}

impl Control<'_> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
            Err(cancelled())
        } else {
            Ok(())
        }
    }
}

// Also stop siblings if a worker panics, or a progress callback unwinds
// while workers are sleeping for a thermal pause.
struct StopOnFailure<'a>(Option<&'a AtomicBool>);
impl Drop for StopOnFailure<'_> {
    fn drop(&mut self) {
        if let Some(flag) = self.0 {
            flag.store(true, Ordering::Release);
        }
    }
}

#[repr(align(64))]
#[derive(Default)]
struct Counter(AtomicU64);

#[derive(Default)]
struct Stats {
    latency: Reservoir,
    sum_us: f64,
    elapsed: Duration,
}

impl Stats {
    fn merge(all: Vec<Self>, pass: Pass) -> io::Result<BenchMetric> {
        let mut sum_us = 0.;
        let mut samples = Vec::new();
        let mut count = 0;
        let mut elapsed = Duration::ZERO;
        for worker in all {
            elapsed = elapsed.max(worker.elapsed);
            sum_us += worker.sum_us;
            // Each shard has the same operation count (+/- one operation).
            samples.extend_from_slice(worker.latency.samples());
            count += worker.latency.seen();
        }
        if count != pass.blocks() || samples.is_empty() || elapsed.is_zero() {
            return Err(io::Error::other("Bench:IncompletePass"));
        }
        let rank = (samples.len() * 99).div_ceil(100) - 1;
        let p99 = *samples.select_nth_unstable_by(rank, f64::total_cmp).1;
        let secs = elapsed.as_secs_f64();
        Ok(BenchMetric {
            bytes_transferred: pass.bytes,
            elapsed_ms: elapsed.as_millis().max(1) as u64,
            mb_per_sec: pass.bytes as f64 / 1_000_000. / secs,
            iops: count as f64 / secs,
            latency_avg_us: sum_us / count as f64,
            latency_p99_us: p99,
        })
    }
}

fn transfer(
    mut queue: Queue<'_>,
    pass: Pass,
    worker: u32,
    control: &Control<'_>,
    start: Instant,
    counter: &Counter,
    mut data: Stats,
) -> io::Result<Stats> {
    let mut offsets = pass.offsets(worker).peekable();
    let mut idle = Duration::ZERO;
    while offsets.peek().is_some() {
        control.check()?;
        if control.paused.load(Ordering::Acquire) {
            // Only subtract time spent fully idle. In-flight work always counts.
            let begin = Instant::now();
            while control.paused.load(Ordering::Acquire) {
                control.check()?;
                thread::sleep(Duration::from_millis(10));
            }
            idle += begin.elapsed();
        }
        for i in 0..pass.profile.queue_depth() as usize {
            control.check()?;
            let Some(offset) = offsets.next() else { break };
            queue.submit(i, offset)?;
        }
        while queue.pending() != 0 {
            #[cfg(test)]
            if pass.cancel_on_full_queue
                && worker == 0
                && queue.pending() == pass.profile.queue_depth() as usize
            {
                control.cancel.store(true, Ordering::Release);
            }
            control.check()?;
            let Some((index, latency)) = queue.receive()? else {
                continue;
            };
            let us = latency.as_secs_f64() * 1_000_000.;
            data.latency.push(us);
            data.sum_us += us;
            counter.0.store(
                data.latency.seen() * u64::from(pass.profile.block_bytes()),
                Ordering::Relaxed,
            );
            if !control.paused.load(Ordering::Acquire)
                && let Some(offset) = offsets.next()
            {
                control.check()?;
                queue.submit(index, offset)?;
            }
        }
    }
    data.elapsed = start.elapsed().saturating_sub(idle);
    Ok(data)
}

pub(super) fn measure(
    target: &Target,
    pass: Pass,
    cancel: &AtomicBool,
    mut tick: impl FnMut(u64, f64, &AtomicBool) -> io::Result<()>,
) -> io::Result<BenchMetric> {
    let control = Control {
        cancel,
        stopped: AtomicBool::new(false),
        paused: AtomicBool::new(false),
    };
    let mut storage = Vec::new();
    for worker in 0..pass.threads {
        control.check()?;
        let rng = (pass.writing && pass.pattern == BenchDataPattern::RandomIncompressible)
            .then(|| Random::new(!pass.seed, worker));
        storage.push((
            Counter::default(),
            Slots::new(
                pass.profile.queue_depth(),
                pass.profile.block_bytes(),
                pass.threads,
                rng,
            )?,
        ));
    }
    // All allocations remain in this frame until the scoped threads have joined.
    let mut results = Vec::new();
    thread::scope(|scope| -> io::Result<()> {
        let n = storage.len();
        let (ready, ready_rx) = bounded(n);
        let (go, go_rx) = bounded(n);
        let (exited, exit_rx) = bounded::<()>(0);
        let mut handles = Vec::with_capacity(n);
        let mut shutdown = StopOnFailure(Some(&control.stopped));
        let mut counters = Vec::<&Counter>::new();
        for (id, (counter, slots)) in storage.iter_mut().enumerate() {
            let counter: &Counter = counter;
            counters.push(counter);
            let ready = ready.clone();
            let go = go_rx.clone();
            let worker_alive = exited.clone();
            let control = &control;
            handles.push(
                thread::Builder::new()
                    .name(format!("bench-{id}"))
                    .spawn_scoped(scope, move || {
                        let _alive = worker_alive;
                        let mut abort = StopOnFailure(Some(&control.stopped));
                        let queue = Queue::new(target, pass.writing, slots)?;
                        let stats = Stats::default();
                        ready.send(()).map_err(|_| cancelled())?;
                        drop(ready);
                        let start = go.recv().map_err(|_| cancelled())?;
                        let stats =
                            transfer(queue, pass, id as u32, control, start, counter, stats)?;
                        abort.0 = None;
                        Ok(stats)
                    })?,
            );
        }
        drop(ready);
        drop(exited);
        drop(go_rx);
        // An initialization error closes ready_rx early. Dropping go wakes
        // every other worker even on a failed spawn or coordinator unwind.
        let initialized = ready_rx.iter().count() == n;
        let mut last = Instant::now();
        let mut previous = 0;
        if initialized {
            for _ in 0..n {
                if go.send(last).is_err() {
                    break;
                }
            }
        }
        drop(go);
        while let Err(RecvTimeoutError::Timeout) = exit_rx.recv_timeout(Duration::from_millis(100))
        {
            if control.check().is_err() {
                break;
            }
            let bytes: u64 = counters.iter().map(|c| c.0.load(Ordering::Relaxed)).sum();
            let now = Instant::now();
            let speed = (bytes - previous) as f64
                / 1_000_000.
                / now.duration_since(last).as_secs_f64().max(1e-9);
            previous = bytes;
            last = now;
            tick(bytes, speed, &control.paused)?;
        }
        let mut failure = None;
        for handle in handles {
            match handle
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("Bench:WorkerPanic")))
            {
                Ok(stats) => results.push(stats),
                Err(error) if error.kind() != io::ErrorKind::Interrupted => {
                    failure.get_or_insert(error);
                }
                Err(_) => {}
            }
        }
        shutdown.0 = None;
        if let Some(e) = failure {
            return Err(e);
        }
        control.check()
    })?;
    Stats::merge(results, pass)
}
