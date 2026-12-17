//! One cell is the unit of commit. Notifications during a long cell see
//! the previous committed cursor and samples, so stopping never loses a retry.
use std::{io, time::Duration};

use crate::{
    Checkpoint,
    grading::{Reservoir, SAMPLE_CAPACITY, SlidingBaseline, grade},
};
use diag_model::{CellGrade, ScanStatus};

pub(crate) const MIB: usize = 1 << 20;
const VERIFY_BLOCK: usize = 64 << 10;
const POLL: Duration = Duration::from_secs(5);
const COOLDOWN: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadStatus {
    Ok,
    TimedOut,
    Failed,
    Cancelled,
}

#[cfg(windows)]
pub(crate) struct ScanControl<'a> {
    pub timeout_ms: u32,
    pub cancelled: &'a std::sync::atomic::AtomicBool,
}

type Notify<'a> = dyn FnMut(&Checkpoint, Option<i32>) -> io::Result<bool> + 'a;

trait Device {
    fn cancelled(&self) -> bool {
        false
    }
    fn now(&self) -> Duration;
    fn temperature(&mut self) -> Option<i32>;
    fn wait(&mut self, duration: Duration);
    fn begin_verification(&mut self) {}
    fn prepare(&mut self, _: &Checkpoint) -> io::Result<()> {
        Ok(())
    }
    fn read(&mut self, offset: u64, size: usize) -> io::Result<ReadStatus>;
    fn span(&mut self, _: u64, end: u64, _: &mut Vec<String>) -> (u64, bool) {
        (end, true)
    }
}

#[cfg(windows)]
mod physical {
    use super::*;
    use crate::reader::{AllocationMap, PhysicalDriveReader};
    use diag_model::{DriveMediaKind, ScanMode};
    use std::time::Instant;

    pub(super) struct Disk<'a> {
        index: u32,
        cancelled: &'a std::sync::atomic::AtomicBool,
        kind: DriveMediaKind,
        reader: PhysicalDriveReader,
        map: Option<AllocationMap>,
        start: Instant,
    }

    impl<'a> Disk<'a> {
        pub(super) fn open(
            index: u32,
            sector_size: u32,
            rebind_allowed: bool,
            control: ScanControl<'a>,
            state: &mut Checkpoint,
        ) -> io::Result<Self> {
            let mut reader =
                PhysicalDriveReader::new(index, sector_size, rebind_allowed, control.timeout_ms)?;
            reader.prepare(&state.serial, state.bytes_total)?;
            state.unbuffered = reader.unbuffered;
            if !reader.unbuffered && !state.warnings.iter().any(|s| s == "BufferedFallback") {
                state.warnings.push("BufferedFallback".into());
            }
            let map = (state.mode == ScanMode::AllocatedOnly).then(|| {
                AllocationMap::new(index, sector_size, state.bytes_total, &mut state.warnings)
            });
            Ok(Self {
                index,
                cancelled: control.cancelled,
                kind: state.media_kind,
                reader,
                map,
                start: Instant::now(),
            })
        }
    }

    impl Device for Disk<'_> {
        fn cancelled(&self) -> bool {
            self.cancelled.load(std::sync::atomic::Ordering::Acquire)
        }
        fn begin_verification(&mut self) {
            if let Some(map) = &mut self.map {
                map.begin_verification();
            }
        }
        fn now(&self) -> Duration {
            self.start.elapsed()
        }
        fn temperature(&mut self) -> Option<i32> {
            crate::native::temperature(self.index, self.kind)
        }
        fn wait(&mut self, duration: Duration) {
            let start = Instant::now();
            while !self.cancelled() {
                let left = duration.saturating_sub(start.elapsed());
                if left.is_zero() {
                    break;
                }
                std::thread::sleep(left.min(Duration::from_millis(50)));
            }
        }
        fn prepare(&mut self, state: &Checkpoint) -> io::Result<()> {
            self.reader.prepare(&state.serial, state.bytes_total)
        }
        fn read(&mut self, offset: u64, size: usize) -> io::Result<ReadStatus> {
            self.reader.read(offset, size, self.cancelled)
        }
        fn span(&mut self, pos: u64, end: u64, warnings: &mut Vec<String>) -> (u64, bool) {
            self.map
                .as_mut()
                .map_or((end, true), |map| map.span(pos, end, warnings))
        }
    }
}

/// The only production path constructs the reader from a numeric drive index.
#[cfg(windows)]
pub(crate) fn run(
    index: u32,
    sector_size: u32,
    rebind_allowed: bool,
    temp_limit: i32,
    control: ScanControl<'_>,
    state: &mut Checkpoint,
    notify: &mut Notify<'_>,
) -> io::Result<()> {
    if control.cancelled.load(std::sync::atomic::Ordering::Acquire) {
        state.status = ScanStatus::Interrupted;
        return Ok(());
    }
    let mut disk = physical::Disk::open(index, sector_size, rebind_allowed, control, state)?;
    execute(&mut disk, temp_limit, state, notify)
}

fn execute(
    device: &mut impl Device,
    temp_limit: i32,
    state: &mut Checkpoint,
    notify: &mut Notify<'_>,
) -> io::Result<()> {
    if state.bytes_total == 0
        || state.bytes_per_cell == 0
        || state.bytes_processed > state.bytes_total
        || state.bytes_total.div_ceil(state.bytes_per_cell) != state.cells.len() as u64
        || (state.bytes_processed != state.bytes_total
            && !state.bytes_processed.is_multiple_of(state.bytes_per_cell))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "InvalidScanGeometry",
        ));
    }
    let mut baseline = SlidingBaseline::default();
    for &value in &state.baseline_samples {
        baseline.observe(value);
    }
    if state.baseline_samples.is_empty() {
        baseline.observe(state.baseline_ms_per_mb);
    }
    let samples = Reservoir::restore(std::mem::take(&mut state.samples), state.samples_seen);
    let staged_capacity = (state.bytes_per_cell / MIB as u64).min(SAMPLE_CAPACITY as u64) as usize;
    let mut session = Session {
        device,
        temp_limit,
        notify,
        baseline,
        samples,
        staged: Vec::with_capacity(staged_capacity),
        previous_ms: state.elapsed_ms,
        state,
        temperature: None,
        next_temp: Duration::ZERO,
        next_tick: Duration::ZERO,
    };
    let result = session.scan();
    session.state.cooling = false;
    if result.is_err() {
        session.state.status = ScanStatus::Interrupted;
    }
    session.sync();
    result
}

struct Session<'a, D> {
    device: &'a mut D,
    state: &'a mut Checkpoint,
    notify: &'a mut Notify<'a>,
    samples: Reservoir,
    // Reuse across cells. Only committed cells feed the checkpoint sampler.
    staged: Vec<f64>,
    baseline: SlidingBaseline,
    previous_ms: u64,
    temp_limit: i32,
    temperature: Option<i32>,
    next_temp: Duration,
    next_tick: Duration,
}

#[derive(Default)]
struct Cell {
    bytes: u64,
    max_ms: f64,
    measured: bool,
    full_reads: u64,
    full_ms: f64,
    evidence: crate::RetryEvidence,
    confirmed: bool,
}

// Adjacent runs can be split at different bitmap page boundaries on resume.
// XOR cancels their common endpoints. Only boundaries of allocated runs count.
fn boundary(mut offset: u64) -> u64 {
    offset = (offset ^ (offset >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    offset = (offset ^ (offset >> 27)).wrapping_mul(0x94d049bb133111eb);
    offset ^ (offset >> 31)
}

impl<D: Device> Session<'_, D> {
    fn warn_once(&mut self, warning: &str) {
        if !self.state.warnings.iter().any(|s| s == warning) {
            self.state.warnings.push(warning.to_owned());
        }
    }

    fn sync(&mut self) {
        let elapsed = u64::try_from(self.device.now().as_millis()).unwrap_or(u64::MAX);
        self.state.elapsed_ms = self.previous_ms.saturating_add(elapsed);
        self.state.samples.clear();
        self.state.samples.extend_from_slice(self.samples.samples());
        self.state.samples_seen = self.samples.seen();
        self.state.baseline_ms_per_mb = self.baseline.median().unwrap_or_default();
        self.state.baseline_samples = self.baseline.samples();
    }

    fn tick(&mut self, force: bool) -> io::Result<bool> {
        if !force && self.device.now() < self.next_tick {
            return Ok(true);
        }
        self.sync();
        if !(self.notify)(self.state, self.temperature)?
            && self.state.status != ScanStatus::Complete
        {
            self.state.status = ScanStatus::Interrupted;
            return Ok(false);
        }
        self.next_tick = self.device.now().saturating_add(TICK);
        Ok(true)
    }

    fn poll(&mut self) {
        self.temperature = self.device.temperature();
        if self.temperature.is_none() {
            self.warn_once("TemperatureUnavailable");
        }
        self.state.peak_temp_c = self.state.peak_temp_c.max(self.temperature);
        self.next_temp = self.device.now().saturating_add(POLL);
    }

    fn ready(&mut self) -> io::Result<bool> {
        if self.device.cancelled() {
            self.state.status = ScanStatus::Interrupted;
            return Ok(false);
        }
        if self.device.now() >= self.next_temp {
            self.poll();
            if self.temperature.is_some_and(|t| t > self.temp_limit) {
                self.state.thermal_events = self.state.thermal_events.saturating_add(1);
                self.state.cooling = true;
                let until = self.device.now().saturating_add(COOLDOWN);
                while self.device.now() < until {
                    if !self.tick(false)? {
                        return Ok(false);
                    }
                    self.device
                        .wait(TICK.min(until.saturating_sub(self.device.now())));
                    if self.device.cancelled() {
                        self.state.status = ScanStatus::Interrupted;
                        return Ok(false);
                    }
                    if self.device.now() >= self.next_temp {
                        self.poll();
                        if self
                            .temperature
                            .is_some_and(|t| t <= self.temp_limit.saturating_sub(5))
                        {
                            break;
                        }
                    }
                }
                self.state.cooling = false;
                self.next_temp = self.device.now().saturating_add(POLL);
            }
        }
        self.tick(false)
    }

    fn scan(&mut self) -> io::Result<()> {
        let start = self
            .state
            .bytes_processed
            .div_ceil(self.state.bytes_per_cell) as usize;
        if start < self.state.cells.len() {
            self.state.status = ScanStatus::Scanning;
            for index in start..self.state.cells.len() {
                if !self.cell(index, false)? {
                    return Ok(());
                }
            }
        }
        // The cell array itself is the bounded and persisted suspect list.
        if self.state.cells.contains(&CellGrade::Suspect) {
            self.state.status = ScanStatus::Verifying;
            self.device.begin_verification();
            if !self.tick(true)? {
                return Ok(());
            }
            for index in 0..self.state.cells.len() {
                if self.state.cells[index] == CellGrade::Suspect && !self.cell(index, true)? {
                    return Ok(());
                }
            }
            if self.state.cells.contains(&CellGrade::Suspect) {
                self.state.status = ScanStatus::Interrupted;
                self.tick(true)?;
                return Ok(());
            }
        }
        if self.state.bytes_scanned > 0 && self.samples.seen() == 0 {
            self.warn_once("NoFullMiBSamples");
        }
        self.state.status = ScanStatus::Complete;
        self.tick(true)?;
        Ok(())
    }

    fn cell(&mut self, index: usize, verify: bool) -> io::Result<bool> {
        let start = index as u64 * self.state.bytes_per_cell;
        let end = start
            .saturating_add(self.state.bytes_per_cell)
            .min(self.state.bytes_total);
        let block = if verify { VERIFY_BLOCK } else { MIB };
        let mut cell = Cell::default();
        let prior = self.state.retries.get(&(index as u32)).copied();
        self.staged.clear();
        // Only an exceptionally large cell (>10,000 MiB) needs a private
        // reservoir. Ordinary scans reuse a small scratch list, never copying
        // the full historical sample set at each cell boundary.
        let mut large = (!verify && end - start > SAMPLE_CAPACITY as u64 * MIB as u64)
            .then(|| self.samples.clone());
        let mut offset = start;
        while offset < end {
            if !self.ready()? {
                return Ok(false);
            }
            let (next, allocated) = self.device.span(offset, end, &mut self.state.warnings);
            if next <= offset || next > end {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "InvalidAllocationMap",
                ));
            }
            if !allocated {
                offset = next;
                continue;
            }
            cell.evidence.coverage ^= boundary(offset) ^ boundary(next);
            while offset < next {
                let size = (next - offset).min(block as u64) as usize;
                let mut failed_here = false;
                for _ in 0..if verify { 2 } else { 1 } {
                    if !self.ready()? {
                        return Ok(false);
                    }
                    self.device.prepare(self.state)?;
                    // Pause, callbacks, reopen, map queries and thermal waits
                    // are all outside the clock of this individual read.
                    let before = self.device.now();
                    let outcome = self.device.read(offset, size)?;
                    if outcome == ReadStatus::Cancelled || self.device.cancelled() {
                        // Keep the previous cursor and any verification evidence.
                        // None of this cell's staged samples have been committed.
                        self.state.status = ScanStatus::Interrupted;
                        return Ok(false);
                    }
                    let ms = self.device.now().saturating_sub(before).as_secs_f64() * 1000.0;
                    if outcome == ReadStatus::Ok {
                        cell.measured = true;
                        cell.max_ms = cell.max_ms.max(ms);
                        if size == MIB {
                            cell.full_reads += 1;
                            cell.full_ms += ms;
                            match &mut large {
                                Some(samples) => samples.push(ms),
                                None => self.staged.push(ms),
                            }
                        }
                    } else {
                        if cell.evidence.failed_len == 0 {
                            cell.evidence.failed_at = offset;
                            cell.evidence.failed_len = size as u32;
                        }
                        // One isolated failure after high latency or elsewhere in
                        // a large cell is not repeat evidence for the same range.
                        let repeated = prior.is_some_and(|p| {
                            p.failed_len != 0
                                && offset >= p.failed_at
                                && offset + size as u64 <= p.failed_at + u64::from(p.failed_len)
                        });
                        cell.confirmed |= failed_here || repeated;
                        failed_here = true;
                    }
                }
                offset += size as u64;
                cell.bytes += size as u64;
            }
        }
        let measured = grade(self.state.media_kind, cell.max_ms, self.baseline.median());
        if verify {
            if cell.bytes == 0 || prior.is_some_and(|p| p.coverage != cell.evidence.coverage) {
                self.warn_once("VerificationCoverageChanged");
                return Ok(true);
            }
            if prior.is_none() {
                self.warn_once("VerificationHistoryUnavailable");
            }
            self.state.retries.remove(&(index as u32));
        }
        self.state.max_read_ms.resize(self.state.cells.len(), None);
        if cell.measured {
            let peak = &mut self.state.max_read_ms[index];
            *peak = Some(peak.unwrap_or_default().max(cell.max_ms));
        }
        let failed = cell.evidence.failed_len != 0;
        self.state.cells[index] = if cell.bytes == 0 {
            CellGrade::SkippedUnallocated
        } else if verify {
            if cell.confirmed {
                self.state.read_failures += 1;
                CellGrade::Damaged
            } else if failed {
                self.warn_once("VerificationTransientError");
                CellGrade::Severe
            } else {
                if measured != CellGrade::Severe && prior.is_some() {
                    self.state.reverified_false_positives += 1;
                }
                measured
            }
        } else if failed || measured == CellGrade::Severe {
            if self.state.retries.len() < crate::state::MAX_RETRIES {
                self.state.retries.insert(index as u32, cell.evidence);
            } else {
                self.warn_once("VerificationHistoryLimited");
            }
            CellGrade::Suspect
        } else {
            if measured <= CellGrade::Normal && cell.full_reads > 0 {
                self.baseline.observe(cell.full_ms / cell.full_reads as f64);
            }
            measured
        };
        if !verify {
            self.state.bytes_processed = end;
            self.state.bytes_scanned += cell.bytes;
            if let Some(samples) = large {
                self.samples = samples;
            } else {
                for &ms in &self.staged {
                    self.samples.push(ms);
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cancellation {
    use super::*;

    struct Script(std::collections::VecDeque<ReadStatus>);

    impl Device for Script {
        fn now(&self) -> Duration {
            Duration::ZERO
        }
        fn temperature(&mut self) -> Option<i32> {
            Some(30)
        }
        fn wait(&mut self, _: Duration) {
            panic!("unexpected cooldown");
        }
        fn read(&mut self, _: u64, _: usize) -> io::Result<ReadStatus> {
            Ok(self.0.pop_front().expect("read after cancellation"))
        }
    }

    #[test]
    fn cancelled_read_discards_an_entire_partial_cell() {
        let mut state = Checkpoint {
            bytes_total: 4 * MIB as u64,
            bytes_per_cell: 2 * MIB as u64,
            cells: vec![CellGrade::Unscanned; 2],
            ..Default::default()
        };
        let mut reads = Script(
            [
                ReadStatus::Ok,
                ReadStatus::Ok,
                ReadStatus::Ok,
                ReadStatus::Cancelled,
            ]
            .into(),
        );
        execute(&mut reads, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
        assert_eq!(state.status, ScanStatus::Interrupted);
        assert_eq!(state.bytes_processed, 2 * MIB as u64);
        assert_eq!(state.bytes_scanned, state.bytes_processed);
        assert_eq!(state.samples_seen, 2);
        assert_eq!(state.cells[1], CellGrade::Unscanned);
        assert_eq!(state.max_read_ms[1], None);
        assert_eq!(state.read_failures, 0);
        assert!(state.retries.is_empty());
    }

    #[test]
    fn cancelled_verification_keeps_suspect_and_its_retry_evidence() {
        let mut state = Checkpoint {
            bytes_total: MIB as u64,
            bytes_per_cell: MIB as u64,
            cells: vec![CellGrade::Unscanned],
            ..Default::default()
        };
        let mut reads = Script(
            [
                ReadStatus::Failed,
                ReadStatus::Failed,
                ReadStatus::Cancelled,
            ]
            .into(),
        );
        execute(&mut reads, 70, &mut state, &mut |_, _| Ok(true)).unwrap();
        assert_eq!(state.status, ScanStatus::Interrupted);
        assert_eq!(state.cells, [CellGrade::Suspect]);
        assert_eq!(state.retries[&0].failed_len, MIB as u32);
        assert_eq!(state.read_failures, 0);
        assert_eq!(state.reverified_false_positives, 0);
        assert_eq!(state.bytes_processed, MIB as u64);
    }
}
