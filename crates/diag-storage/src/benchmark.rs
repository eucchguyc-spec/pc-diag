//! Windows drive benchmark. The raw target supports reads only. Writes are
//! isolated to a newly created, delete-on-close file on a verified volume.
mod iocp;
mod pass;

use diag_model::{
    BenchConfig, BenchMetric, BenchMode, BenchProfileKind, BenchProfileResult, BenchProgress,
    DriveBenchmarkReport, DriveStorageReport,
};
use iocp::Target;
use pass::Pass;
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime},
};

const TEMP_PERIOD: Duration = Duration::from_secs(2);
const COOL_LIMIT: Duration = Duration::from_secs(30);

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Bench:Cancelled")
}

fn cooled(temperature: Option<i32>, limit: i32, elapsed: Duration) -> bool {
    elapsed >= COOL_LIMIT || temperature.is_some_and(|t| t <= limit - 5)
}

// Xorshift64*. The data generator and each thread's offset generator have
// separate reproducible non-zero states.
struct Random(u64);
impl Random {
    fn new(stream: u64, worker: u32) -> Self {
        let seed =
            stream.rotate_left(32) ^ (u64::from(worker) + 1).wrapping_mul(0x9e3779b97f4a7c15);
        Self(seed.max(1))
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545f4914f6cdd1d)
    }
    fn fill(&mut self, bytes: &mut [u8]) {
        for word in bytes.as_chunks_mut::<8>().0 {
            word.copy_from_slice(&self.next().to_le_bytes());
        }
    }
}

fn open_target(
    config: &BenchConfig,
    drive: &DriveStorageReport,
    cancel: &AtomicBool,
) -> io::Result<Target> {
    if cancel.load(Ordering::Acquire) {
        return Err(cancelled());
    }
    config.validate()?;
    if config.drive_index != drive.device_index {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Bench:DriveChanged",
        ));
    }
    if !(512..=4096).contains(&drive.sector_size) || !drive.sector_size.is_power_of_two() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Bench:SectorSize",
        ));
    }
    match config.mode {
        BenchMode::ReadWrite => {
            let path = crate::volumes::prepare_target(config)?;
            if cancel.load(Ordering::Acquire) {
                return Err(cancelled());
            }
            Target::create(&path)
        }
        BenchMode::ReadOnlyRaw => {
            if config.size_bytes() > drive.capacity_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Bench:RangeExceedsDisk",
                ));
            }
            // Offset generation is bounded by size_bytes, never a supplied path.
            Ok(Target::Raw(drive.device_index))
        }
    }
}

/// Execute on a controller worker with a freshly inspected, identity-checked disk.
pub fn run(
    config: BenchConfig,
    drive: &DriveStorageReport,
    cancel: &AtomicBool,
    emit: impl FnMut(BenchProgress),
) -> io::Result<DriveBenchmarkReport> {
    let target = open_target(&config, drive, cancel)?;
    run_on(config, drive, target, cancel, emit, || {
        crate::native::temperature(drive.device_index, drive.media_kind)
    })
}

fn run_on(
    config: BenchConfig,
    drive: &DriveStorageReport,
    target: Target,
    cancel: &AtomicBool,
    mut emit: impl FnMut(BenchProgress),
    mut temperature: impl FnMut() -> Option<i32>,
) -> io::Result<DriveBenchmarkReport> {
    let rw = config.mode == BenchMode::ReadWrite;
    let profiles = config.profiles();
    let stages = profiles.len() as u32 * config.passes * if rw { 2 } else { 1 } + u32::from(rw);
    let mut session = Session {
        cancel,
        emit: &mut emit,
        temperature: &mut temperature,
        limit: config
            .temp_limit_c
            .unwrap_or_else(|| crate::temperature_limit(drive.media_kind)),
        stages,
        done: 0,
        progress: BenchProgress {
            drive_index: drive.device_index,
            passes: config.passes,
            ..Default::default()
        },
    };
    let mut plan = Pass {
        profile: BenchProfileKind::Seq1MQ8T1,
        writing: true,
        pattern: config.data_pattern,
        bytes: config.size_bytes(),
        seed: 0,
        threads: 1,
        #[cfg(test)]
        cancel_on_full_queue: false,
    };
    if rw {
        // Eight independently initialized MiB slots. Write every byte before
        // the first timed read; file length alone cannot establish valid data.
        session.transfer(&target, plan, 0)?;
    }
    let available = thread::available_parallelism().map_or(1, |n| n.get());
    for profile in profiles {
        plan.profile = profile;
        plan.threads = available.min(profile.threads() as usize) as u32;
        session.progress.completed.push(BenchProfileResult {
            profile,
            actual_threads: plan.threads,
            ..Default::default()
        });
        for writing in [false, true].into_iter().take(if rw { 2 } else { 1 }) {
            plan.writing = writing;
            for pass in 1..=config.passes {
                plan.seed = u64::from(session.done) + 1;
                session.transfer(&target, plan, pass)?;
            }
        }
    }
    session.check()?;
    session.sample();
    session.publish();
    session.check()?;
    let progress = session.progress;
    Ok(DriveBenchmarkReport {
        config,
        completed_at_utc: SystemTime::now().into(),
        drive_model: drive.model.clone(),
        drive_serial: drive.serial.clone(),
        media_kind: drive.media_kind,
        pcie_link: drive.pcie_link.clone(),
        profiles: progress.completed,
        start_temp_c: progress.start_temp_c,
        peak_temp_c: progress.peak_temp_c,
        thermal_paused_count: progress.thermal_paused_count,
        tags: drive.tags.clone(),
    })
}

struct Session<'a> {
    cancel: &'a AtomicBool,
    emit: &'a mut dyn FnMut(BenchProgress),
    temperature: &'a mut dyn FnMut() -> Option<i32>,
    limit: i32,
    stages: u32,
    done: u32,
    progress: BenchProgress,
}

impl Session<'_> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            Err(cancelled())
        } else {
            Ok(())
        }
    }

    fn publish(&mut self) {
        (self.emit)(self.progress.clone());
    }

    fn sample(&mut self) {
        let sample = (self.temperature)();
        self.progress.temperature_c = sample;
        self.progress.peak_temp_c = self.progress.peak_temp_c.max(sample);
    }

    fn cool_if_needed(&mut self, pause: &AtomicBool) -> io::Result<()> {
        if !self.progress.temperature_c.is_some_and(|t| t >= self.limit) {
            return Ok(());
        }
        pause.store(true, Ordering::Release);
        self.progress.cooling = true;
        self.progress.mb_per_sec = 0.;
        self.progress.thermal_paused_count = self.progress.thermal_paused_count.saturating_add(1);
        self.publish();
        let begin = Instant::now();
        let mut last = begin;
        while !cooled(self.progress.temperature_c, self.limit, begin.elapsed()) {
            self.check()?;
            if last.elapsed() >= TEMP_PERIOD {
                self.sample();
                self.publish();
                last = Instant::now();
                continue;
            }
            thread::sleep(Duration::from_millis(25));
        }
        pause.store(false, Ordering::Release);
        self.progress.cooling = false;
        self.publish();
        Ok(())
    }

    fn transfer(&mut self, target: &Target, pass: Pass, round: u32) -> io::Result<()> {
        self.check()?;
        self.progress.profile = (round != 0).then_some(pass.profile);
        self.progress.pass = round;
        self.progress.writing = pass.writing;
        self.progress.mb_per_sec = 0.;
        self.sample();
        if self.done == 0 {
            self.progress.start_temp_c = self.progress.temperature_c;
        }
        self.publish();
        self.cool_if_needed(&AtomicBool::new(false))?;
        let mut sampled = Instant::now();
        let metric = pass::measure(target, pass, self.cancel, |bytes, speed, pause| {
            self.progress.mb_per_sec = speed;
            self.progress.progress_pct = (f64::from(self.done) + bytes as f64 / pass.bytes as f64)
                * 100.
                / f64::from(self.stages);
            if sampled.elapsed() >= TEMP_PERIOD {
                self.sample();
                self.cool_if_needed(pause)?;
                sampled = Instant::now();
            }
            self.publish();
            Ok(())
        })?;
        self.check()?;
        self.progress.mb_per_sec = metric.mb_per_sec;
        if round != 0 {
            let row = self
                .progress
                .completed
                .last_mut()
                .ok_or_else(|| io::Error::other("Bench:MissingRow"))?;
            retain_peak(
                if pass.writing {
                    &mut row.write
                } else {
                    &mut row.read
                },
                metric,
            );
        }
        self.done += 1;
        self.progress.progress_pct = f64::from(self.done) * 100. / f64::from(self.stages);
        self.publish();
        Ok(())
    }
}

fn retain_peak(best: &mut Option<BenchMetric>, metric: BenchMetric) {
    if best.as_ref().is_none_or(|prior| {
        metric.mb_per_sec > prior.mb_per_sec
            || (metric.mb_per_sec == prior.mb_per_sec
                && metric.latency_avg_us < prior.latency_avg_us)
    }) {
        *best = Some(metric);
    }
}

#[cfg(test)]
mod tests;
